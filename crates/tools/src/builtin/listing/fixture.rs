//! A git repository in a temporary folder, for the tests of the tools that
//! list files.

use std::path::Path;
use std::sync::Arc;

use tempfile::TempDir;

use crate::denylist::BashDenylist;
use crate::env::scrubbed;
use crate::router::LaneRouter;
use crate::sandbox::SandboxMode;
use crate::tool::ToolContext;

/// Holds `files`, none of them added, and ignores `target/`.
pub(crate) fn repo(files: &[&str]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    write(dir.path(), ".gitignore", "target/\n");
    for file in files {
        write(dir.path(), file, "x\n");
    }
    dir
}

fn write(root: &Path, file: &str, content: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

pub(crate) fn git(root: &Path, args: &[&str]) {
    let status = scrubbed(std::process::Command::new("git"))
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// The working directory is contained, and the lane is sandboxed where bwrap
/// works.
pub(crate) fn ctx(root: &Path) -> ToolContext {
    ToolContext {
        working_dir: root.to_path_buf(),
        router: Arc::new(LaneRouter::new(SandboxMode::Preferred).unwrap()),
        sandbox: SandboxMode::Preferred,
        path_deny_patterns: Vec::new(),
        bash_denylist: Arc::new(BashDenylist::with_base()),
        persist_base: None,
        invocation_id: None,
    }
}

/// Change what may be done with `folder` in `root`: 0 lets nobody open it.
pub(crate) fn set_mode(root: &Path, folder: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.join(folder), std::fs::Permissions::from_mode(mode)).unwrap();
}
