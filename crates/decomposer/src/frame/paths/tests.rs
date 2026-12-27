use domain::{PathUse, SortedPath};

use super::{invalid_change, is_sorted, named_paths, sort_paths};

fn named(text: &str) -> Vec<String> {
    let files = ["core/src/page.rs", "Makefile"].map(String::from);
    named_paths([text].into_iter(), &files)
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
            vec!["page.rs", "Makefile"],
        ),
        ("src/no-backticks.rs", vec![]),
        ("`and/or`, `origin/main`, `application/json`", vec![]),
        (
            "`https://a.b/c.html`, `~/.config/x.yml`, `/etc/x.conf`, `../a.rs`",
            vec![],
        ),
        ("`tests/*.rs`, `{a,b}/c.rs`", vec![]),
    ] {
        assert_eq!(named(text), expected, "{text}");
    }
}

#[test]
fn a_path_is_sorted_by_itself_its_folder_or_a_file_in_it() {
    let sorted = [
        path("crates/x/src/doc.rs", PathUse::Change),
        path("docs/", PathUse::Read),
    ];
    for named in [
        "crates/x/src/doc.rs",
        "src/doc.rs",
        "doc.rs",
        "crates/x/src/",
        "docs/a.md",
    ] {
        assert!(is_sorted(named, &sorted), "{named}");
    }
    for named in ["src/other.rs", "oc.rs", "src/do", "docs2/a.md"] {
        assert!(!is_sorted(named, &sorted), "{named}");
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
        assert!(invalid_change(path).is_some(), "{path}");
    }
    for path in ["src/a.rs", "src/", ".gitignore", ".github/ci.yml", "a file.md"] {
        assert_eq!(invalid_change(path), None, "{path}");
    }
}
