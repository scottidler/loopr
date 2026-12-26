use super::*;

use crate::builtin::listing::fixture::{ctx, repo};

fn input(path: Option<&str>, depth: Option<u64>) -> Input {
    Input {
        path: path.map(PathBuf::from),
        depth,
    }
}

#[tokio::test]
async fn tree_indents_each_level_down_to_the_depth() {
    let td = repo(&["a/b/c/d.txt", "a/z.txt", "a-b.txt", "target/out"]);
    let out = execute(input(None, None), &ctx(td.path())).await.unwrap();
    assert_eq!(
        out.entries,
        [".gitignore", "a/", "  b/", "    c/", "  z.txt", "a-b.txt"]
    );

    let out = execute(input(Some("a"), Some(1)), &ctx(td.path())).await.unwrap();
    assert_eq!(out.entries, ["b/", "z.txt"]);
}

#[tokio::test]
async fn tree_refuses_a_depth_of_zero() {
    let td = repo(&["a.txt"]);
    let err = execute(input(None, Some(0)), &ctx(td.path())).await.unwrap_err();
    assert!(matches!(err, ToolError::InvalidInput(_)), "{err:?}");
}

#[tokio::test]
async fn tree_refuses_a_path_outside_the_worktree() {
    let td = repo(&["a.txt"]);
    let err = execute(input(Some("/etc"), None), &ctx(td.path())).await.unwrap_err();
    assert!(matches!(err, ToolError::SandboxViolation(_)), "{err:?}");
}

#[tokio::test]
async fn tree_shows_nothing_of_an_ignored_folder() {
    let td = repo(&["target/debug/out"]);
    let out = execute(input(Some("target"), None), &ctx(td.path())).await.unwrap();
    assert_eq!(out.entries, Vec::<String>::new());
}
