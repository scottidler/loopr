use domain::{PathUse, SortedPath};

use std::path::Path;

use super::{Tree, abbreviated, conflicts, invalid_change, is_among, named_paths, paths_to_change, sort_paths};

fn tree(files: &[&str]) -> Tree {
    let files: Vec<String> = files.iter().map(ToString::to_string).collect();
    Tree::new(&files)
}

fn named(text: &str) -> Vec<String> {
    named_paths([text].into_iter(), &tree(&["core/src/page.rs", "Makefile", "bin/run"]))
}

fn invalid(path: &str) -> Option<&'static str> {
    invalid_change(path, &tree(&["src/a.rs"]), Path::new("/no/such/target"))
}

fn path(path: &str, purpose: PathUse) -> SortedPath {
    SortedPath {
        path: path.to_string(),
        purpose,
    }
}

#[test]
fn a_named_path_is_a_file_or_a_folder_in_backticks() {
    for (text, expected) in [
        ("change `src/doc.rs` and `src/doc/`", vec!["src/doc.rs", "src/doc/"]),
        (
            "see `src/doc.rs:12`, `./src/a.rs:read(x)`",
            vec!["src/doc.rs", "src/a.rs"],
        ),
        ("run `cargo test -p x --config a/b.toml`", vec!["a/b.toml"]),
        ("`src/a.rs` twice: `src/a.rs`", vec!["src/a.rs"]),
        // Without a folder, only the name of a file that the target has.
        (
            "`page.rs`, `Makefile`, `ctx.update`, `0.4`",
            vec!["core/src/page.rs", "Makefile"],
        ),
        ("src/no-backticks.rs", vec![]),
        ("`and/or`, `origin/main`, `application/json`", vec![]),
        (
            "`https://a.b/c.html`, `~/.config/x.yml`, `/etc/x.conf`, `../a.rs`",
            vec![],
        ),
        ("`tests/*.rs`, `{a,b}/c.rs`", vec![]),
        // Without an ending, it is there or it is new in a folder that is there.
        (
            "`bin/run`, `bin/lint`, `core/src`, `src/pages`",
            vec!["bin/run", "bin/lint", "core/src/"],
        ),
        ("`src/`, `src/page.rs`", vec!["core/src/", "core/src/page.rs"]),
    ] {
        assert_eq!(named(text), expected, "{text}");
    }
}

#[test]
fn a_path_is_sorted_only_by_what_allows_it() {
    let tree = tree(&[
        "core/src/page.rs",
        "server/src/page.rs",
        "core/src/page/tests.rs",
        "docs/a.md",
    ]);
    let is_sorted = |named: &str, reply: &str, purpose: PathUse| is_among(named, &tree, [path(reply, purpose)].iter());
    for (named, reply) in [
        ("core/src/page.rs", "core/src/page.rs"),
        ("core/src/page.rs", "core/src/"),
        ("page.rs", "server/src/page.rs"),
        ("page.rs", "web/src/page.rs"),
        ("src/page/tests.rs", "core/src/page/tests.rs"),
        ("core/src/", "core/"),
        ("src/page/", "core/src/page/tests.rs"),
        // New files, with the folders that the doc leaves out.
        ("core/src/new.rs", "core/src/new.rs"),
        ("page/new.rs", "core/src/page/new.rs"),
        ("page/new.rs", "core/src/page/"),
        ("fresh/", "core/src/fresh/a.rs"),
    ] {
        assert!(is_sorted(named, reply, PathUse::Change), "{named} by {reply}");
    }
    for (named, reply) in [
        ("core/src/page.rs", "core"),
        ("core/src/page.rs", "core/src"),
        ("core/src/page.rs", "page.rs"),
        ("core/src/page.rs", "server/src/page.rs"),
        ("core/src/new.rs", "new.rs"),
        ("core/src/new.rs", "src"),
        ("page/new.rs", "core/src/new.rs"),
        ("docs/a.md", "docs2/"),
    ] {
        assert!(!is_sorted(named, reply, PathUse::Change), "{named} by {reply}");
    }
    assert!(
        is_sorted("docs/a.md", "docs", PathUse::Read),
        "reading needs no permission"
    );
    // Each of them can be two files, and an example is written as the doc has it.
    for named in ["page.rs", "src/page.rs"] {
        assert!(is_sorted(named, named, PathUse::Example), "{named}");
    }
}

/// `src/page.rs` is a file here. The other one only has the same ending.
#[test]
fn a_path_in_full_is_not_sorted_by_another_file_with_the_same_ending() {
    let tree = tree(&["src/page.rs", "demo/src/page.rs", "docs/a.md", "demo/docs/a.md"]);
    let is_sorted = |named: &str, reply: &str| is_among(named, &tree, [path(reply, PathUse::Change)].iter());
    for (named, reply) in [
        ("src/page.rs", "demo/src/page.rs"),
        ("src/page.rs", "demo/src/"),
        ("src/page.rs", "web/src/page.rs"),
        ("docs/", "demo/docs/"),
        ("docs/", "demo/docs/a.md"),
    ] {
        assert!(!is_sorted(named, reply), "{named} by {reply}");
    }
    for (named, reply) in [
        ("src/page.rs", "src/page.rs"),
        ("src/page.rs", "src/"),
        ("page.rs", "demo/src/page.rs"),
        ("docs/", "docs/a.md"),
    ] {
        assert!(is_sorted(named, reply), "{named} by {reply}");
    }
}

