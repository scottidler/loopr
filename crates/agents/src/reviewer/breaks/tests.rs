#![allow(clippy::unwrap_used)]

use std::future::Future;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use llm::CallContext;
use telemetry::Trace;
use tempfile::TempDir;
use tokio::sync::Notify;

use super::applied::{Applied, store};
use super::{Break, Breaks, BreaksError, Limits, Outcome, Trial, Unclear, edit, restore_leftover};
use crate::check::{CheckOutcome, CheckRunner, ProductionCheckRunner};

mod refused;

const WALK: &str = "\
/// Skips hidden files.
pub fn walk(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    true
}

pub fn twice() {
    let _ = 1;
    let _ = 1;
}

#[cfg(test)]
mod tests {
    #[test]
    fn hidden_is_skipped() {
        assert!(!super::walk(\".git\"));
    }
}
";
pub(super) const OLD: &str = "        return false;";
pub(super) const GREEN: &str = "test tests::hidden_is_skipped ... ok\n";
pub(super) const RED: &str = "test tests::hidden_is_skipped ... FAILED\n";
pub(super) const NO_BUILD: &str =
    "error[E0425]: cannot find function `hidden_is_skipped` in this scope\nerror: could not compile `x`\n";
pub(super) const LIMITS: Limits = Limits {
    max: 10,
    timeout: Duration::from_secs(60),
};

pub(super) struct Repo {
    dir: TempDir,
    pub(super) head: String,
    commands: Vec<String>,
}

impl Repo {
    pub(super) fn new() -> Self {
        let mut repo = Self {
            dir: TempDir::new().unwrap(),
            head: String::new(),
            commands: vec!["cargo test".to_string()],
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "test@example.com"]);
        repo.git(&["config", "user.name", "Test"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        repo.write("src/walk.rs", WALK);
        repo.write("README.md", "read me\n");
        repo.commit();
        repo
    }

    pub(super) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(super) fn write(&self, file: &str, content: impl AsRef<[u8]>) {
        let path = self.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn walk(&self) -> String {
        std::fs::read_to_string(self.path().join("src/walk.rs")).unwrap()
    }

    pub(super) fn commit(&mut self) {
        self.git(&["add", "-A", "-f"]);
        self.git(&["commit", "-q", "-m", "change"]);
        self.head = self.git(&["rev-parse", "HEAD"]);
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(self.path(), args)
    }

    pub(super) async fn begin<'a>(
        &'a self,
        runner: &'a dyn CheckRunner,
        limits: Limits,
    ) -> Result<Breaks<'a>, BreaksError> {
        Breaks::begin(self.path(), &self.head, runner, &self.commands, limits).await
    }

    async fn run(&self, runner: &dyn CheckRunner, brk: &Break) -> Result<Trial, BreaksError> {
        self.begin(runner, LIMITS).await.unwrap().run(brk).await
    }

    /// Leave the checkout as a killed daemon does, with `brk` applied.
    async fn killed_with(&self, brk: &Break) {
        let edit = edit::check(self.path(), &self.head, brk).await.unwrap().unwrap();
        let store = store(self.path()).await.unwrap();
        std::mem::forget(Applied::write(&store, &self.head, &brk.file, edit).unwrap());
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn a_break() -> Break {
    Break {
        test: "hidden_is_skipped".to_string(),
        file: "src/walk.rs".to_string(),
        old: OLD.to_string(),
        new: "        return true;".to_string(),
    }
}

fn broken_walk() -> String {
    WALK.replace(OLD, "        return true;")
}

pub(super) fn check(exit_code: i32, output: &str) -> CheckOutcome {
    CheckOutcome {
        command: "cargo test".to_string(),
        exit_code,
        combined_output: output.to_string(),
        persisted_output_path: None,
        duration_ms: 1,
        environment_error: None,
        overruled: None,
    }
}

fn no_verdict() -> CheckOutcome {
    CheckOutcome {
        environment_error: Some("timed out; killed after 600000ms".to_string()),
        ..check(-1, RED)
    }
}

/// Answers each run with what `answer` makes of the checkout.
pub(super) struct Runner<F> {
    answer: F,
    pub(super) runs: AtomicUsize,
}

pub(super) fn runner<F: Fn(&Path) -> Vec<CheckOutcome> + Send + Sync>(answer: F) -> Runner<F> {
    Runner {
        answer,
        runs: AtomicUsize::new(0),
    }
}

impl<F: Fn(&Path) -> Vec<CheckOutcome> + Send + Sync> CheckRunner for Runner<F> {
    fn run<'a>(
        &'a self,
        checkout: &'a Path,
        _commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { (self.answer)(checkout) })
    }
}

/// Never answers. Says when a run began, and keeps what the file held when the
/// run was dropped.
#[derive(Default)]
struct Hanging {
    began: Notify,
    at_drop: Mutex<Option<String>>,
}

struct Watch<'a>(&'a Hanging, PathBuf);

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        *self.0.at_drop.lock().unwrap() = std::fs::read_to_string(&self.1).ok();
    }
}

