#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;

use super::*;

fn lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn trace_line_has_the_envelope_and_the_data() {
    let td = tempfile::tempdir().unwrap();
    let trace = Trace::new(td.path().join(TRACE_FILENAME));
    let ids = TraceIds {
        plan: Some("pl-1"),
        work: Some("wk-1"),
        attempt: Some(3),
        bundle: None,
        role: Some("implementer"),
        iteration: 5,
    };
    trace.record("tool", ids, &json!({ "a": "line\nbreak" }));

    let mut line = lines(trace.path()).remove(0);
    let ts = line.as_object_mut().unwrap().remove("ts").unwrap();
    assert!(ts.as_u64().unwrap() > 1_700_000_000_000, "milliseconds: {ts}");
    assert_eq!(
        line,
        json!({
            "kind": "tool", "plan": "pl-1", "work": "wk-1", "attempt": 3, "bundle": null,
            "role": "implementer", "iteration": 5, "data": { "a": "line\nbreak" },
        })
    );
}

#[test]
fn trace_file_is_readable_by_the_owner_only() {
    let td = tempfile::tempdir().unwrap();
    let trace = Trace::new(td.path().join(TRACE_FILENAME));
    trace.record("tool", TraceIds::default(), &Value::Null);
    let mode = trace.path().metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn trace_lines_that_failed_are_counted_before_the_next_one() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path().join("later");
    let trace = Trace::new(dir.join(TRACE_FILENAME));
    let record = |kind| trace.record(kind, TraceIds::default(), &Value::Null);
    assert!(!record("one"), "the caller learns that the line is missing");
    assert!(!record("two"));
    std::fs::create_dir(&dir).unwrap();
    assert!(record("three"));
    trace.record("four", TraceIds::default(), &Value::Null);

    let lines = lines(trace.path());
    let kinds: Vec<_> = lines.iter().map(|l| l["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, [LOST_KIND, "three", "four"]);
    assert_eq!(lines[0]["data"]["count"], 2);
}

#[test]
fn trace_lines_from_many_threads_stay_whole() {
    let td = tempfile::tempdir().unwrap();
    let trace = Trace::new(td.path().join(TRACE_FILENAME));
    let big = json!("x".repeat(20_000));
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| (0..20).for_each(|_| assert!(trace.record("tool", TraceIds::default(), &big))));
        }
    });
    let lines = lines(trace.path());
    assert_eq!(lines.len(), 160);
    assert!(lines.iter().all(|l| l["data"] == big));
}
