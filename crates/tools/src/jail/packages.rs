//! The packages that a jail gets: the caches of the user below, and above them a
//! folder of the caller for what a build downloads. The user's caches stay as they are.
//!
//! The caches of the registries are shown whole. A cache also has the code of other
//! projects of the user: git repositories that some project depends on, and packages
//! that were built from a folder. Those are hidden. A git repository is lent to the
//! jail when a lock file of the checked code names it.

use std::collections::BTreeSet;
use std::ffi::CString;
use std::io::{Error, ErrorKind, Result};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};

use tracing::{debug, instrument};

use super::{CARGO_HOME, UV_CACHE, home_of};

const LOCK_FILES: [&str; 2] = ["Cargo.lock", "uv.lock"];

/// Buckets of uv's cache with repositories, and with whole environments.
const HIDDEN_BUCKETS: [&str; 2] = ["git-v", "environments-v"];

/// What uv has built itself, by where the source was. Not hidden is what came from a
/// registry.
const HIDDEN_BUILDS: [&str; 3] = ["git", "path", "editable"];

/// Folders for packages, below one folder of the caller.
#[derive(Debug, Clone)]
pub struct Packages {
    pub(super) caches: [Cache; 3],
    git: Vec<Repositories>,
    /// The cache of uv on the host and what lies on top of it.
    uv: Option<(PathBuf, PathBuf)>,
}

/// One cache, and its path in the jail.
#[derive(Debug, Clone)]
pub(super) struct Cache {
    /// What lies below `new`, the lowest one first. It is only read.
    pub(super) below: Vec<PathBuf>,
    /// What is written.
    pub(super) new: PathBuf,
    /// Of the overlay. Empty.
    pub(super) work: PathBuf,
    pub(super) inside: String,
}

/// The git repositories of one tool on the host, and where the lent ones go.
#[derive(Debug, Clone)]
struct Repositories {
    host: PathBuf,
    lent: PathBuf,
    /// From the folder of a repository to its git directory.
    git_dir: &'static str,
}

impl Packages {
    pub fn new(folder: PathBuf) -> Result<Self> {
        Self::over(
            folder,
            home_of("CARGO_HOME", ".cargo"),
            home_of("UV_CACHE_DIR", ".cache/uv"),
        )
    }

    /// The same over other caches than those of the user: a home folder of cargo, and a
    /// cache of uv.
    pub fn over(folder: PathBuf, cargo: Option<PathBuf>, uv: Option<PathBuf>) -> Result<Self> {
        let cache = |name: &str, below: Vec<PathBuf>, inside: String| -> Result<Cache> {
            let (new, work) = (folder.join(name).join("new"), folder.join(name).join("work"));
            std::fs::create_dir_all(&new)?;
            std::fs::create_dir_all(&work)?;
            Ok(Cache {
                below,
                new,
                work,
                inside,
            })
        };
        let existing = |path: PathBuf| Some(path).filter(|p| p.is_dir());
        let uv = uv.and_then(existing);
        let mut uv_below: Vec<PathBuf> = uv.clone().into_iter().collect();
        if let Some(uv) = &uv {
            let hidden = folder.join("uv").join("hidden");
            hide_other_projects(uv, &hidden)?;
            uv_below.push(hidden);
        }
        let registry = cargo.as_ref().and_then(|c| existing(c.join("registry")));
        let caches = [
            cache(
                "registry",
                registry.into_iter().collect(),
                format!("{CARGO_HOME}/registry"),
            )?,
            cache("git", Vec::new(), format!("{CARGO_HOME}/git"))?,
            cache("uv", uv_below, UV_CACHE.to_string())?,
        ];
        let mut git = Vec::new();
        if let Some(host) = cargo.and_then(|c| existing(c.join("git"))) {
            let lent = caches[1].new.clone();
            git.push(Repositories {
                host,
                lent,
                git_dir: "",
            });
        }
        let new = &caches[2].new;
        for bucket in uv.iter().flat_map(|uv| names_in(uv)) {
            if bucket.starts_with("git-v") {
                git.push(Repositories {
                    host: uv.iter().map(|uv| uv.join(&bucket)).collect(),
                    lent: new.join(&bucket),
                    git_dir: ".git",
                });
            }
        }
        let uv = uv.map(|uv| (uv, new.clone()));
        Ok(Self { caches, git, uv })
    }

