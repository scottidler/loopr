//! A git repo for a test.

use std::path::Path;

use crate::ops;

pub(crate) struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    /// On the branch `main`, without a commit.
    pub(crate) fn unborn() -> Self {
        let repo = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        repo.git(&["config", "user.email", "test@example.com"]);
        repo.git(&["config", "user.name", "Test"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        // No hook of the host, and none that a test installs.
        repo.git(&["config", "core.hooksPath", "/dev/null"]);
        repo
    }

    /// With one commit that is empty.
    pub(crate) fn new() -> Self {
        let repo = Self::unborn();
        repo.git(&["commit", "--quiet", "--allow-empty", "-m", "init"]);
        repo
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    /// What `git` prints, trimmed.
    pub(crate) fn git(&self, args: &[&str]) -> String {
        let out = ops::stdout_of(self.path(), args).unwrap();
        String::from_utf8_lossy(&out).trim().to_string()
    }

    pub(crate) fn write(&self, file: &str, content: &str) {
        let path = self.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// `None` when there is no such file.
    pub(crate) fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.path().join(file)).ok()
    }

    pub(crate) fn commit(&self, file: &str, content: &str) {
        self.write(file, content);
        self.git(&["add", "--force", "--", file]);
        self.git(&["commit", "--quiet", "-m", file]);
    }

    /// A detached worktree in a folder of its own.
    pub(crate) fn linked_worktree(&self) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        self.git(&["worktree", "add", "--quiet", "--detach", dir.path().to_str().unwrap()]);
        dir
    }
}
