//! A Bundle without a change: the reviewer reads the files at the commit that its Work
//! started from, which is where the branch of the attempt still is.

use std::os::unix::fs::symlink;

use super::*;
use crate::reviewer::read_file_contents;

/// `prepare` makes the commit that the Work starts from. After it, the target has another
/// commit checked out, with an edit that nobody has committed.
fn target(prepare: impl FnOnce(&Path)) -> (TempDir, PathBuf) {
    let (dir, repo, _) = init_repo_with_commit();
    std::fs::write(repo.join("README.md"), "of the plan\n").unwrap();
    prepare(&repo);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "a phase", "--no-gpg-sign"]);
    git(&repo, &["branch", "-f", BRANCH]);
    std::fs::write(repo.join("README.md"), "of another branch\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "somebody else", "--no-gpg-sign"]);
    std::fs::write(repo.join("README.md"), "of nobody\n").unwrap();
    (dir, repo)
}

async fn prompt(repo: &Path, paths: &[&str], check_commands: &[&str]) -> String {
    let work = sample_work();
    let paths = paths.iter().map(ToString::to_string).collect();
    let bundle = triaged_bundle(work.id.clone(), None, paths);
    let llm = CapturingLlm {
        captured: Mutex::new(String::new()),
        response: accept("nothing to do"),
    };
    let config = ReviewerConfig {
        check_commands: check_commands.iter().map(ToString::to_string).collect(),
        ..ReviewerConfig::default()
    };
    let sink = CollectingSink::default();
    let checkout = repo.to_path_buf();
    let deps = make_checked_deps(llm, sink, repo.to_path_buf(), checkout, config, real_check_runner());
    let verdict = run_reviewer(&bundle, &work, &deps).await.unwrap();
    assert!(matches!(verdict, Verdict::Accept { .. }), "{verdict:?}");
    let sent = deps.llm.captured.lock().unwrap().clone();
    sent.split_once("### File Contents").expect("the files").1.to_string()
}

#[tokio::test]
async fn the_files_are_those_of_the_commit_that_the_work_started_from() {
    let (_dir, repo) = target(|_| {});
    for checks in [&[][..], &["true"]] {
        let shown = prompt(&repo, &["README.md", "src.rs", "gone.txt"], checks).await;
        assert!(shown.contains("of the plan") && shown.contains("fn a() {}"), "{shown}");
        assert!(
            !shown.contains("another branch") && !shown.contains("nobody"),
            "{shown}"
        );
        assert!(shown.contains("(file not found)"), "{shown}");
    }
}

#[tokio::test]
async fn no_link_is_followed_out_of_the_commit() {
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("notes.txt"), "PRIVATE\n").unwrap();
    let (_dir, repo) = target(|repo| {
        symlink(outside.path().join("notes.txt"), repo.join("file.txt")).unwrap();
        symlink(outside.path(), repo.join("folder")).unwrap();
        std::fs::create_dir(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "fn b() {}\n").unwrap();
    });
    let shown = prompt(&repo, &["file.txt", "folder/notes.txt", "folder", "src/", "src"], &[]).await;
    assert!(!shown.contains("PRIVATE"), "{shown}");
    assert_eq!(shown.matches("(a symbolic link to ").count(), 2, "{shown}");
    assert_eq!(shown.matches("(a folder)").count(), 2, "{shown}");
    assert_eq!(shown.matches("(file not found)").count(), 1, "{shown}");
}

#[tokio::test]
async fn many_files_share_one_limit() {
    let names: Vec<String> = (0..20).map(|number| format!("f{number}.txt")).collect();
    let (_dir, repo) = target(|repo| {
        for name in &names {
            std::fs::write(repo.join(name), "b".repeat(10_000)).unwrap();
        }
    });
    let cap = 16 * 1024;
    let files = read_file_contents(&repo, BRANCH, &names, cap).await.unwrap();
    let total: usize = files.iter().map(|(_, text)| text.len()).sum();
    // A mark of its own behind each file that was cut.
    assert!((cap..=cap + names.len() * 128).contains(&total), "{total}");
    assert!(files[0].1.starts_with("bbb"));
    assert!(files[19].1.contains("cap exhausted"), "{}", files[19].1);
}

/// What the Work started from is not known then, so nothing else may take its place.
#[tokio::test]
async fn without_the_branch_of_the_attempt_nothing_is_judged() {
    let (_dir, repo) = target(|_| {});
    git(&repo, &["branch", "-D", BRANCH]);
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), None, vec!["README.md".to_string()]);
    let sink = CollectingSink::default();
    let deps = make_deps(PanicLlm, sink, repo, ReviewerConfig::default());
    let error = run_reviewer(&bundle, &work, &deps).await.unwrap_err();
    let ReviewerError::Git(why) = &error else {
        panic!("{error:?}")
    };
    assert!(why.contains("the commit that the Work started from"), "{why}");
}

#[tokio::test]
async fn an_unmet_criterion_requests_changes() {
    let (_dir, repo) = target(|_| {});
    let work = sample_work();
    let bundle = triaged_bundle(work.id.clone(), None, vec!["README.md".to_string()]);
    let reply = r#"{"kind":"change_requested","summary":"AC unmet","reasons":[{"severity":"error","file":"README.md","message":"module missing"}]}"#;
    let llm = FakeLlm::new(vec![reply.to_string()]);
    let deps = make_deps(llm, CollectingSink::default(), repo, ReviewerConfig::default());
    let verdict = run_reviewer(&bundle, &work, &deps).await.unwrap();
    assert!(matches!(verdict, Verdict::ChangeRequested { .. }));
}
