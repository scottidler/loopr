#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

use super::patch::Patch;
use super::{FileLists, Snapshot};

struct Repo {
    dir: TempDir,
    base: String,
}

impl Repo {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let repo = Self {
            base: String::new(),
            dir,
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "test@example.com"]);
        repo.git(&["config", "user.name", "Test"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        repo.write("a.txt", "one\n");
        repo.write("b.txt", "two\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "initial"]);
        let base = repo.git(&["rev-parse", "HEAD"]);
        Self { base, ..repo }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, content: &str) {
        let file = self.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned().trim().to_string()
    }

    async fn snapshot(&self) -> Snapshot {
        Snapshot::take(self.path(), &self.base).await.unwrap()
    }

    async fn patch(&self) -> Patch {
        Patch::take(self.path(), &self.base, &self.snapshot().await)
            .await
            .unwrap()
    }
}

fn lists(changed: &[&str], created: &[&str], deleted: &[&str]) -> FileLists {
    let owned = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect();
    FileLists {
        changed: owned(changed),
        created: owned(created),
        deleted: owned(deleted),
    }
}

#[tokio::test]
async fn trace_files_lists_do_not_depend_on_what_is_committed() {
    let repo = Repo::new();
    let start = repo.snapshot().await;
    repo.write("a.txt", "ONE\n");
    repo.write("new dir/\u{fc}.txt", "new\n");
    std::fs::remove_file(repo.path().join("b.txt")).unwrap();
    let expected = lists(&["a.txt"], &["new dir/\u{fc}.txt"], &["b.txt"]);
    assert_eq!(repo.snapshot().await.since(&start), expected);
    repo.git(&["add", "a.txt", "new dir"]);
    assert_eq!(repo.snapshot().await.since(&start), expected);
    repo.git(&["commit", "-q", "-am", "work"]);
    assert_eq!(repo.snapshot().await.since(&start), expected);
}

#[tokio::test]
async fn trace_files_lists_a_file_that_comes_back() {
    let repo = Repo::new();
    repo.write("a.txt", "ONE\n");
    repo.write("new.txt", "new\n");
    std::fs::remove_file(repo.path().join("b.txt")).unwrap();
    let start = repo.snapshot().await;
    repo.write("a.txt", "one\n");
    repo.write("b.txt", "two\n");
    std::fs::remove_file(repo.path().join("new.txt")).unwrap();
    let end = repo.snapshot().await;
    assert_eq!(end.since(&start), lists(&["a.txt"], &["b.txt"], &["new.txt"]));
    assert_eq!(end.paths().count(), 0);
}

#[tokio::test]
async fn trace_files_lists_a_changed_executable_bit() {
    for content in ["one\n", "differs from the base already\n"] {
        let repo = Repo::new();
        repo.write("a.txt", content);
        let start = repo.snapshot().await;
        std::fs::set_permissions(repo.path().join("a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(repo.snapshot().await.since(&start), lists(&["a.txt"], &[], &[]));
    }
}

#[tokio::test]
async fn trace_files_leaves_out_the_harness_store_and_ignored_files() {
    let repo = Repo::new();
    let start = repo.snapshot().await;
    repo.write(".gitignore", "target/\n");
    repo.write("target/out.bin", "x\n");
    repo.write(".loopr/taskstore/works.jsonl", "{}\n");
    let end = repo.snapshot().await;
    assert_eq!(end.since(&start), lists(&[], &[".gitignore"], &[]));
    let patch = repo.patch().await;
    assert!(patch.text.contains("+target/"));
    assert!(!patch.text.contains("taskstore"), "{}", patch.text);
}

#[tokio::test]
async fn trace_files_ignores_a_path_that_only_left_the_index() {
    let repo = Repo::new();
    let start = repo.snapshot().await;
    repo.git(&["rm", "-q", "--cached", "a.txt", "b.txt"]);
    repo.write("b.txt", "TWO\n");
    assert_eq!(repo.snapshot().await.since(&start), lists(&["b.txt"], &[], &[]));
}

#[tokio::test]
async fn trace_files_patch_holds_everything_and_leaves_the_index_alone() {
    let repo = Repo::new();
    repo.write("a.txt", "ONE\n");
    repo.git(&["commit", "-q", "-am", "the agent's own"]);
    repo.write("new dir/[x].txt", "new\n");
    std::fs::write(repo.path().join("image.bin"), [0u8, 1, 2, 0]).unwrap();
    std::fs::remove_file(repo.path().join("b.txt")).unwrap();
    let status = repo.git(&["status", "--porcelain"]);

    let patch = repo.patch().await;

    assert_eq!(repo.git(&["status", "--porcelain"]), status);
    assert_eq!(patch.large_files, []);
    let git_dir = std::fs::read_dir(repo.path().join(".git")).unwrap();
    assert!(
        git_dir
            .map(|e| e.unwrap().file_name())
            .all(|n| n != "index.loopr-patch")
    );
    // The patch alone brings the whole tree back.
    let other = TempDir::new().unwrap();
    let target = other.path().join("clone");
    repo.git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        target.to_str().unwrap(),
        &repo.base,
    ]);
    let file = other.path().join("patch");
    std::fs::write(&file, &patch.text).unwrap();
    repo.git(&["-C", target.to_str().unwrap(), "apply", file.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(target.join("a.txt")).unwrap(), "ONE\n");
    assert_eq!(
        std::fs::read_to_string(target.join("new dir/[x].txt")).unwrap(),
        "new\n"
    );
    assert_eq!(std::fs::read(target.join("image.bin")).unwrap(), [0u8, 1, 2, 0]);
    assert!(!target.join("b.txt").exists());
}

#[tokio::test]
async fn trace_files_patch_names_a_large_file_without_its_content() {
    let repo = Repo::new();
    let large = "x\n".repeat(600_000);
    repo.write("large.txt", &large);
    repo.write("small.txt", "small\n");
    let patch = repo.patch().await;
    assert_eq!(
        serde_json::to_value(&patch.large_files).unwrap(),
        serde_json::json!([{ "path": "large.txt", "bytes": 1_200_000 }])
    );
    assert!(patch.text.contains("+small"));
    assert!(!patch.text.contains("large.txt"));

    // Its content is in the base now, and a deletion would print it.
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "large"]);
    let repo = Repo {
        base: repo.git(&["rev-parse", "HEAD"]),
        ..repo
    };
    std::fs::remove_file(repo.path().join("large.txt")).unwrap();
    let patch = repo.patch().await;
    assert_eq!(patch.large_files.len(), 1);
    assert_eq!(patch.text, "");
}

