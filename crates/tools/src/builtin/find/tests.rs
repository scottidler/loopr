use super::*;

use crate::builtin::listing::fixture::{ctx, repo};

fn input(pattern: &str, path: Option<&str>, kind: Option<Kind>) -> Input {
    Input {
        pattern: pattern.into(),
        path: path.map(PathBuf::from),
        kind,
    }
}

#[tokio::test]
async fn find_matches_names_at_any_depth() {
    let td = repo(&["main.rs", "src/deep/main.rs", "src/lib.rs", "target/main.rs"]);
    let out = execute(input("main.*", None, None), &ctx(td.path())).await.unwrap();
    assert_eq!(out.paths, ["main.rs", "src/deep/main.rs"]);

    let out = execute(input("*.rs", Some("src"), None), &ctx(td.path()))
        .await
        .unwrap();
    assert_eq!(out.paths, ["src/deep/main.rs", "src/lib.rs"]);
}

#[tokio::test]
async fn find_keeps_only_the_type_that_was_asked_for() {
    let td = repo(&["docs/a.md", "src/docs"]);
    let ctx = ctx(td.path());
    let find = |kind| execute(input("docs", None, kind), &ctx);
    assert_eq!(find(None).await.unwrap().paths, ["docs/", "src/docs"]);
    assert_eq!(find(Some(Kind::Folder)).await.unwrap().paths, ["docs/"]);
    assert_eq!(find(Some(Kind::File)).await.unwrap().paths, ["src/docs"]);
}

#[tokio::test]
async fn find_reads_the_type_field() {
    let input: Input = serde_json::from_value(serde_json::json!({ "pattern": "x", "type": "d" })).unwrap();
    assert_eq!(input.kind, Some(Kind::Folder));
    assert!(serde_json::from_value::<Input>(serde_json::json!({ "pattern": "x", "type": "l" })).is_err());
}

#[tokio::test]
async fn find_refuses_a_pattern_with_a_slash_and_a_broken_one() {
    let td = repo(&["a.txt"]);
    for pattern in ["src/*.rs", "["] {
        let err = execute(input(pattern, None, None), &ctx(td.path())).await.unwrap_err();
        assert!(matches!(err, ToolError::InvalidInput(_)), "{pattern}: {err:?}");
    }
}

#[tokio::test]
async fn find_refuses_a_path_outside_the_worktree() {
    let td = repo(&["a.txt"]);
    let err = execute(input("*", Some(".."), None), &ctx(td.path()))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::SandboxViolation(_)), "{err:?}");
}

#[tokio::test]
async fn find_shows_nothing_of_an_ignored_folder() {
    let td = repo(&["target/debug/out.rs"]);
    let out = execute(input("*.rs", Some("target"), None), &ctx(td.path()))
        .await
        .unwrap();
    assert_eq!(out.paths, Vec::<String>::new());
    let out = execute(input("*.rs", None, None), &ctx(td.path())).await.unwrap();
    assert_eq!(out.paths, Vec::<String>::new());
}
