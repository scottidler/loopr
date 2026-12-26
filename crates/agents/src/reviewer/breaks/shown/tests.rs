#![allow(clippy::unwrap_used)]

use domain::PlanId;

use super::super::tests::Repo;
use super::*;

const LIB: &str = "pub fn lib() {}\n";
const CAP: usize = 10_000;

/// Commits one file per finished Work, then `change` on top.
async fn shown(change: &[(&str, &str)], works: &[Work], cap: usize) -> Sources {
    let mut repo = Repo::new();
    repo.write("src/lib.rs", LIB);
    repo.write("src/other.rs", LIB);
    repo.write("src/nested/deep.rs", LIB);
    repo.write("src/tests.rs", LIB);
    repo.write("src/logo.rs", [0xff, 0xfe]);
    repo.write("Cargo.toml", "[package]\n");
    repo.commit();
    let base = repo.head.clone();
    for (path, content) in change {
        repo.write(path, content);
    }
    repo.commit();
    sources(repo.path(), &base, &repo.head, works, cap).await.unwrap()
}

fn work(status: WorkStatus, files: &[&str]) -> Work {
    let mut work = Work::new(PlanId::new(), "a work".to_string());
    work.status = status;
    work.files = files.iter().map(|f| f.to_string()).collect();
    work
}

fn paths(files: &[(String, String)]) -> Vec<&str> {
    files.iter().map(|(path, _)| path.as_str()).collect()
}

const ONLY_TESTS: &[(&str, &str)] = &[
    ("tests/walk.rs", "#[test]\nfn new() {}\n"),
    (".github/ci.yml", "on: push\n"),
    ("docs/walk.md", "walk\n"),
    ("Cargo.toml", "[package]\nname = \"x\"\n"),
];

#[tokio::test]
async fn a_bundle_with_only_tests_gets_the_source_of_the_done_works() {
    let works = [
        work(WorkStatus::Done, &["src/lib.rs", "src/missing.rs", "Cargo.toml"]),
        work(
            WorkStatus::Done,
            &["src/lib.rs", "src/nested/", "src/tests.rs", "src/logo.rs"],
        ),
        work(WorkStatus::InReview, &["src/other.rs"]),
        work(WorkStatus::Done, &[]),
    ];
    let shown = shown(ONLY_TESTS, &works, CAP).await;
    assert_eq!(
        shown.others,
        [
            ("src/lib.rs".to_string(), LIB.to_string()),
            ("src/nested/deep.rs".to_string(), LIB.to_string()),
        ]
    );
    assert!(shown.own.is_empty() && shown.left_out.is_empty(), "{shown:?}");
}

#[tokio::test]
async fn the_source_is_that_of_the_commit_of_the_bundle() {
    let mut change = ONLY_TESTS.to_vec();
    let documented = "/// The lib.\npub fn lib() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn new() {}\n}\n";
    change.push(("src/lib.rs", documented));
    let works = [work(WorkStatus::Done, &["src/"])];
    let shown = shown(&change, &works, CAP).await;
    assert_eq!(shown.own, [("src/lib.rs".to_string(), documented.to_string())]);
    assert_eq!(
        paths(&shown.others),
        [
            "src/nested/deep.rs",
            "src/other.rs",
            // From `Repo::new`.
            "src/walk.rs"
        ]
    );
}

#[tokio::test]
async fn a_bundle_that_changes_code_gets_no_source() {
    let works = [work(WorkStatus::Done, &["src/"])];
    for (path, content) in [
        ("src/other.rs", "pub fn other() {}\n"),
        ("src/new.rs", "pub fn new() {}\n"),
    ] {
        let mut change = ONLY_TESTS.to_vec();
        change.push((path, content));
        assert_eq!(shown(&change, &works, CAP).await, Sources::default(), "{path}");
    }
}

#[tokio::test]
async fn a_file_that_does_not_fit_is_named() {
    let big = format!("{LIB}#[test]\nfn new() {{ {} }}\n", "x();".repeat(100));
    let mut change = ONLY_TESTS.to_vec();
    change.push(("src/lib.rs", &big));
    let works = [work(WorkStatus::Done, &["src/nested/", "src/other.rs"])];
    // Exactly one of the small files fits.
    let shown = shown(&change, &works, LIB.len()).await;
    assert_eq!(paths(&shown.others), ["src/nested/deep.rs"]);
    assert!(shown.own.is_empty());
    assert_eq!(
        shown.left_out,
        [
            format!("src/lib.rs ({} bytes)", big.len()),
            format!("src/other.rs ({} bytes)", LIB.len()),
        ]
    );
}