    /// Copy the repositories that a lock file in `checkout` names out of the caches of
    /// the user, with what uv has built from the locked commits. A repository that is in
    /// no cache has to be downloaded.
    #[instrument(name = "jail.lend_repositories", level = "debug", skip_all, err)]
    pub fn lend_repositories(&self, checkout: &Path) -> Result<()> {
        let mut locked = Locked::default();
        locked.read_all(checkout)?;
        if locked.urls.is_empty() {
            return Ok(());
        }
        for cache in &self.git {
            for name in names_in(&cache.host.join("db")) {
                let git_dir = cache.host.join("db").join(&name).join(cache.git_dir);
                if url_of(&git_dir).is_none_or(|url| !locked.urls.contains(&url)) {
                    continue;
                }
                debug!(repository = name, "jail: lent");
                for part in ["db", "checkouts"] {
                    let below = Path::new(part).join(&name);
                    copy(&cache.host.join(&below), &cache.lent.join(&below))?;
                }
            }
        }
        if let Some((uv, new)) = &self.uv {
            for bucket in names_in(uv).filter(|name| name.starts_with("sdists-v")) {
                let builds = Path::new(&bucket).join("git");
                for repository in names_in(&uv.join(&builds)) {
                    let builds = builds.join(repository);
                    // The name is the start of the commit.
                    let is_locked = |name: &String| locked.commits.iter().any(|c| c.starts_with(name.as_str()));
                    for commit in names_in(&uv.join(&builds)).filter(is_locked) {
                        let build = uv.join(&builds).join(&commit);
                        copy(&build, &new.join(&builds).join(&commit))?;
                        for archive in archives_of(&build)? {
                            copy(&uv.join(&archive), &new.join(&archive))?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Fill the layer `hidden` with the marks that take the code of other projects out of
/// the layer `uv` below it.
fn hide_other_projects(uv: &Path, hidden: &Path) -> Result<()> {
    std::fs::create_dir_all(hidden)?;
    for bucket in names_in(uv) {
        if HIDDEN_BUCKETS.iter().any(|start| bucket.starts_with(start)) {
            hide(&hidden.join(&bucket))?;
        }
        if !bucket.starts_with("sdists-v") {
            continue;
        }
        for kind in HIDDEN_BUILDS {
            let builds = uv.join(&bucket).join(kind);
            if !builds.is_dir() {
                continue;
            }
            hide(&hidden.join(&bucket).join(kind))?;
            // The files of what was built lie among those of the public packages.
            for archive in archives_of(&builds)? {
                hide(&hidden.join(archive))?;
            }
        }
    }
    Ok(())
}

/// The mark of an overlay for a name that is gone. Everybody may make this device.
fn hide(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `name` is a string that ends with 0 and lives long enough.
    match unsafe { libc::mknod(name.as_ptr(), libc::S_IFCHR, 0) } {
        0 => Ok(()),
        _ => match Error::last_os_error() {
            // Two builds can share their files.
            e if e.kind() == ErrorKind::AlreadyExists => Ok(()),
            e => Err(e),
        },
    }
}

/// Where the links below `builds` lead, as `archive-v0/<name>` in the cache of uv.
fn archives_of(builds: &Path) -> Result<Vec<PathBuf>> {
    let mut archives = Vec::new();
    for entry in std::fs::read_dir(builds)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            archives.extend(archives_of(&entry.path())?);
        } else if kind.is_symlink() {
            let to = std::fs::read_link(entry.path())?;
            let last: Vec<Component> = to.components().rev().take(2).collect();
            if let [name @ Component::Normal(_), Component::Normal(bucket)] = last[..]
                && bucket.as_bytes().starts_with(b"archive-v")
            {
                archives.push(Path::new(bucket).join(name));
            }
        }
    }
    Ok(archives)
}

/// What the lock files name.
#[derive(Debug, Default)]
struct Locked {
    urls: BTreeSet<String>,
    commits: BTreeSet<String>,
}

impl Locked {
    /// Every lock file below `folder`, without following a link.
    fn read_all(&mut self, folder: &Path) -> Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let (kind, name) = (entry.file_type()?, entry.file_name());
            if kind.is_dir() && name != ".git" {
                self.read_all(&entry.path())?;
            } else if kind.is_file() && LOCK_FILES.iter().any(|lock| name == *lock) {
                self.read(&String::from_utf8_lossy(&std::fs::read(entry.path())?));
            }
        }
        Ok(())
    }

    /// Cargo writes `source = "git+<url>?tag=v1#<commit>"`, and uv
    /// `source = { git = "<url>?tag=v1#<commit>" }`.
    fn read(&mut self, lock: &str) {
        for before in ["\"git+", "git = \""] {
            for rest in lock.split(before).skip(1) {
                let source = rest.split('"').next().unwrap_or_default();
                let (url, commit) = source.split_once('#').unwrap_or((source, ""));
                self.urls.insert(canonical(url.split('?').next().unwrap_or_default()));
                if !commit.is_empty() {
                    self.commits.insert(commit.to_string());
                }
            }
        }
    }
}

/// The repository in `git_dir`, from the note that git writes at every fetch. Without it
/// nobody knows whose code it is.
fn url_of(git_dir: &Path) -> Option<String> {
    let fetched = std::fs::read(git_dir.join("FETCH_HEAD")).ok()?;
    let fetched = String::from_utf8_lossy(&fetched);
    // `<commit> <tab> <mark> <tab> tag 'v1' of <url>`
    let url = fetched.lines().next()?.split_whitespace().last()?;
    Some(canonical(url))
}

/// One form for all ways to write the address of a repository: tools and git leave out
/// the scheme, the user or the end.
fn canonical(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split('/').next().unwrap_or_default();
    let rest = host.rfind('@').map_or(rest, |at| &rest[at + 1..]);
    let rest = rest.trim_end_matches('/');
    rest.trim_end_matches(".git").replace(':', "/").to_lowercase()
}

/// The names in `folder`, none when it cannot be read.
fn names_in(folder: &Path) -> impl Iterator<Item = String> + use<> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().into_string().ok())
}

/// Nothing happens when `from` is not there, or `to` is.
fn copy(from: &Path, to: &Path) -> Result<()> {
    if to.symlink_metadata().is_ok() {
        return Ok(());
    }
    let kind = match from.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        found => found?.file_type(),
    };
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if kind.is_symlink() {
        return symlink(std::fs::read_link(from)?, to);
    }
    if !kind.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let name = entry?.file_name();
        copy(&from.join(&name), &to.join(&name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
