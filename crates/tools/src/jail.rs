//! A sandbox for code that nobody has reviewed, such as the proof of an audit.
//!
//! Stricter than the lanes: it shows the system, the toolchains and what the
//! caller mounts, and nothing else of the disk. There is no home folder, no
//! socket of the host and no variable of the daemon in it, and no network unless
//! the caller asks for one. It needs `bwrap` 0.11 for the overlays.

mod session;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::process::Command;
use tracing::{debug, instrument};

pub use self::session::{SecretFile, Session};
use crate::env::scrubbed;
use crate::spawn::{KillStrategy, PersistConfig, spawn_with_process_group};

/// The folder that a command starts in. Every version of the code is mounted
/// here, so that what a build wrote into it stays right, and a script cannot
/// tell the versions apart by the path.
pub const CHECKOUT: &str = "/work/checkout";

/// Where a reviewer has the version that the command is not about.
pub const OTHER_CHECKOUT: &str = "/work/other";

/// The folder of a reviewer for its own files.
pub const SCRATCH: &str = "/work/scratch";

const HOME: &str = "/work/home";
const CARGO_HOME: &str = "/work/cargo";
const UV_CACHE: &str = "/work/uv-cache";

/// What the jail shows of the system. Not `/run`: a socket there works without a
/// network.
const SYSTEM: &[&str] = &[
    "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix",
];

/// The toolchains that are installed in a home folder.
const TOOLCHAINS: &[&str] = &[
    ".cargo/bin",
    ".rustup",
    ".local/share/uv/python",
    ".local/share/mise/installs",
];

/// More than one of these would fill the memory.
const TMP_BYTES: &str = "2147483648";
const LOG_BYTES: &str = "67108864";

/// How much of the end of an output is kept.
const TAIL_BYTES: usize = 4000;

/// How much of the start and of the end a reviewer sees. Its commands print files.
const REVIEW_BYTES: usize = 8000;

/// How long a command may take to die after its time is over.
const GRACE: Duration = Duration::from_secs(2);

/// The output goes through a file, so that it is there after a timeout, and a
/// process in the background cannot keep a pipe open.
const RUN: &str = r#"
timeout -k 2 "$1" bash -c "$2" bash "${@:3}" > /work/log/output 2>&1 < /dev/null
code=$?
missing=$(($(stat -c %s /work/log/output) - HEAD_BYTES - TAIL_BYTES))
if [ "$HEAD_BYTES" -gt 0 ] && [ "$missing" -gt 0 ]; then
    head -c "$HEAD_BYTES" /work/log/output
    printf '\n[... %s bytes are missing here. Print only the part that you need ...]\n' "$missing"
    tail -c "$TAIL_BYTES" /work/log/output
else
    tail -c "$((HEAD_BYTES + TAIL_BYTES))" /work/log/output
fi
exit $code
"#;

/// Folders for the packages that a build downloads, below one folder of the
/// caller. They lie on top of the caches of the user, which stay as they are.
#[derive(Debug, Clone)]
pub struct Packages {
    folder: PathBuf,
}

/// One cache: where the user has it, its name in `Packages`, and its path in the jail.
struct Cache {
    host: Option<PathBuf>,
    name: &'static str,
    inside: String,
}

impl Packages {
    pub fn new(folder: PathBuf) -> std::io::Result<Self> {
        for cache in caches() {
            std::fs::create_dir_all(folder.join(cache.name).join("new"))?;
            std::fs::create_dir_all(folder.join(cache.name).join("work"))?;
        }
        Ok(Self { folder })
    }
}

