#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;

use super::*;

/// A run directory with a trace that was written `age` seconds ago.
fn run(runs: &Path, process: &str, content: &str, age: u64) -> PathBuf {
    let dir = runs.join(process);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(TRACE_FILENAME);
    std::fs::write(&path, content).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(age))
        .unwrap();
    path
}

#[test]
fn newest_trace_is_picked_over_all_sessions_and_runs_without_one_are_passed_over() {
    let dir = TempDir::new().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    let older = run(&a, "pc-old", "{}\n", 100);
    let newer = run(&b, "pc-new", "{}\n", 50);
    run(&b, "pc-empty", "", 0);
    std::fs::create_dir_all(a.join("pc-client")).unwrap();
    let dirs = [a, b];

    assert_eq!(newest_trace(&dirs, None), Some(newer));
    assert_eq!(newest_trace(&dirs, Some("pc-old")), Some(older));
    assert_eq!(newest_trace(&dirs, Some("pc-client")), None);
    assert_eq!(newest_trace(&dirs, Some("../a/pc-old")), None);
}

#[test]
fn trace_that_is_not_there_is_an_error_that_names_the_directory() {
    let dir = TempDir::new().unwrap();
    let err = find_trace(dir.path(), Some("pc-absent")).unwrap_err().to_string();
    let slug = target_slug(dir.path()).unwrap();
    assert!(err.contains(&format!("targets/{slug}/runs/pc-absent")), "{err}");
}

#[test]
fn broken_line_keeps_its_number_and_does_not_end_the_reading() {
    let dir = TempDir::new().unwrap();
    let path = run(
        dir.path(),
        "pc-a",
        "{\"kind\":\"call\"}\n{\"kind\":\n[1]\n{\"kind\":\"tool\"}",
        0,
    );
    let entries = read_trace(&path).unwrap();
    let read: Vec<(usize, bool)> = entries.iter().map(|e| (e.number, e.line.is_ok())).collect();
    assert_eq!(read, [(1, true), (2, false), (3, false), (4, true)]);
    assert_eq!(entries[1].raw, b"{\"kind\":");
}

#[test]
fn the_filter_keeps_the_lines_of_the_work_and_what_could_be_one() {
    let lines = [
        r#"{"kind":"call","work":"wk-a","attempt":1}"#,
        r#"{"kind":"call","work":"wk-b","attempt":1}"#,
        r#"{"kind":"stage","work":null}"#,
        r#"{"kind":"lost","work":null}"#,
        "half a li",
        r#"{"kind":"call","work":"wk-a","attempt":2}"#,
    ];
    let kept = |work, attempt| -> Vec<usize> {
        let entries = lines.iter().zip(1..).map(|(l, at)| TraceEntry::parse(at, l.as_bytes()));
        let kept = entries.filter(|e| e.matches(work, attempt));
        kept.map(|e| e.number).collect()
    };
    assert_eq!(kept(Some("wk-a"), None), [1, 4, 5, 6]);
    assert_eq!(kept(Some("wk-a"), Some(2)), [4, 5, 6]);
    assert_eq!(kept(None, None), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn one_attempt_is_read_and_what_is_missing_is_counted() {
    let dir = TempDir::new().unwrap();
    let content = concat!(
        r#"{"kind":"tool","work":"wk-a","attempt":1,"data":"first"}"#,
        "\n",
        r#"{"kind":"tool","work":"wk-a","attempt":2,"data":"another attempt"}"#,
        "\n",
        r#"{"kind":"tool","work":"wk-b","attempt":1,"data":"another Work"}"#,
        "\n",
        r#"{"kind":"stage","work":null,"attempt":null,"data":"no Work"}"#,
        "\n{\"kind\":\"tool\",\"work\":\"wk-a\n",
        r#"{"kind":"lost","work":null,"attempt":null,"data":{"count":3}}"#,
        "\n",
        r#"{"kind":"turn","work":"wk-a","attempt":1,"data":"last"}"#,
        "\n{\"kind\":",
    );
    let path = run(dir.path(), "pc-a", content, 0);
    let read = read_attempt(&path, "wk-a", 1).unwrap();
    let data: Vec<&Value> = read.lines.iter().map(|l| &l["data"]).collect();
    assert_eq!(data, ["first", "last"]);
    assert_eq!((read.unreadable, read.lost), (2, 3));

    let gone = read_attempt(&dir.path().join("gone.jsonl"), "wk-a", 1);
    assert!(matches!(gone, Err(QueryError::Io { .. })), "{gone:?}");
}
