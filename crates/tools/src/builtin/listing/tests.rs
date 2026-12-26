use super::*;

use fixture::{ctx, git, repo, set_mode};

fn names(folder: &Folder) -> Vec<String> {
    folder.entries.keys().cloned().collect()
}

#[tokio::test]
async fn read_folder_keeps_names_with_spaces_newlines_and_other_letters() {
    let td = repo(&["a b.txt", "new\nline.txt", "café/日本.txt"]);
    let folder = read_folder(None, &ctx(td.path())).await.unwrap();
    assert_eq!(
        names(&folder),
        [".gitignore", "a b.txt", "café/日本.txt", "new\nline.txt"]
    );
}

#[tokio::test]
async fn read_folder_drops_loopr_and_files_that_are_gone() {
    let td = repo(&["kept.txt", "gone.txt", ".loopr/record.jsonl", "sub/.loopr/x"]);
    git(td.path(), &["add", "-A", "-f"]);
    std::fs::remove_file(td.path().join("gone.txt")).unwrap();
    let folder = read_folder(None, &ctx(td.path())).await.unwrap();
    assert_eq!(names(&folder), [".gitignore", "kept.txt"]);
}

#[tokio::test]
async fn read_folder_marks_a_nested_repository_as_a_folder() {
    let td = repo(&["nested/inner.txt"]);
    git(&td.path().join("nested"), &["init", "-q"]);
    let folder = read_folder(None, &ctx(td.path())).await.unwrap();
    assert!(folder.nodes(1)[&vec!["nested"]], "{folder:?}");
}

#[tokio::test]
async fn read_folder_reads_the_saved_file_when_the_lane_cut_the_output() {
    let long = "n".repeat(100);
    let files: Vec<String> = (0..1500).map(|i| format!("{long}-{i:04}")).collect();
    let td = repo(&files.iter().map(String::as_str).collect::<Vec<_>>());
    let folder = read_folder(None, &ctx(td.path())).await.unwrap();
    // 1500 files and `.gitignore`, far more than the lane hands back inline.
    assert_eq!(folder.entries.len(), 1501);
    let (entries, omitted) = capped(names(&folder));
    assert_eq!((entries.len(), omitted), (MAX_ENTRIES, 501));
}

#[tokio::test]
async fn read_folder_fails_when_git_fails() {
    let td = tempfile::tempdir().unwrap();
    let err = read_folder(None, &ctx(td.path())).await.unwrap_err();
    assert!(
        matches!(&err, ToolError::ExecutionFailed(m) if m.contains("git ls-files failed")),
        "{err:?}"
    );
}

#[tokio::test]
async fn read_folder_refuses_a_file() {
    let td = repo(&["a.txt"]);
    let err = read_folder(Some(Path::new("a.txt")), &ctx(td.path()))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::InvalidInput(_)), "{err:?}");
}

#[test]
fn capped_counts_nothing_at_the_limit() {
    let (entries, omitted) = capped(vec![String::new(); MAX_ENTRIES]);
    assert_eq!((entries.len(), omitted), (MAX_ENTRIES, 0));
    let (entries, omitted) = capped(vec![String::new(); MAX_ENTRIES + 1]);
    assert_eq!((entries.len(), omitted), (MAX_ENTRIES, 1));
}

#[tokio::test]
async fn saved_output_takes_the_lines_of_stderr_out() {
    let td = tempfile::tempdir().unwrap();
    let file = td.path().join("out.log");
    std::fs::write(&file, "warning: odd\na\0b\0").unwrap();
    let cut = SpawnResult {
        stdout: String::new(),
        stderr: "warning: odd\n".into(),
        combined_output: String::new(),
        exit_code: 0,
        duration_ms: 0,
        timed_out: false,
        persisted_output_path: Some(file),
        truncated: true,
    };
    assert_eq!(saved_output(cut.clone()).await.unwrap(), "a\0b\0");

    let unsaved = SpawnResult {
        persisted_output_path: None,
        ..cut.clone()
    };
    assert!(saved_output(unsaved).await.is_err());
    let lost = SpawnResult {
        stderr: format!("{CUT_MARKER} 1 bytes]"),
        ..cut
    };
    assert!(saved_output(lost).await.is_err());
}