impl CheckRunner for Hanging {
    fn run<'a>(
        &'a self,
        checkout: &'a Path,
        _commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let _watch = Watch(self, checkout.join("src/walk.rs"));
            self.began.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn a_failed_check_that_names_the_test_is_caught() {
    let repo = Repo::new();
    let red = runner(|checkout| {
        let broken = std::fs::read_to_string(checkout.join("src/walk.rs")).unwrap() == broken_walk();
        vec![if broken { check(101, RED) } else { check(0, GREEN) }]
    });
    let trial = repo.run(&red, &a_break()).await.unwrap();
    assert_eq!(trial.outcome, Outcome::Caught);
    assert_eq!(trial.checks[0].exit_code, 101);
}

#[tokio::test]
async fn green_checks_are_weak_whatever_they_print() {
    let repo = Repo::new();
    for printed in [GREEN, RED, NO_BUILD, ""] {
        let trial = repo
            .run(&runner(|_| vec![check(0, printed)]), &a_break())
            .await
            .unwrap();
        assert_eq!(trial.outcome, Outcome::Weak, "{printed}");
    }
}

#[tokio::test]
async fn one_red_check_among_green_ones_is_not_weak() {
    let mut repo = Repo::new();
    repo.commands.push("cargo clippy".to_string());
    let clippy = runner(|_| vec![check(0, GREEN), check(1, "error: unused variable\n")]);
    let trial = repo.run(&clippy, &a_break()).await.unwrap();
    assert_eq!(trial.outcome, Outcome::Unclear(Unclear::NotNamed));
    let both = runner(|_| vec![check(1, "error: unused\n"), check(101, RED)]);
    assert_eq!(repo.run(&both, &a_break()).await.unwrap().outcome, Outcome::Caught);
}

#[tokio::test]
async fn a_build_that_fails_is_unclear() {
    let repo = Repo::new();
    let trial = repo
        .run(&runner(|_| vec![check(101, NO_BUILD)]), &a_break())
        .await
        .unwrap();
    assert_eq!(trial.outcome, Outcome::Unclear(Unclear::NotNamed));
    assert_eq!(trial.checks[0].combined_output, NO_BUILD);
}

#[tokio::test]
async fn a_failure_of_other_tests_only_is_unclear() {
    let repo = Repo::new();
    let printed = format!("{GREEN}test tests::hidden_is_skipped_too ... FAILED\n");
    let trial = repo
        .run(&runner(|_| vec![check(101, &printed)]), &a_break())
        .await
        .unwrap();
    assert_eq!(trial.outcome, Outcome::Unclear(Unclear::NotNamed));
}

/// A run that was stopped can have printed the failure before.
#[tokio::test]
async fn a_check_without_a_verdict_is_unclear() {
    let mut repo = Repo::new();
    let trial = repo.run(&runner(|_| vec![no_verdict()]), &a_break()).await.unwrap();
    let Outcome::Unclear(Unclear::NoVerdict { command, detail }) = trial.outcome else {
        panic!("{trial:?}");
    };
    assert_eq!(command, "cargo test");
    assert!(detail.contains("timed out"), "{detail}");

    repo.commands.push("cargo clippy".to_string());
    let half = runner(|_| vec![check(0, GREEN), no_verdict()]);
    let trial = repo.run(&half, &a_break()).await.unwrap();
    assert!(matches!(trial.outcome, Outcome::Unclear(Unclear::NoVerdict { .. })));
}

#[tokio::test]
async fn checks_that_did_not_all_run_are_unclear() {
    let mut repo = Repo::new();
    repo.commands.push("cargo clippy".to_string());
    for ran in [vec![], vec![check(0, GREEN)]] {
        let trial = repo.run(&runner(|_| ran.clone()), &a_break()).await.unwrap();
        assert!(
            matches!(trial.outcome, Outcome::Unclear(Unclear::NoVerdict { .. })),
            "{trial:?}"
        );
    }
}

#[tokio::test]
async fn the_time_limit_stops_the_run_and_every_later_one() {
    let repo = Repo::new();
    let hanging = Hanging::default();
    let limits = Limits {
        timeout: Duration::from_millis(50),
        ..LIMITS
    };
    let mut breaks = repo.begin(&hanging, limits).await.unwrap();
    let brk = a_break();
    let first = tokio::time::timeout(Duration::from_secs(20), breaks.run(&brk));
    let first = first.await.expect("the limit stops the run").unwrap();
    assert_eq!(first.outcome, Outcome::Unclear(Unclear::OutOfTime));
    assert_eq!(repo.walk(), WALK);

    *hanging.at_drop.lock().unwrap() = None;
    assert_eq!(
        breaks.run(&a_break()).await.unwrap().outcome,
        Outcome::Unclear(Unclear::OutOfTime)
    );
    assert!(hanging.at_drop.lock().unwrap().is_none(), "a second run was started");
}

#[tokio::test]
async fn only_breaks_that_run_count_against_the_limit() {
    let repo = Repo::new();
    let green = runner(|_| vec![check(0, GREEN)]);
    let mut breaks = repo.begin(&green, Limits { max: 1, ..LIMITS }).await.unwrap();
    let refused = Break {
        old: "no such line".to_string(),
        ..a_break()
    };
    let outcome = breaks.run(&refused).await.unwrap().outcome;
    assert!(matches!(outcome, Outcome::Unclear(Unclear::Refused(_))), "{outcome:?}");
    assert_eq!(breaks.run(&a_break()).await.unwrap().outcome, Outcome::Weak);
    let outcome = breaks.run(&a_break()).await.unwrap().outcome;
    assert_eq!(outcome, Outcome::Unclear(Unclear::TooMany));
    assert_eq!(green.runs.load(Ordering::SeqCst), 1);
}

#[test]
fn a_limit_is_not_about_the_break() {
    for (why, about) in [
        (Unclear::Refused("x".to_string()), true),
        (Unclear::NotNamed, true),
        (Unclear::OutOfTime, false),
        (Unclear::TooMany, false),
    ] {
        assert_eq!(why.is_about_the_break(), about, "{why}");
    }
}

#[tokio::test]
async fn every_file_has_its_old_bytes_and_mode_after_every_outcome() {
    let repo = Repo::new();
    let path = repo.path().join("src/walk.rs");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    for answer in [check(101, RED), check(0, GREEN), check(101, NO_BUILD), no_verdict()] {
        let during = Mutex::new(String::new());
        let seen = runner(|checkout| {
            *during.lock().unwrap() = std::fs::read_to_string(checkout.join("src/walk.rs")).unwrap();
            vec![answer.clone()]
        });
        repo.run(&seen, &a_break()).await.unwrap();
        assert_eq!(*during.lock().unwrap(), broken_walk());
        assert_eq!(repo.walk(), WALK, "{answer:?}");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(!store(repo.path()).await.unwrap().exists());
    }
}

/// The first check puts the source back, and the second runs the tests on it.
#[tokio::test]
async fn a_run_whose_edit_was_undone_by_a_check_is_never_weak() {
    let mut repo = Repo::new();
    let router = Arc::new(tools::LaneRouter::new(tools::SandboxMode::Off).unwrap());
    let real = ProductionCheckRunner::new(router, None);
    repo.commands = vec!["git checkout -q -- src/walk.rs".to_string(), "true".to_string()];
    let trial = repo.run(&real, &a_break()).await.unwrap();
    let Outcome::Unclear(why) = trial.outcome else {
        panic!("{trial:?}")
    };
    assert!(why.is_about_the_break());
    assert!(why.to_string().contains("`src/walk.rs`"), "{why}");
}

/// A formatter among the checks, or a test that cleans up.
#[tokio::test]
async fn the_old_bytes_come_back_when_a_check_rewrote_or_deleted_the_file() {
    let repo = Repo::new();
    let rewrites = runner(|checkout| {
        std::fs::write(checkout.join("src/walk.rs"), "formatted").unwrap();
        vec![check(0, GREEN)]
    });
    let trial = repo.run(&rewrites, &a_break()).await.unwrap();
    assert!(
        matches!(trial.outcome, Outcome::Unclear(Unclear::Undone { .. })),
        "{trial:?}"
    );
    assert_eq!(repo.walk(), WALK);
    let deletes = runner(|checkout| {
        std::fs::remove_file(checkout.join("src/walk.rs")).unwrap();
        vec![check(0, GREEN)]
    });
    repo.run(&deletes, &a_break()).await.unwrap();
    assert_eq!(repo.walk(), WALK);
}

#[tokio::test]
async fn a_folder_swapped_for_a_symlink_is_not_written_through() {
    let repo = Repo::new();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("walk.rs"), "mine").unwrap();
    let swaps = runner(|checkout| {
        std::fs::remove_dir_all(checkout.join("src")).unwrap();
        symlink(outside.path(), checkout.join("src")).unwrap();
        vec![check(0, GREEN)]
    });
    let error = repo.run(&swaps, &a_break()).await.unwrap_err();
    assert!(matches!(error, BreaksError::NotRestored { .. }), "{error}");
    assert_eq!(std::fs::read_to_string(outside.path().join("walk.rs")).unwrap(), "mine");
}

