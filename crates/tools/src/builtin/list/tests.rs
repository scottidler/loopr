use super::*;

use crate::builtin::listing::fixture::{ctx, repo};

fn input(path: &str) -> Input {
    Input {
        path: Some(path.into()),
    }
}

#[tokio::test]
async fn list_shows_one_level_with_folders_marked() {
    let td = repo(&["b.txt", "src/main.rs", "src/deep/x.rs", "target/out"]);
    let out = execute(Input { path: None }, &ctx(td.path())).await.unwrap();
    assert_eq!(out.entries, [".gitignore", "b.txt", "src/"]);
    assert_eq!((out.omitted, out.truncated), (0, false));

    let out = execute(input("src"), &ctx(td.path())).await.unwrap();
    assert_eq!(out.entries, ["deep/", "main.rs"]);
}

#[tokio::test]
async fn list_refuses_a_path_outside_the_worktree() {
    let td = repo(&["a.txt"]);
    let err = execute(input(".."), &ctx(td.path())).await.unwrap_err();
    assert!(matches!(err, ToolError::SandboxViolation(_)), "{err:?}");
}

#[tokio::test]
async fn list_shows_nothing_of_an_ignored_folder() {
    let td = repo(&["target/debug/out"]);
    let out = execute(input("target"), &ctx(td.path())).await.unwrap();
    assert_eq!(out.entries, Vec::<String>::new());
}

#[tokio::test]
async fn list_counts_the_rest_of_a_large_folder() {
    let long = "n".repeat(100);
    let files: Vec<String> = (0..1200).map(|i| format!("big/{long}-{i:04}")).collect();
    let td = repo(&files.iter().map(String::as_str).collect::<Vec<_>>());
    let out = execute(input("big"), &ctx(td.path())).await.unwrap();
    assert_eq!((out.entries.len(), out.omitted, out.truncated), (1000, 200, true));
}
