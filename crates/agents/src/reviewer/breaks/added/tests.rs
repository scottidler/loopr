#![allow(clippy::unwrap_used)]

use super::super::tests::Repo;
use super::*;

/// The files of a base commit and of the commit on top of it. `None` deletes.
async fn compare(files: &[(&str, Option<&str>, Option<&str>)]) -> NewTests {
    let mut repo = Repo::new();
    for (path, old, _) in files {
        if let Some(old) = old {
            repo.write(path, old);
        }
    }
    repo.commit();
    let base = repo.head.clone();
    for (path, _, new) in files {
        match new {
            Some(new) => repo.write(path, new),
            None => std::fs::remove_file(repo.path().join(path)).unwrap(),
        }
    }
    repo.commit();
    new_tests(repo.path(), &base, &repo.head).await.unwrap()
}

/// `(file, name)` of each test that the change of `path` adds.
async fn added(path: &str, old: &str, new: &str) -> Vec<String> {
    let found = compare(&[(path, Some(old), Some(new))]).await;
    assert!(found.unlisted.is_empty());
    found.tests.iter().map(NewTest::label).collect()
}

const RUST: &str = "fn walk() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn old() { walk(); }\n}\n";

#[tokio::test]
async fn a_new_rust_test_is_found() {
    let new = RUST.replace("    #[test]\n", "    #[test]\n    fn new() { walk(); }\n    #[test]\n");
    assert_eq!(added("src/walk.rs", RUST, &new).await, ["src/walk.rs: tests::new"]);
}

#[tokio::test]
async fn a_moved_rust_test_is_not_new() {
    let new = "#[cfg(test)]\nmod checks {\n    #[test]\n    fn old() { walk(); }\n}\nfn walk() {}\n";
    assert!(added("src/walk.rs", RUST, new).await.is_empty());
}

const PYTHON: &str = "def walk(): pass\n\ndef test_old(): walk()\n";

#[tokio::test]
async fn a_new_python_test_is_found() {
    let new = format!("{PYTHON}\nclass TestWalk:\n    def test_new(self): walk()\n");
    assert_eq!(
        added("tests/test_walk.py", PYTHON, &new).await,
        ["tests/test_walk.py: TestWalk::test_new"]
    );
}

#[tokio::test]
async fn a_moved_python_test_is_not_new() {
    let new = "class TestWalk:\n    def test_old(self): walk()\n\ndef walk(): pass\n";
    assert!(added("tests/test_walk.py", PYTHON, new).await.is_empty());
}

const GO: &str = "package walk\n\nfunc helper() {}\n\nfunc TestOld(t *testing.T) { helper() }\n";

#[tokio::test]
async fn a_new_go_test_is_found() {
    let new = format!("{GO}\nfunc TestNew(t *testing.T) {{ helper() }}\n");
    assert_eq!(added("walk_test.go", GO, &new).await, ["walk_test.go: TestNew"]);
}

#[tokio::test]
async fn a_moved_go_test_is_not_new() {
    let new = "package walk\n\nfunc TestOld(t *testing.T) { helper() }\n\nfunc helper() {}\n";
    assert!(added("walk_test.go", GO, new).await.is_empty());
}

const JAVASCRIPT: &str = "const n = 1\nit('is old', () => { walk(n) })\n";

#[tokio::test]
async fn a_new_javascript_test_is_found() {
    let new = format!("{JAVASCRIPT}describe('walk', () => {{\n  it('is new', () => {{}})\n}})\n");
    assert_eq!(
        added("web/walk.test.ts", JAVASCRIPT, &new).await,
        ["web/walk.test.ts: walk > is new"]
    );
}

#[tokio::test]
async fn a_moved_javascript_test_is_not_new() {
    let new = "describe('walk', () => {\n  it('is old', () => { walk(n) })\n})\nconst n = 1\n";
    assert!(added("web/walk.test.ts", JAVASCRIPT, new).await.is_empty());
}

#[tokio::test]
async fn a_test_that_moved_to_another_file_is_not_new() {
    let found = compare(&[
        ("src/walk.rs", Some(RUST), Some("fn walk() {}\n")),
        (
            "src/walk/tests.rs",
            None,
            Some("#[test]\nfn old() {}\n#[test]\nfn new() {}\n"),
        ),
        ("tests/gone.rs", Some("#[test]\nfn renamed_file() {}\n"), None),
        ("tests/here.rs", None, Some("#[test]\nfn renamed_file() {}\n")),
        // One of the two is new.
        ("tests/one.rs", Some("#[test]\nfn twin() {}\n"), None),
        ("tests/two.rs", None, Some("#[test]\nfn twin() {}\n")),
        ("tests/three.rs", None, Some("#[test]\nfn twin() {}\n")),
    ])
    .await;
    let labels: Vec<_> = found.tests.iter().map(NewTest::label).collect();
    assert_eq!(labels, ["src/walk/tests.rs: new", "tests/two.rs: twin"]);
}

#[tokio::test]
async fn a_test_file_that_cannot_be_listed_is_named() {
    let found = compare(&[
        ("tests/walk.sh", None, Some("test_walk() { :; }\n")),
        ("tests/gone.sh", Some("true\n"), None),
        ("tests/data.json", None, Some("{}\n")),
        ("src/walk.sh", None, Some("true\n")),
        ("web/a.test.ts", None, Some("it(name, () => {})\n")),
        (
            "web/b.test.ts",
            Some("it(name, () => {})\n"),
            Some("// moved\nit(name, () => {})\n"),
        ),
    ])
    .await;
    assert!(found.tests.is_empty());
    assert_eq!(found.unlisted, ["tests/walk.sh", "web/a.test.ts"]);
    assert!(!found.is_empty());
    let note = found.note().unwrap();
    assert!(note.contains("tests/walk.sh, web/a.test.ts"), "{note}");
}

#[tokio::test]
async fn a_change_without_tests_has_nothing_to_ask() {
    let found = compare(&[("src/walk.rs", Some(RUST), Some("fn walk() { }\n"))]).await;
    assert!(found.is_empty());
    assert_eq!(found.note(), None);
}