/// Otherwise cargo and Python reuse the build of the other version.
#[tokio::test]
async fn the_time_stamp_moves_by_a_second_each_way() {
    let repo = Repo::new();
    let path = repo.path().join("src/walk.rs");
    let time = || std::fs::metadata(&path).unwrap().modified().unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    // A clock that lags behind the file must not matter either.
    let before = SystemTime::now() + Duration::from_secs(5);
    file.set_modified(before).unwrap();
    let during = Mutex::new(before);
    let green = runner(|_| {
        *during.lock().unwrap() = time();
        vec![check(0, GREEN)]
    });
    repo.run(&green, &a_break()).await.unwrap();
    let during = *during.lock().unwrap();
    let second = Duration::from_secs(1);
    assert!(during.duration_since(before).unwrap() >= second);
    assert!(time().duration_since(during).unwrap() >= second);
}

#[tokio::test]
async fn a_check_sees_one_changed_file_and_nothing_else() {
    let repo = Repo::new();
    let status = Mutex::new(String::new());
    let green = runner(|checkout| {
        *status.lock().unwrap() = git_in(checkout, &["status", "--porcelain", "--ignored"]);
        vec![check(0, GREEN)]
    });
    repo.run(&green, &a_break()).await.unwrap();
    assert_eq!(*status.lock().unwrap(), " M src/walk.rs");
    assert_eq!(repo.git(&["status", "--porcelain", "--ignored"]), "");
}

