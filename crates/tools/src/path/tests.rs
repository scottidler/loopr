#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use super::*;

/// A repo with a file, a folder, a link to each, a link out of it, and a broken one.
fn repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src/deep")).unwrap();
    std::fs::write(root.join("src/a.rs"), "").unwrap();
    for (to, link) in [
        ("/etc", "outside"),
        ("src", "alias"),
        ("a.rs", "src/b.rs"),
        ("nothing", "broken"),
    ] {
        std::os::unix::fs::symlink(to, root.join(link)).unwrap();
    }
    dir
}

fn change(root: &Path, path: &str) -> Option<String> {
    let is_folder = |path: &str| root.join(path).is_dir();
    invalid_change(path, is_folder, root).map(str::to_string)
}

fn file(root: &Path, path: &str) -> Option<String> {
    let denied = [".env".to_string(), "secret".to_string()];
    invalid_file(path, &denied, |path| on_disk(root, path))
}

#[test]
fn each_kind_of_path_is_refused_with_its_reason_in_both_modes() {
    let dir = repo();
    for (path, for_a_change, for_a_file) in [
        ("", "names no file", "names no file"),
        ("./", "names no file", "names no file"),
        (".git/config", "git or to loopr", "git or to loopr"),
        (".loopr/config.yml", "git or to loopr", "git or to loopr"),
        ("/etc/passwd", "absolute", "absolute"),
        ("~/a.rs", "absolute", "absolute"),
        ("src/../../a.rs", "traversal", "traversal"),
        ("src\\a.rs", "backslash", "backslash"),
        ("src/*.rs", "wildcard", "wildcard"),
        ("src", "put a `/`", "it is a folder (name each file)"),
        (
            "alias/a.rs",
            "a folder in it is a symbolic link",
            "a folder in it is a symbolic link",
        ),
        (
            "outside/new",
            "a folder in it is a symbolic link",
            "a folder in it is a symbolic link",
        ),
    ] {
        let told = change(dir.path(), path).unwrap_or_else(|| panic!("{path} is a change"));
        assert!(told.contains(for_a_change), "{path}: {told}");
        let told = file(dir.path(), path).unwrap_or_else(|| panic!("{path} is a file"));
        assert!(told.contains(for_a_file), "{path}: {told}");
    }
}

#[test]
fn only_a_request_refuses_folders_links_and_denied_paths() {
    let dir = repo();
    for (path, why) in [
        ("src/", "it is a folder"),
        ("new/", "it is a folder"),
        ("src/b.rs", "it is a symbolic link"),
        ("broken", "it is a symbolic link"),
        (".env", "`.env`"),
        ("src/my-secrets/a.rs", "`secret`"),
        ("lib/x/.git/config", "git or to loopr"),
        ("./src/a.rs", "as git does"),
        ("src//a.rs", "as git does"),
    ] {
        assert_eq!(change(dir.path(), path), None, "{path}");
        let told = file(dir.path(), path).unwrap_or_else(|| panic!("{path} is a file"));
        assert!(told.contains(why), "{path}: {told}");
    }
}

#[test]
fn a_file_may_be_there_or_be_new() {
    let dir = repo();
    for path in [
        "src/a.rs",
        "src/new.rs",
        "new/deep/a.rs",
        ".gitignore",
        ".github/ci.yml",
        "a file.md",
    ] {
        assert_eq!(change(dir.path(), path), None, "{path}");
        assert_eq!(file(dir.path(), path), None, "{path}");
    }
}

#[test]
fn a_path_that_cannot_be_looked_at_is_refused() {
    for unreadable in ["src", "src/a.rs"] {
        let found = |path: &str| match path == unreadable {
            true => Err(io::Error::other("no luck")),
            false => Ok(Found::Nothing),
        };
        let told = invalid_file("src/a.rs", &[], found).unwrap();
        assert!(told.contains(&format!("`{unreadable}`: no luck")), "{told}");
    }
}

#[test]
fn a_sentence_names_a_file_by_its_path_its_end_or_a_folder_above_it() {
    let path = "crates/shop/src/till.rs";
    for text in [
        "never change crates/shop/src/till.rs.",
        "`crates/shop/src/till.rs:12` stays",
        "**./src/till.rs** stays",
        "(till.rs)",
        "| till.rs | read |",
        "leave [src/till.rs] alone",
        "nothing below crates/shop/ changes",
        "nothing in `shop` changes",
        "nothing in crates/shop changes",
        "never crates/*/src/**",
        "never `**/till.rs`",
        "no *.rs file",
        "never crates/{shop,store}/src",
        "never crates/<name>/src",
        "it's /crates, all of it",
    ] {
        assert!(is_named_in(text, path), "{text}");
    }
    for text in [
        "the shop opens",
        "crates and more crates",
        "never change src/till.py or src/till.rs.bak",
        "a till",
        "`shops`",
        "shop/till.rs",
        "2 * 3 and a **bold** word",
        "`*`",
        "it is {crates and <src",
        "../till",
        "",
    ] {
        assert!(!is_named_in(text, path), "{text}");
    }
    assert!(is_named_in("the Makefile stays", "Makefile"));
    assert!(
        !is_named_in("the Makefile stays", "tools/Makefile"),
        "in doubt it needs a mark"
    );
    assert!(is_named_in("the `Makefile` stays", "tools/Makefile"));
}

#[test]
fn a_denied_path_is_known_by_any_of_its_parts() {
    let denied = [".env".to_string(), "secret".to_string()];
    for (path, is_denied) in [("a/.env.local", true), ("my-secrets/a.rs", true), ("a/env.rs", false)] {
        assert_eq!(is_denied_by(path, &denied), is_denied, "{path}");
    }
}

/// The place where `write` puts the file, whatever the model calls it.
#[test]
fn a_path_has_the_name_that_git_gives_it() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::os::unix::fs::symlink("src", root.join("alias")).unwrap();
    std::os::unix::fs::symlink("..", root.join("out")).unwrap();
    let absolute = root.join("src/new.rs");
    for (path, name) in [
        ("src/new.rs", Some("src/new.rs")),
        ("./src//new.rs", Some("src/new.rs")),
        ("src/../b/c/new.rs", Some("b/c/new.rs")),
        ("alias/new.rs", Some("src/new.rs")),
        (absolute.to_str().unwrap(), Some("src/new.rs")),
        ("../new.rs", None),
        ("out/new.rs", None),
        ("/etc/new.rs", None),
    ] {
        assert_eq!(name_below(&root, path).as_deref(), name, "{path}");
    }
}
