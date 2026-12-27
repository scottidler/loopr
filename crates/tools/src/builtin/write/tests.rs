use super::*;

use crate::denylist::BashDenylist;
use crate::router::LaneRouter;
use crate::sandbox::SandboxMode;
use crate::tool::ToolContext;
use std::sync::Arc;

fn ctx(dir: &std::path::Path) -> ToolContext {
    ToolContext {
        working_dir: dir.to_path_buf(),
        router: Arc::new(LaneRouter::new(SandboxMode::Off).unwrap()),
        sandbox: SandboxMode::Off,
        path_deny_patterns: vec![".env".into()],
        bash_denylist: Arc::new(BashDenylist::with_base()),
        persist_base: None,
        invocation_id: None,
    }
}

#[tokio::test]
async fn writes_and_creates_parent_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("nested/deep/hello.txt");
    let out = execute(
        Input {
            path: p.clone(),
            content: "hi there".into(),
        },
        &ctx(dir.path()),
    )
    .await
    .unwrap();
    assert_eq!(out.bytes_written, 8);
    assert!(p.exists(), "file must exist after write");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "hi there");
}

#[tokio::test]
async fn overwrites_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("f.txt");
    std::fs::write(&p, "before").unwrap();
    let _ = execute(
        Input {
            path: p.clone(),
            content: "after".into(),
        },
        &ctx(dir.path()),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "after");
}

#[tokio::test]
async fn rejects_deny_pattern_path() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(".env");
    let err = execute(
        Input {
            path: p,
            content: "SECRET=1".into(),
        },
        &ctx(dir.path()),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::PathDenied(_)));
}

#[tokio::test]
async fn a_path_that_climbs_out_of_a_missing_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("worktree");
    std::fs::create_dir(&root).unwrap();
    // With a link in the folder of the tests, another check would refuse the path already.
    let root = root.canonicalize().unwrap();
    let mut c = ctx(&root);
    c.sandbox = SandboxMode::Required;
    for path in ["nope/../../out.txt", "nope/deeper/../../../out.txt"] {
        let input = Input {
            path: path.into(),
            content: "evil".into(),
        };
        let err = execute(input, &c).await.unwrap_err();
        assert!(matches!(err, Error::SandboxViolation(_)), "{path}: {err:?}");
    }
    assert!(!dir.path().join("out.txt").exists());
    assert!(!root.join("nope").exists());
}

#[tokio::test]
async fn rejects_escape_when_sandboxed() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let victim = other.path().join("victim.txt");
    let mut c = ctx(dir.path());
    c.sandbox = SandboxMode::Required;
    let err = execute(
        Input {
            path: victim,
            content: "evil".into(),
        },
        &c,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::SandboxViolation(_)));
}

#[tokio::test]
async fn a_config_file_that_stops_parsing_is_written_with_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let write = async |name: &str, content: &str| {
        let input = Input {
            path: name.into(),
            content: content.into(),
        };
        let note = execute(input, &ctx(dir.path())).await.unwrap().note;
        assert_eq!(std::fs::read_to_string(dir.path().join(name)).unwrap(), content);
        note
    };
    assert_eq!(write("a.json", "{}").await, None);
    let note = write("a.json", "{\"a\": 1,\n\"b\"}").await.unwrap();
    assert!(note.contains("line 2"), "{note}");
    assert_eq!(write("a.json", "{\"a\"").await, None, "it did not parse before");
    assert!(write("new/b.toml", "a = ").await.is_some());
    assert_eq!(write("a.txt", "{").await, None);
}

#[tokio::test]
async fn what_stands_there_is_read_only_for_a_config_file_of_a_normal_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::write(path("a.json"), "{}").unwrap();
    std::fs::write(path("a.rs"), "").unwrap();
    std::fs::write(path("b.json"), " ".repeat(syntax::MAX_BYTES + 1)).unwrap();
    std::fs::create_dir(path("c.json")).unwrap();
    let before = async |name: &str| syntax::before_a_write(&path(name)).await;
    assert_eq!(before("a.json").await, syntax::Before::Text(b"{}".to_vec()));
    assert_eq!(before("d.json").await, syntax::Before::Nothing);
    for name in ["a.rs", "b.json", "c.json"] {
        assert_eq!(before(name).await, syntax::Before::Unknown, "{name}");
    }
}
