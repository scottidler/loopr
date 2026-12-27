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