#[test]
fn an_abbreviated_path_says_which_ones_it_can_be() {
    let tree = tree(&["core/src/page.rs", "server/src/page.rs", "docs/README.md"]);
    let why = abbreviated("page.rs", &tree).expect("two files");
    assert!(why.contains("`core/src/page.rs` or `server/src/page.rs`"), "{why}");
    assert!(abbreviated("src/page.rs", &tree).is_some());
    for whole in [
        "core/src/page.rs",
        "core/src/new.rs",
        "fresh/a.rs",
        "./README.md",
        "core/",
    ] {
        assert_eq!(abbreviated(whole, &tree), None, "{whole}");
    }
}

#[test]
fn a_file_that_stays_is_in_no_folder_that_may_change() {
    let sorted = [
        path("src/", PathUse::Change),
        path("src/a.rs", PathUse::Read),
        path("src/b.rs", PathUse::Example),
        path("docs/", PathUse::Read),
        path("docs/a.md", PathUse::Change),
    ];
    assert_eq!(conflicts(&sorted), [("src/a.rs", "src/")]);
}

#[test]
fn a_task_says_what_to_change_only_in_clear_words() {
    let tree = tree(&["src/a.rs", "bin/run"]);
    for (task, expected) in [
        ("Edit `src/a.rs`: add the flag", vec!["src/a.rs"]),
        (
            "1. Create `src/b.rs`, `src/c.rs` and `bin/lint`, see `src/a.rs`",
            vec!["src/b.rs", "src/c.rs", "bin/lint"],
        ),
        ("**Delete** `bin/run`", vec![]),
        ("Rewrite `src/a.rs:3-9`", vec!["src/a.rs"]),
        ("Do not edit `src/a.rs`", vec![]),
        ("Add `src/a.rs` to the list", vec![]),
        ("Change what `src/a.rs` does", vec![]),
        ("Edit `the words`", vec![]),
        ("Edit `a.rs`", vec![]),
    ] {
        assert_eq!(paths_to_change(task, &tree), expected, "{task}");
    }
}

#[test]
fn a_path_with_two_uses_is_unclear_and_one_named_twice_is_not() {
    let (sorted, unclear) = sort_paths(vec![
        path(" ./a.rs ", PathUse::Change),
        path("a.rs", PathUse::Change),
        path("b.rs", PathUse::Read),
        path("b.rs", PathUse::Change),
    ]);
    assert_eq!(sorted, [path("a.rs", PathUse::Change), path("b.rs", PathUse::Read)]);
    assert_eq!(unclear.into_iter().collect::<Vec<_>>(), ["b.rs"]);
}

#[test]
fn a_change_outside_the_repo_or_without_a_file_is_refused() {
    for path in [
        "/etc/passwd",
        "../other/a.rs",
        "src/../../a.rs",
        "~/.bashrc",
        "a\\b.rs",
        "src/*.rs",
        "",
        ".",
        "./",
        "/",
        ".git/config",
        ".git",
        ".loopr/config.yml",
    ] {
        assert!(invalid(path).is_some(), "{path}");
    }
    for path in ["src/a.rs", "src/", ".gitignore", ".github/ci.yml", "a file.md"] {
        assert_eq!(invalid(path), None, "{path}");
    }
}

#[test]
fn a_folder_without_its_slash_allows_nothing_and_is_refused() {
    assert!(invalid("src").is_some_and(|why| why.contains("at its end")));
}

#[cfg(unix)]
#[test]
fn a_change_behind_a_symbolic_link_is_refused() {
    let target = tempfile::TempDir::new().expect("tempdir");
    let elsewhere = tempfile::TempDir::new().expect("tempdir");
    std::fs::create_dir(target.path().join("src")).expect("src");
    for (to, link) in [
        (elsewhere.path(), "linked"),
        (Path::new("src"), "alias"),
        (Path::new("src/a.rs"), "src/b.rs"),
    ] {
        std::os::unix::fs::symlink(to, target.path().join(link)).expect("link");
    }
    let refused = |path: &str| invalid_change(path, &tree(&[]), target.path()).is_some();
    for path in ["linked/a.rs", "linked/", "alias/a.rs", "alias/new/a.rs"] {
        assert!(refused(path), "{path}");
    }
    // The link itself can be replaced.
    for path in ["src/a.rs", "src/new/a.rs", "src/b.rs", "linked"] {
        assert!(!refused(path), "{path}");
    }
}