/// A daemon that shuts down drops the task. The run has to be gone before the
/// file is put back, or it could still write to it.
#[tokio::test]
async fn a_dropped_task_leaves_the_old_bytes() {
    let repo = Repo::new();
    let hanging = Hanging::default();
    let mut breaks = repo.begin(&hanging, LIMITS).await.unwrap();
    let brk = a_break();
    tokio::select! {
        trial = breaks.run(&brk) => panic!("{trial:?}"),
        () = hanging.began.notified() => {}
        () = tokio::time::sleep(Duration::from_secs(20)) => panic!("the run never began"),
    }
    assert_eq!(hanging.at_drop.lock().unwrap().as_deref(), Some(broken_walk().as_str()));
    assert_eq!(repo.walk(), WALK);
    assert!(!store(repo.path()).await.unwrap().exists());
}

#[tokio::test]
async fn the_leftover_of_a_killed_run_is_restored() {
    let repo = Repo::new();
    let path = repo.path().join("src/walk.rs");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(restore_leftover(repo.path()).await.unwrap(), None);

    repo.killed_with(&a_break()).await;
    assert_eq!(repo.walk(), broken_walk());
    // As if it was killed while it wrote the file.
    let stored = std::fs::read(store(repo.path()).await.unwrap()).unwrap();
    let stored: serde_json::Value = serde_json::from_slice(&stored).unwrap();
    repo.write(&format!("src/{}", stored["temporary"].as_str().unwrap()), "half");
    let broken_at = std::fs::metadata(&path).unwrap().modified().unwrap();

    let green = runner(|_| vec![check(0, GREEN)]);
    let error = repo.begin(&green, LIMITS).await.err().unwrap();
    assert!(matches!(error, BreaksError::Leftover(_)), "{error}");

    let restored = restore_leftover(repo.path()).await.unwrap();
    assert_eq!(restored.as_deref(), Some("src/walk.rs"));
    assert_eq!(repo.walk(), WALK);
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o755);
    assert!(meta.modified().unwrap().duration_since(broken_at).unwrap() >= Duration::from_secs(1));
    assert_eq!(
        repo.git(&["status", "--porcelain", "--ignored"]),
        " M src/walk.rs",
        "only its mode"
    );
    assert_eq!(restore_leftover(repo.path()).await.unwrap(), None);
    assert!(repo.begin(&green, LIMITS).await.is_ok());
}