/// The implementer works in a linked worktree, whose `.git` is a file that
/// points outside of the folder that the lane may write to.
#[tokio::test]
async fn read_folder_works_in_a_linked_worktree() {
    let main = repo(&["a.txt"]);
    git(main.path(), &["add", "-A"]);
    git(main.path(), &["commit", "-qm", "base"]);
    let parent = tempfile::tempdir().unwrap();
    let linked = parent.path().join("linked");
    let linked_str = linked.to_str().unwrap();
    git(main.path(), &["worktree", "add", "-q", "--detach", linked_str]);
    let folder = read_folder(None, &ctx(&linked)).await.unwrap();
    assert_eq!(names(&folder), [".gitignore", "a.txt"]);
}

/// One folder that git cannot open must not make the root unusable.
#[tokio::test]
async fn read_folder_says_what_git_could_not_open() {
    let td = repo(&["open.txt", "locked/hidden.txt"]);
    let whole = read_folder(None, &ctx(td.path())).await.unwrap();
    assert_eq!(whole.note, None);

    set_mode(td.path(), "locked", 0);
    let folder = read_folder(None, &ctx(td.path())).await;
    set_mode(td.path(), "locked", 0o755);
    let folder = folder.unwrap();
    assert_eq!(names(&folder), [".gitignore", "open.txt"]);
    let note = folder.note.unwrap();
    assert!(
        note.starts_with("this can be incomplete, git said: ") && note.contains("locked"),
        "{note}"
    );
}

/// Git knows a tracked file from its index, also when nobody may look at it.
#[tokio::test]
async fn read_folder_keeps_a_tracked_file_that_cannot_be_looked_at() {
    let td = repo(&["locked/a.txt", "file/b.txt"]);
    git(td.path(), &["add", "-A"]);
    // Gone: what was its folder is a file now.
    std::fs::remove_dir_all(td.path().join("file")).unwrap();
    std::fs::write(td.path().join("file"), "x\n").unwrap();
    set_mode(td.path(), "locked", 0);
    let folder = read_folder(None, &ctx(td.path())).await;
    set_mode(td.path(), "locked", 0o755);
    assert_eq!(names(&folder.unwrap()), [".gitignore", "file", "locked/a.txt"]);
}

#[test]
fn note_of_git_is_cut_at_500_characters() {
    let note = |said: &str| note_of(said).map(|note| note.replace("this can be incomplete, git said: ", ""));
    assert_eq!(note(" \n"), None);
    let at_the_limit = "\u{e9}".repeat(500);
    assert_eq!(note(&format!("{at_the_limit}\n")), Some(at_the_limit.clone()));
    assert_eq!(note(&format!("{at_the_limit}x")), Some(format!("{at_the_limit}...")));
}

/// `list`, `tree` and `find` hand the note on.
#[tokio::test]
async fn note_of_git_is_in_the_result_of_each_tool() {
    let td = repo(&["open.txt", "locked/hidden.txt"]);
    set_mode(td.path(), "locked", 0);
    let mut outputs = Vec::new();
    for (tool, input) in [
        ("list", serde_json::json!({})),
        ("tree", serde_json::json!({})),
        ("find", serde_json::json!({ "pattern": "*.txt" })),
    ] {
        outputs.push((tool, crate::dispatch(tool, input, &ctx(td.path())).await));
    }
    set_mode(td.path(), "locked", 0o755);
    for (tool, output) in outputs {
        let output = output.unwrap();
        assert!(output["note"].as_str().unwrap().contains("locked"), "{tool}: {output}");
        assert_eq!(output["omitted"], 0);
    }
}
