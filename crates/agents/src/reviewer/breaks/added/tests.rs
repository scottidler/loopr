#![allow(clippy::unwrap_used)]

use super::super::tests::Repo;
use super::*;

/// The files of a base commit and of the commit on top of it. `None` deletes.
async fn compare(files: &[(&str, Option<&str>, Option<&str>)]) -> NewTests {
    let (repo, base) = changed_repo(files);
    new_tests(repo.path(), &base, &repo.head).await.unwrap()
}

/// The repo, and its base commit.
fn changed_repo(files: &[(&str, Option<&str>, Option<&str>)]) -> (Repo, String) {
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
    (repo, base)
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

// ---------- The tests that are gone ----------

/// The labels of the tests that a change of these files removes.
async fn gone(files: &[(&str, Option<&str>, Option<&str>)]) -> Vec<String> {
    let (repo, base) = changed_repo(files);
    gone_tests(repo.path(), &base, &repo.head).await.unwrap()
}

#[tokio::test]
async fn a_test_that_is_deleted_or_renamed_is_gone() {
    let without = RUST.replace("    #[test]\n    fn old() { walk(); }\n", "");
    assert_eq!(
        gone(&[("src/walk.rs", Some(RUST), Some(&without))]).await,
        ["src/walk.rs: tests::old"]
    );
    let renamed = RUST.replace("fn old()", "fn other()");
    assert_eq!(
        gone(&[("src/walk.rs", Some(RUST), Some(&renamed))]).await,
        ["src/walk.rs: tests::old"]
    );
    let file = [("tests/test_walk.py", Some(PYTHON), None)];
    assert_eq!(gone(&file).await, ["tests/test_walk.py: test_old"]);
}

#[tokio::test]
async fn a_test_that_is_changed_or_has_moved_is_not_gone() {
    let changed = RUST.replace("{ walk(); }", "{ walk(); walk(); }");
    assert!(gone(&[("src/walk.rs", Some(RUST), Some(&changed))]).await.is_empty());
    let moved = [
        ("src/walk.rs", Some(RUST), None),
        ("src/walk/tests.rs", None, Some(RUST)),
    ];
    assert!(gone(&moved).await.is_empty());
}

/// One copy is the new place of one test, and the other one is lost.
#[tokio::test]
async fn two_deleted_tests_with_one_new_copy_are_one_lost_test() {
    let twin = "#[test]\nfn twin() {}\n";
    let (one, two) = (("tests/one.rs", Some(twin), None), ("tests/two.rs", Some(twin), None));
    let (three, four) = (
        ("tests/three.rs", None, Some(twin)),
        ("tests/four.rs", None, Some(twin)),
    );
    assert_eq!(gone(&[one, two, three]).await.len(), 1);
    assert!(gone(&[one, two, three, four]).await.is_empty());
    assert!(gone(&[one, three, four]).await.is_empty());
    // The same name twice in one file is one test to the runner, and one in the new place.
    let twice = "def test_old(): walk()\ndef test_old(): walk()\n";
    let moved = [
        ("tests/test_a.py", Some(twice), None),
        ("tests/test_b.py", None, Some(twice)),
    ];
    assert!(gone(&moved).await.is_empty());
}

/// Another test with the same short name does not stand in for it.
#[tokio::test]
async fn a_deleted_test_is_gone_also_when_an_unrelated_one_has_its_name() {
    let other = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn old() { run(); }\n}\n";
    let files = [("src/walk.rs", Some(RUST), None), ("src/run.rs", None, Some(other))];
    assert_eq!(gone(&files).await, ["src/walk.rs: tests::old"]);
    // It is no new test for the breaks all the same: a test that moved can have changed.
    assert!(compare(&files).await.is_empty());

    let in_class = "class TestRun:\n    def test_old(self): run()\n";
    let files = [
        ("tests/test_walk.py", Some(PYTHON), None),
        ("tests/test_run.py", None, Some(in_class)),
    ];
    assert_eq!(gone(&files).await, ["tests/test_walk.py: test_old"]);
    for (path, before, after) in [
        ("walk_test.go", GO, GO.replace("helper() }", "t.Skip() }")),
        ("web/walk.test.ts", JAVASCRIPT, JAVASCRIPT.replace("walk(n)", "run(n)")),
    ] {
        let elsewhere = format!("other/{path}");
        let files = [
            (path, Some(before), None),
            (elsewhere.as_str(), None, Some(after.as_str())),
        ];
        assert_eq!(gone(&files).await.len(), 1, "{path}");
        let files = [(path, Some(before), None), (elsewhere.as_str(), None, Some(before))];
        assert!(gone(&files).await.is_empty(), "{path}");
    }
}

#[tokio::test]
async fn a_test_that_moved_with_another_indentation_is_not_gone() {
    let deep = "def test_old():\n    if walk():\n        run()\n";
    let deeper = "if True:\n    def test_old():\n        if walk():\n            run()  # now\n\nx = 1\n";
    let files = [
        ("tests/test_walk.py", Some(deep), None),
        ("tests/test_all.py", None, Some(deeper)),
    ];
    assert!(gone(&files).await.is_empty());
}

/// Of a language that is not read, only the file is known.
#[tokio::test]
async fn a_test_file_that_cannot_be_read_counts_as_one() {
    let shell = "assert walk\n";
    assert_eq!(
        gone(&[("tests/walk.sh", Some(shell), None)]).await,
        ["the file tests/walk.sh"]
    );
    let moved = [
        ("tests/walk.sh", Some(shell), None),
        ("tests/all/walk.sh", None, Some(shell)),
    ];
    assert!(gone(&moved).await.is_empty());
    let (two, one) = ("test(name(1), f);\ntest(name(2), f);\n", "test(name(1), f);\n");
    assert_eq!(
        gone(&[("tests/walk.test.js", Some(two), Some(one))]).await,
        ["1 with a computed title in tests/walk.test.js"]
    );
}