/// A file of the author that has the name which loopr would take first.
#[tokio::test]
async fn a_file_that_was_there_before_is_neither_overwritten_nor_removed() {
    let mine = "src/.walk.rs.loopr-break";
    let repo = Repo::new();
    repo.write(mine, "mine");
    let read = || std::fs::read_to_string(repo.path().join(mine)).ok();
    repo.run(&runner(|_| vec![check(0, GREEN)]), &a_break()).await.unwrap();
    assert_eq!(read().as_deref(), Some("mine"), "after a run");
    repo.killed_with(&a_break()).await;
    restore_leftover(repo.path()).await.unwrap();
    assert_eq!(read().as_deref(), Some("mine"), "after a kill");
}

/// A check can reach the git directory, where the original bytes wait.
#[tokio::test]
async fn a_leftover_that_names_no_tracked_file_of_the_repo_is_refused() {
    let mut repo = Repo::new();
    let outside = TempDir::new().unwrap();
    let outside = outside.path().canonicalize().unwrap().join("mine.rs");
    symlink("walk.rs", repo.path().join("src/link.rs")).unwrap();
    repo.commit();
    repo.write("src/untracked.rs", "mine");
    let store = store(repo.path()).await.unwrap();
    let files = [
        outside.to_str().unwrap(),
        "../mine.rs",
        "src/untracked.rs",
        "src/link.rs",
        ".git/config",
    ];
    for file in files {
        let path = repo.path().join(file);
        std::fs::write(&outside, "mine").unwrap();
        repo.killed_with(&a_break()).await;
        let mut stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
        stored["file"] = file.into();
        std::fs::write(&store, stored.to_string()).unwrap();
        let before = std::fs::read(&path).ok();
        let restored = restore_leftover(repo.path()).await;
        assert_eq!(std::fs::read(&path).ok(), before, "{file} was written");
        let error = restored.expect_err(file).to_string();
        assert!(error.contains(file), "{error}");
        assert!(store.exists(), "the bytes of the real file are kept");
        std::fs::remove_file(&store).unwrap();
        repo.write("src/walk.rs", WALK);
    }
}

#[tokio::test]
async fn a_leftover_that_a_check_rewrote_is_restored() {
    let repo = Repo::new();
    repo.killed_with(&a_break()).await;
    repo.write("src/walk.rs", "formatted");
    assert!(restore_leftover(repo.path()).await.unwrap().is_some());
    assert_eq!(repo.walk(), WALK);
}