#[tokio::test]
async fn trace_files_snapshot_without_a_base_is_an_error() {
    let repo = Repo::new();
    let missing = "0123456789012345678901234567890123456789";
    assert!(Snapshot::take(repo.path(), missing).await.is_err());
}

#[tokio::test]
async fn error_of_a_failed_git_does_not_list_the_removed_variables() {
    // `cargo test` sets it, so no test changes the environment of the others.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    tools::env::register_secret("CARGO_MANIFEST_DIR");
    let error = super::output(super::git::git(Path::new("/")).arg("no-such-verb"), Vec::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("no-such-verb"), "{error}");
    assert!(!error.contains("CARGO_MANIFEST_DIR"), "{error}");
}

/// Git shows a file without a NUL as text, whatever its encoding is.
#[tokio::test]
async fn trace_files_patch_names_a_file_that_is_not_utf8() {
    let repo = Repo::new();
    let odd = "odd \u{e9} \"[x]\".txt";
    std::fs::write(repo.path().join(odd), b"caf\xe9\ndiff --git a/a.txt b/a.txt\n").unwrap();
    std::fs::write(repo.path().join("latin.txt"), b"caf\xe9\n").unwrap();
    std::fs::write(repo.path().join("image.bin"), [0u8, 0xff]).unwrap();
    repo.write("a.txt", "ONE \u{e9}\n");
    repo.write("z.txt", "last\n");
    let patch = repo.patch().await;
    assert_eq!(patch.not_utf8, ["latin.txt", odd]);
    assert!(
        !patch.text.contains("latin") && !patch.text.contains("odd"),
        "{}",
        patch.text
    );
    assert!(!patch.text.contains('\u{fffd}'), "{}", patch.text);
    for whole in ["+ONE \u{e9}\n", "+last\n", "image.bin", "GIT binary patch"] {
        assert!(patch.text.contains(whole), "{whole}: {}", patch.text);
    }
}

#[tokio::test]
async fn an_edit_of_the_same_size_from_the_moment_of_the_index_is_in_the_patch() {
    let repo = Repo::new();
    // Git compares size and whole seconds alone then, so the test needs no luck.
    repo.git(&["config", "core.checkStat", "minimal"]);
    repo.git(&["config", "core.trustctime", "false"]);
    let then = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let set_time = |path: &str| {
        let file = std::fs::File::options().write(true).open(repo.path().join(path));
        file.unwrap().set_modified(then).unwrap();
    };
    set_time("a.txt");
    repo.git(&["update-index", "--refresh"]);
    repo.write("a.txt", "ONE\n");
    set_time("a.txt");
    set_time(".git/index");
    let patch = repo.patch().await;
    assert!(patch.text.contains("-one\n+ONE\n"), "{:?}", patch.text);
}

#[tokio::test]
async fn a_patch_of_some_files_has_no_other_ones_and_names_what_it_lacks() {
    let repo = Repo::new();
    repo.write("a.txt", "ONE\n");
    repo.write("new.txt", "new\n");
    repo.write("mine/new.txt", "mine\n");
    repo.write("mine/large.txt", &"x\n".repeat(600_000));
    repo.write("large.txt", &"x\n".repeat(600_000));
    std::fs::write(repo.path().join("mine/latin.txt"), b"caf\xe9\n").unwrap();
    let snapshot = repo.snapshot().await;
    let of = async |start: &'static str| {
        let patch = Patch::take_of(repo.path(), &repo.base, &snapshot, |path| path.starts_with(start));
        patch.await.unwrap()
    };
    let mine = of("mine/").await;
    assert!(
        mine.text.contains("+mine\n") && mine.text.matches("diff --git").count() == 1,
        "{}",
        mine.text
    );
    let missing = mine.what_is_missing();
    assert_eq!(
        missing,
        "Changed too, and too large or no text: \"mine/large.txt\", \"mine/latin.txt\"."
    );
    let a = of("a.txt").await;
    assert!(
        a.text.contains("+ONE\n") && a.text.matches("diff --git").count() == 1,
        "{}",
        a.text
    );
    assert_eq!(a.what_is_missing(), "");
}