fn caches() -> [Cache; 3] {
    let cargo = home_of("CARGO_HOME", ".cargo");
    let uv = home_of("UV_CACHE_DIR", ".cache/uv");
    let existing = |path: Option<PathBuf>| path.filter(|p| p.is_dir());
    [
        Cache {
            host: existing(cargo.as_ref().map(|c| c.join("registry"))),
            name: "registry",
            inside: format!("{CARGO_HOME}/registry"),
        },
        Cache {
            host: existing(cargo.map(|c| c.join("git"))),
            name: "git",
            inside: format!("{CARGO_HOME}/git"),
        },
        Cache {
            host: existing(uv),
            name: "uv",
            inside: UV_CACHE.to_string(),
        },
    ]
}

/// The value of `variable`, or `below_home` in the home folder.
fn home_of(variable: &str, below_home: &str) -> Option<PathBuf> {
    let set = std::env::var_os(variable).filter(|v| !v.is_empty());
    set.map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(below_home)))
}

/// What a command in the jail did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailRun {
    /// What `bwrap` or `timeout` ended with, when the command could not.
    pub exit_code: i32,
    /// The end of stdout and stderr together. For a reviewer also the start.
    pub output: String,
    pub timed_out: bool,
}

/// The mounts of a jail. Nothing runs before [`Jail::run`] or [`Jail::start`].
#[derive(Debug, Clone)]
pub struct Jail {
    mounts: Vec<OsString>,
    added_variables: Vec<(&'static str, OsString)>,
    network: bool,
    head_bytes: usize,
    tail_bytes: usize,
}

/// A built checkout as one reviewer sees it. What the reviewer changes there stays
/// in `changes`, which nobody else uses, and the checkout stays as it was.
#[derive(Debug, Clone, Copy)]
pub struct ReviewedCheckout<'a> {
    pub checkout: &'a Path,
    pub changes: &'a Path,
}

impl ReviewedCheckout<'_> {
    fn mount(self, jail: &mut Jail, inside: &str) -> std::io::Result<()> {
        let (new, work) = (self.changes.join("new"), self.changes.join("work"));
        std::fs::create_dir_all(&new)?;
        std::fs::create_dir_all(&work)?;
        jail.mount(&[
            "--overlay-src".as_ref(),
            self.checkout.as_os_str(),
            "--overlay".as_ref(),
            new.as_os_str(),
            work.as_os_str(),
            inside.as_ref(),
        ]);
        // The records of loopr say what other reviews thought.
        if self.checkout.join(".loopr").is_dir() {
            jail.mount(&["--tmpfs".as_ref(), format!("{inside}/.loopr").as_ref()]);
        }
        Ok(())
    }
}

impl Jail {
    /// `checkout` is mounted at [`CHECKOUT`], and what is written there stays. New
    /// packages stay in `packages`, and there is a network to get them.
    pub fn to_build(checkout: &Path, packages: &Packages) -> Self {
        let mut jail = Self {
            mounts: Vec::new(),
            added_variables: Vec::new(),
            network: true,
            head_bytes: 0,
            tail_bytes: TAIL_BYTES,
        };
        jail.mount(&["--bind".as_ref(), checkout.as_os_str(), CHECKOUT.as_ref()]);
        for cache in caches() {
            let folder = packages.folder.join(cache.name);
            let (new, work) = (folder.join("new"), folder.join("work"));
            match &cache.host {
                Some(host) => jail.mount(&[
                    "--overlay-src".as_ref(),
                    host.as_os_str(),
                    "--overlay".as_ref(),
                    new.as_os_str(),
                    work.as_os_str(),
                    cache.inside.as_ref(),
                ]),
                None => jail.mount(&["--bind".as_ref(), new.as_os_str(), cache.inside.as_ref()]),
            }
        }
        jail
    }

    /// `checkout` is mounted at [`CHECKOUT`], and what is written there or into the
    /// caches is gone after the run. No network.
    pub fn to_try(checkout: &Path, packages: &Packages) -> Self {
        let mut jail = Self {
            mounts: Vec::new(),
            added_variables: Vec::new(),
            network: false,
            head_bytes: 0,
            tail_bytes: TAIL_BYTES,
        };
        jail.discard(&[checkout], CHECKOUT);
        jail.discard_packages(packages);
        jail
    }