/// The checkout went on to another commit, which has its own bytes there.
#[tokio::test]
async fn a_leftover_of_another_commit_is_dropped() {
    let mut repo = Repo::new();
    repo.killed_with(&a_break()).await;
    repo.write("src/walk.rs", "pub fn walk() {}\n");
    repo.commit();
    assert_eq!(restore_leftover(repo.path()).await.unwrap(), None);
    assert_eq!(repo.walk(), "pub fn walk() {}\n");
    assert!(!store(repo.path()).await.unwrap().exists());
}

/// Two reviews can run in two worktrees of one repo.
#[tokio::test]
async fn each_worktree_has_its_own_leftover() {
    let repo = Repo::new();
    let other = TempDir::new().unwrap();
    let other = other.path().join("wk");
    repo.git(&["worktree", "add", "-q", "--detach", other.to_str().unwrap()]);
    repo.killed_with(&a_break()).await;
    assert_eq!(restore_leftover(&other).await.unwrap(), None);
    assert!(restore_leftover(repo.path()).await.unwrap().is_some());
}

#[tokio::test]
async fn a_checkout_at_another_commit_stops_the_step() {
    let mut repo = Repo::new();
    let earlier = repo.head.clone();
    repo.write("README.md", "changed\n");
    repo.commit();
    repo.head = earlier;
    let green = runner(|_| vec![check(0, GREEN)]);
    let error = repo.begin(&green, LIMITS).await.err().unwrap();
    assert!(matches!(error, BreaksError::WrongHead { .. }), "{error}");
}

#[tokio::test]
async fn a_head_that_moved_during_a_run_stops_the_step() {
    let repo = Repo::new();
    let commits = runner(|checkout| {
        git_in(checkout, &["commit", "-q", "--allow-empty", "-m", "moved"]);
        vec![check(0, GREEN)]
    });
    let error = repo.run(&commits, &a_break()).await.unwrap_err();
    assert!(matches!(error, BreaksError::WrongHead { .. }), "{error}");
    assert_eq!(repo.walk(), WALK);
}

#[tokio::test]
async fn a_changed_tracked_file_stops_the_step_and_is_named() {
    let repo = Repo::new();
    let writes = runner(|checkout| {
        std::fs::write(checkout.join("README.md"), "changed\n").unwrap();
        std::fs::write(checkout.join("report.txt"), "untracked\n").unwrap();
        vec![check(101, RED)]
    });
    let error = repo.run(&writes, &a_break()).await.unwrap_err();
    assert!(
        matches!(&error, BreaksError::FilesChanged(files) if files == &["README.md"]),
        "{error}"
    );
}

#[tokio::test]
async fn every_run_of_a_break_writes_one_break_line_and_no_check_line() {
    let mut repo = Repo::new();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("trace.jsonl");
    let context = CallContext {
        trace: Some(Arc::new(Trace::new(&path))),
        ..CallContext::default()
    };
    let router = Arc::new(tools::LaneRouter::new(tools::SandboxMode::Off).unwrap());
    let real = ProductionCheckRunner::new(router, None);
    let mut refused = a_break();
    refused.old = "nothing like it".to_string();
    CallContext::scope(context, async {
        repo.commands = vec!["true".to_string()];
        repo.run(&real, &a_break()).await.unwrap();
        repo.commands = vec!["false".to_string()];
        repo.run(&real, &a_break()).await.unwrap();
        repo.run(&real, &refused).await.unwrap();
    })
    .await;
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let kinds: Vec<&str> = lines.iter().map(|line| line["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["break", "break"], "a refused edit ran nothing");
    let data = &lines[0]["data"];
    assert_eq!(
        (
            &data["outcome"],
            &data["test"],
            &data["file"],
            &data["checks"][0]["exit_code"]
        ),
        (
            &"weak".into(),
            &"hidden_is_skipped".into(),
            &"src/walk.rs".into(),
            &0.into()
        )
    );
    assert_eq!(lines[1]["data"]["outcome"], "unclear");
    assert!(lines[1]["data"]["reason"].as_str().unwrap().contains("a check failed"));
    assert_eq!(lines[1]["data"]["checks"][0]["exit_code"], 1);
}
