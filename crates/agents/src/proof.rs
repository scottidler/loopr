//! Runs the proof of a finding of the final audit: a start command and a script,
//! twice on the code from before the Plan and twice on the merged branch.
//!
//! Both commits are checked out and built once per audit ([`Checkouts::make`]).
//! Each run then gets the built checkout as it was, in a [`Jail`] without a
//! network, and what it changes is thrown away.

mod checks;
mod folder;
mod records;
mod workshop;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use domain::{Audit, AuditId, Proof, ProofRun, ProofRuns};
use thiserror::Error;
use tokio::process::Command;
use tools::env::scrubbed;
use tools::jail::{Jail, JailRun, Packages};
use tools::{KillStrategy, PersistConfig, spawn_with_process_group};
use tracing::{debug, info, instrument};

pub use self::checks::{FixProof, WithProofs};
use self::folder::Folder;
pub use self::folder::remove_leftovers;
pub use self::workshop::Workshop;

/// How long git may take to copy a commit out of the target.
const GIT_TIMEOUT_SECS: u64 = 600;

/// How long the check of the sandbox may take.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Two runs that differ say nothing.
const RUNS: usize = 2;

/// `$1` is the start command, `$2` the script, and `$3` how long the start command
/// may take, in tenths of a second.
const TRY: &str = r#"
bash -c "$1" > /work/log/start 2>&1 < /dev/null &
pid=$!
listens() {
    while read -r _ _ _ state _; do
        if [ "$state" = 0A ]; then return 0; fi
    done < <(cat /proc/net/tcp /proc/net/tcp6 2> /dev/null)
    return 1
}
ready=
for ((i = 0; i < $3; i++)); do
    if ! kill -0 "$pid" 2> /dev/null; then
        wait "$pid"
        code=$?
        if [ "$code" -ne 0 ]; then
            echo "the start command ended with exit $code:"
            tail -c 3000 /work/log/start
            exit 97
        fi
        ready=1
        break
    fi
    if listens; then ready=1; break; fi
    sleep 0.1
done
if [ -z "$ready" ]; then
    echo "the start command neither ended nor listened on a port in time:"
    tail -c 3000 /work/log/start
    exit 98
fi
printf '%s' "$2" > /work/proof.sh
exec bash /work/proof.sh "$PWD"
"#;

/// How checkouts are built, and how long a proof may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofConfig {
    /// Run in this order in the root of a checkout. When there is none, the files
    /// there say what to run: see `build_commands`.
    pub build_commands: Vec<String>,
    /// For one build command.
    pub build_timeout: Duration,
    /// Until the start command has ended or listens.
    pub start_timeout: Duration,
    /// For one run, with its start command.
    pub run_timeout: Duration,
}

impl Default for ProofConfig {
    fn default() -> Self {
        Self {
            build_commands: Vec::new(),
            build_timeout: Duration::from_secs(1800),
            start_timeout: Duration::from_secs(20),
            run_timeout: Duration::from_secs(90),
        }
    }
}