    /// The shell of a reviewer. `chosen` is mounted at [`CHECKOUT`], where its build
    /// ran, and `other` at [`OTHER_CHECKOUT`]. What is written there and into
    /// `scratch`, at [`SCRATCH`], is there for its next command. No network, and
    /// an output shows its start too. No two commands may use the same folders at
    /// the same time.
    pub fn to_review(
        chosen: ReviewedCheckout<'_>,
        other: Option<ReviewedCheckout<'_>>,
        scratch: &Path,
        packages: &Packages,
    ) -> std::io::Result<Self> {
        let mut jail = Self {
            mounts: Vec::new(),
            added_variables: Vec::new(),
            network: false,
            head_bytes: REVIEW_BYTES,
            tail_bytes: REVIEW_BYTES,
        };
        chosen.mount(&mut jail, CHECKOUT)?;
        if let Some(other) = other {
            other.mount(&mut jail, OTHER_CHECKOUT)?;
        }
        std::fs::create_dir_all(scratch)?;
        jail.mount(&["--bind".as_ref(), scratch.as_os_str(), SCRATCH.as_ref()]);
        jail.discard_packages(packages);
        Ok(jail)
    }

    /// Show the file or folder `host` at `inside`, to read.
    pub fn show(&mut self, host: &Path, inside: &str) {
        self.mount(&["--ro-bind".as_ref(), host.as_os_str(), inside.as_ref()]);
    }

    /// A new folder at `inside` that is in memory only and gone with the jail.
    pub fn in_memory(&mut self, inside: &str) {
        self.mount(&[
            "--size".as_ref(),
            TMP_BYTES.as_ref(),
            "--tmpfs".as_ref(),
            inside.as_ref(),
        ]);
    }

    pub fn set(&mut self, variable: &'static str, value: &str) {
        self.added_variables.push((variable, value.into()));
    }

    fn discard_packages(&mut self, packages: &Packages) {
        for cache in caches() {
            let new = packages.folder.join(cache.name).join("new");
            let host = cache.host.as_deref();
            let below: Vec<&Path> = host.into_iter().chain([new.as_path()]).collect();
            self.discard(&below, &cache.inside);
        }
    }

    fn mount(&mut self, args: &[&std::ffi::OsStr]) {
        self.mounts.extend(args.iter().map(OsString::from));
    }

    fn discard(&mut self, below: &[&Path], inside: &str) {
        for path in below {
            self.mount(&["--overlay-src".as_ref(), path.as_os_str()]);
        }
        self.mount(&["--tmp-overlay".as_ref(), inside.as_ref()]);
    }

    /// Run the bash script `script` with `args`, for at most `limit`. The jail and
    /// everything in it ends with the script, with this future, and with the
    /// daemon.
    #[instrument(name = "jail.run", level = "debug", skip_all, fields(network = self.network, limit = ?limit), err)]
    pub async fn run(&self, script: &str, args: &[&str], limit: Duration) -> std::io::Result<JailRun> {
        let mut cmd = self.command();
        cmd.args(["--", "bash", "-c", RUN, "bash"]);
        cmd.arg(limit.as_secs_f64().to_string()).arg(script).args(args);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());