/// Loopr could not prepare the proofs. It says nothing about the code.
#[derive(Debug, Error)]
pub enum ProofError {
    #[error("the folder for the checkouts of the audit: {0}")]
    Folder(#[from] std::io::Error),
    #[error("commit {commit} could not be checked out: {why}")]
    Checkout { commit: String, why: String },
    #[error("proofs need a sandbox, and `bwrap` (0.11 or newer) could not make one: {0}")]
    Sandbox(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// The commit that the Plan started from.
    Old,
    /// The audited commit.
    New,
}

/// The built checkout, or why there is none.
type Built = Result<PathBuf, String>;

/// Both versions of the code, built, for the proofs of one audit. They and what
/// runs on them go away when this is dropped.
#[derive(Debug)]
pub struct Checkouts {
    config: ProofConfig,
    packages: Packages,
    old: Built,
    new: Built,
    /// The others are paths in it.
    folder: Folder,
}

impl Checkouts {
    /// Check out and build both commits of `audit`. A commit that does not build is
    /// no error: every proof on it could not tell. The target is only read.
    #[instrument(name = "proof.checkouts", level = "info", skip_all, fields(audit_id = %audit.id), err)]
    pub async fn make(target: &Path, audit: &Audit, config: ProofConfig) -> Result<Self, ProofError> {
        let old = audit.base_commit.as_deref();
        let old = old.ok_or("the commit that the Plan started from is not recorded");
        Self::of(target, &audit.id, old, &audit.head_commit, config).await
    }

    /// `head` alone, as [`Version::New`], for the proofs of `audit`.
    #[instrument(name = "proof.checkout_of", level = "info", skip_all, fields(audit_id = %audit, head), err)]
    pub async fn of_head(target: &Path, audit: &AuditId, head: &str, config: ProofConfig) -> Result<Self, ProofError> {
        Self::of(target, audit, Err("nobody needs the old code"), head, config).await
    }

    /// `old` is a commit, or why there is none.
    async fn of(
        target: &Path,
        audit: &AuditId,
        old: Result<&str, &str>,
        head: &str,
        config: ProofConfig,
    ) -> Result<Self, ProofError> {
        let folder = Folder::new(target, audit)?;
        let packages = Packages::new(folder.path().join("packages"))?;
        let empty = folder.path().join("empty");
        std::fs::create_dir(&empty)?;
        for jail in [Jail::to_build(&empty, &packages), Jail::to_try(&empty, &packages)] {
            match jail.run("true", &[], CHECK_TIMEOUT).await {
                Ok(run) if run.exit_code == 0 => {}
                Ok(run) => return Err(ProofError::Sandbox(run.output)),
                Err(e) => return Err(ProofError::Sandbox(e.to_string())),
            }
        }

        // One after the other: both builds write into the same `packages`.
        let old = match old {
            Ok(commit) => build(target, commit, folder.path().join("old"), &packages, &config).await?,
            Err(why) => Err(why.to_string()),
        };
        let new = build(target, head, folder.path().join("new"), &packages, &config).await?;
        info!(old_unusable = ?old.as_ref().err(), new_unusable = ?new.as_ref().err(), "proof: checkouts made");
        Ok(Self {
            config,
            packages,
            old,
            new,
            folder,
        })
    }

    /// The built checkout of `version`, or why there is none. A run never changes
    /// it, so whoever changes it changes every later proof.
    pub fn built(&self, version: Version) -> Result<&Path, &str> {
        let built = match version {
            Version::Old => &self.old,
            Version::New => &self.new,
        };
        built.as_deref().map_err(String::as_str)
    }

    /// How they were built, in this order.
    pub fn build_commands(&self) -> Vec<String> {
        build_commands(&self.source(Version::New), &self.config.build_commands)
    }

    pub fn config(&self) -> &ProofConfig {
        &self.config
    }

    /// Where the code of `version` is, also when it could not be built. The old one
    /// is not there when its commit is not recorded.
    fn source(&self, version: Version) -> PathBuf {
        self.folder.path().join(match version {
            Version::Old => "old",
            Version::New => "new",
        })
    }

    /// Run a proof on both versions.
    pub async fn prove(&self, start_command: &str, script: &str) -> Proof {
        Proof {
            start_command: start_command.to_string(),
            script: script.to_string(),
            old: self.prove_on(Version::Old, start_command, script).await,
            new: self.prove_on(Version::New, start_command, script).await,
        }
    }

    /// Run a proof on one version.
    #[instrument(name = "proof.run", level = "info", skip_all, fields(version = ?version))]
    pub async fn prove_on(&self, version: Version, start_command: &str, script: &str) -> ProofRuns {
        let checkout = match self.built(version) {
            Ok(checkout) => checkout,
            Err(why) => return not_run(why.to_string(), Vec::new()),
        };
        let jail = Jail::to_try(checkout, &self.packages);
        let tenths = (self.config.start_timeout.as_millis() / 100).to_string();
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            let args = [start_command, script, &tenths];
            match jail.run(TRY, &args, self.config.run_timeout).await {
                Ok(run) => runs.push(ProofRun {
                    exit_code: run.exit_code,
                    output: described(run, self.config.run_timeout),
                }),
                Err(e) => return not_run(format!("the sandbox could not be started: {e}"), runs),
            }
        }
        let runs = ProofRuns { not_run: None, runs };
        info!(verdict = ?runs.verdict(), exits = ?runs.runs.iter().map(|r| r.exit_code).collect::<Vec<_>>(), "proof: ran");
        runs
    }
}

fn not_run(why: String, runs: Vec<ProofRun>) -> ProofRuns {
    ProofRuns {
        not_run: Some(why),
        runs,
    }
}

/// The output, with a last line about the time limit when that ended the run.
fn described(run: JailRun, limit: Duration) -> String {
    if !run.timed_out {
        return run.output;
    }
    format!(
        "{}\nstopped after {} s, its time limit",
        run.output.trim_end(),
        limit.as_secs_f64()
    )
}

/// Copy `commit` out of `target` into `checkout`, and build it there.
async fn build(
    target: &Path,
    commit: &str,
    checkout: PathBuf,
    packages: &Packages,
    config: &ProofConfig,
) -> Result<Built, ProofError> {
    check_out(target, commit, &checkout)
        .await
        .map_err(|why| ProofError::Checkout {
            commit: commit.to_string(),
            why,
        })?;
    // Now, because a build can write lock files.
    let (lending, from) = (packages.clone(), checkout.clone());
    let lent = tokio::task::spawn_blocking(move || lending.lend_repositories(&from)).await;
    lent.map_err(std::io::Error::other)??;
    let jail = Jail::to_build(&checkout, packages);
    for command in build_commands(&checkout, &config.build_commands) {
        debug!(commit, command, "proof: building");
        let failed = match jail.run(&command, &[], config.build_timeout).await {
            Ok(run) if run.exit_code == 0 => continue,
            Ok(run) => {
                let code = run.exit_code;
                format!(
                    "`{command}` ended with exit {code}:\n{}",
                    described(run, config.build_timeout)
                )
            }
            Err(e) => format!("`{command}` could not be started: {e}"),
        };
        return Ok(Err(format!("commit {commit} does not build: {failed}")));
    }
    Ok(Ok(checkout))
}

/// Far more than any `pyproject.toml` has.
const PYPROJECT_MAX_BYTES: u64 = 1024 * 1024;

/// `configured`, or else what the files in the root of `checkout` ask for. Code
/// without either needs no build: a script, for example.
fn build_commands(checkout: &Path, configured: &[String]) -> Vec<String> {
    if !configured.is_empty() {
        return configured.to_vec();
    }
    let mut commands = Vec::new();
    if checkout.join("Cargo.toml").exists() {
        commands.push("cargo build --workspace".to_string());
    }
    // Many a `pyproject.toml` only configures a linter.
    let pyproject = start_of(&checkout.join("pyproject.toml"), PYPROJECT_MAX_BYTES).unwrap_or_default();
    if checkout.join("uv.lock").exists() || pyproject.lines().any(|line| line.trim() == "[project]") {
        commands.push("uv sync".to_string());
    }
    commands
}

/// The first `max` bytes of the file at `path`. A link is not followed: this runs outside of
/// the jail, and the code of the target can link to any file of the user.
fn start_of(path: &Path, max: u64) -> std::io::Result<String> {
    if !path.symlink_metadata()?.is_file() {
        return Err(std::io::Error::other("it is no regular file"));
    }
    let mut start = Vec::new();
    std::fs::File::open(path)?.take(max).read_to_end(&mut start)?;
    Ok(String::from_utf8_lossy(&start).into_owned())
}

/// A repository of its own with the history of `commit`, and no other branch or
/// remote. A worktree of the target would not do: in the jail its git directory is
/// not there, and a proof or a build that asks git would fail.
async fn check_out(target: &Path, commit: &str, checkout: &Path) -> Result<(), String> {
    std::fs::create_dir(checkout).map_err(|e| e.to_string())?;
    // Without `--template=`, hooks of the user could be copied and run.
    command(checkout, "git", &["init", "-q", "--template="]).await?;
    let target = target.to_str().ok_or("the path of the target is not UTF-8")?;
    let any_commit = "git -c uploadpack.allowAnySHA1InWant=true upload-pack";
    command(
        checkout,
        "git",
        &["fetch", "-q", "--no-tags", "--upload-pack", any_commit, target, commit],
    )
    .await?;
    records::check_out(checkout, commit).await?;
    // It names the path of the target.
    std::fs::remove_file(checkout.join(".git/FETCH_HEAD")).map_err(|e| e.to_string())
}

/// Git's settings for a checkout: they keep the hooks of the user and its own jobs in the
/// background away.
const GIT_SETTINGS: [(&str, &str); 4] = [
    ("core.hooksPath", "/dev/null"),
    ("gc.auto", "0"),
    ("maintenance.auto", "false"),
    ("core.logAllRefUpdates", "false"),
];

/// Run git, or a script that does, and return the start of its stdout. It dies with this
/// future, and its children too.
async fn command(repo: &Path, program: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = scrubbed(Command::new(program));
    cmd.current_dir(repo).env("LC_ALL", "C").args(args);
    cmd.env("GIT_CONFIG_COUNT", GIT_SETTINGS.len().to_string());
    for (number, (key, value)) in GIT_SETTINGS.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{number}"), key);
        cmd.env(format!("GIT_CONFIG_VALUE_{number}"), value);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let run = spawn_with_process_group(cmd, GIT_TIMEOUT_SECS, KillStrategy::Pgid, PersistConfig::default())
        .await
        .map_err(|e| format!("{program} could not be started: {e}"))?;
    if run.exit_code != 0 {
        return Err(format!("{program} {} failed: {}", args[0], run.stderr.trim()));
    }
    Ok(run.stdout)
}

#[cfg(test)]
pub(crate) mod tests;