        let begun = Instant::now();
        // The jail stops the script itself. This limit is for a jail that hangs.
        let backstop = (limit + GRACE).as_secs() + 10;
        let persist = PersistConfig::default();
        let run = spawn_with_process_group(cmd, backstop, KillStrategy::BwrapChild, persist).await?;
        let timed_out = run.timed_out || (begun.elapsed() >= limit && matches!(run.exit_code, 124 | 137));
        debug!(exit_code = run.exit_code, timed_out, "jail: done");
        Ok(JailRun {
            exit_code: run.exit_code,
            output: run.combined_output,
            timed_out,
        })
    }

    /// `bwrap` with everything but what it runs.
    fn command(&self) -> Command {
        let mut cmd = scrubbed(Command::new("bwrap"));
        cmd.env_clear().envs(self.variables());
        cmd.args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--hostname",
            "jail",
        ]);
        if self.network {
            cmd.arg("--share-net");
            // Often a link into `/run`, which is not shown.
            if let Ok(resolver) = std::fs::canonicalize("/etc/resolv.conf") {
                cmd.arg("--ro-bind").args([&resolver, &resolver]);
            }
        }
        for path in SYSTEM.iter().map(Path::new) {
            match std::fs::read_link(path) {
                Ok(to) => cmd.arg("--symlink").arg(to).arg(path),
                Err(_) => cmd.arg("--ro-bind-try").args([path, path]),
            };
        }
        cmd.args([
            "--proc", "/proc", "--dev", "/dev", "--size", TMP_BYTES, "--tmpfs", "/tmp",
        ]);
        cmd.args([
            "--dir",
            HOME,
            "--dir",
            CARGO_HOME,
            "--size",
            LOG_BYTES,
            "--tmpfs",
            "/work/log",
        ]);
        // In case it is below one of the folders above.
        if let Some(home) = std::env::home_dir().filter(|home| home.parent().is_some()) {
            cmd.arg("--tmpfs").arg(&home);
        }
        for path in toolchains() {
            cmd.arg("--ro-bind-try").args([&path, &path]);
        }
        if let Some(uv) = uv() {
            cmd.arg("--ro-bind").arg(uv).arg("/work/bin/uv");
        }
        cmd.args(&self.mounts).args(["--chdir", CHECKOUT]);
        cmd
    }

    fn variables(&self) -> Vec<(&'static str, OsString)> {
        let mut path = OsString::from("/work/bin:");
        path.push(std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()));
        let mut variables: Vec<(&str, OsString)> = vec![
            ("PATH", path),
            ("HOME", HOME.into()),
            ("TMPDIR", "/tmp".into()),
            ("LANG", "C.UTF-8".into()),
            ("CARGO_HOME", CARGO_HOME.into()),
            ("UV_CACHE_DIR", UV_CACHE.into()),
            ("UV_LINK_MODE", "copy".into()),
            ("HEAD_BYTES", self.head_bytes.to_string().into()),
            ("TAIL_BYTES", self.tail_bytes.to_string().into()),
        ];
        let rustup = home_of("RUSTUP_HOME", ".rustup");
        variables.extend(rustup.map(|path| ("RUSTUP_HOME", path.into())));
        let pythons = home_of("UV_PYTHON_INSTALL_DIR", ".local/share/uv/python");
        variables.extend(pythons.map(|path| ("UV_PYTHON_INSTALL_DIR", path.into())));
        if !self.network {
            // `uv run` would look for newer packages before every command.
            variables.extend([
                ("CARGO_NET_OFFLINE", "true".into()),
                ("UV_OFFLINE", "1".into()),
                ("UV_NO_SYNC", "1".into()),
            ]);
        }
        variables.extend(self.added_variables.iter().cloned());
        variables
    }
}

fn toolchains() -> Vec<PathBuf> {
    let home = std::env::home_dir();
    let usual = TOOLCHAINS.iter().filter_map(|path| Some(home.as_ref()?.join(path)));
    let set = [
        home_of("RUSTUP_HOME", ".rustup"),
        home_of("CARGO_HOME", ".cargo").map(|path| path.join("bin")),
        home_of("UV_PYTHON_INSTALL_DIR", ".local/share/uv/python"),
    ];
    usual.chain(set.into_iter().flatten()).collect()
}

/// `uv` is often in a folder with other programs of the user, or behind a shim
/// that needs the program that made it. So it is shown on its own.
fn uv() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter_map(|folder| folder.join("uv").canonicalize().ok())
        .find(|file| file.file_name().is_some_and(|name| name == "uv"))
}

#[cfg(test)]
mod tests;
