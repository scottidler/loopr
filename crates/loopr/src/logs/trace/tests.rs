#![allow(clippy::unwrap_used)]

use chrono::{FixedOffset, Offset, Utc};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;

/// 2026-01-01 00:00:00 UTC.
const START: u64 = 1_767_225_600_000;

fn line(second: u64, kind: &str, work: Option<&str>, turn: u32, data: Value) -> String {
    let (role, attempt) = match work {
        Some(_) => ("implementer", json!(1)),
        None => ("director", Value::Null),
    };
    json!({
        "ts": START + second * 1000, "kind": kind, "plan": "pl-1", "work": work,
        "attempt": attempt, "bundle": null, "role": role, "iteration": turn, "data": data,
    })
    .to_string()
}

fn request(second: u64, work: &str, turn: u32, call: u64) -> String {
    let body = json!({ "model": "sonnet", "system": "Be brief.\nUse tools." });
    line(
        second,
        "call",
        Some(work),
        turn,
        json!({ "event": "request", "call": call, "body": body }),
    )
}

fn reply(second: u64, work: &str, turn: u32, call: u64, stop: &str, outcome: &str) -> String {
    line(
        second,
        "call",
        Some(work),
        turn,
        json!({
            "event": "reply", "call": call, "status": 200, "latency_ms": 1500,
            "stop_reason": stop, "outcome": outcome, "error": null,
            "body": { "usage": { "input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 7 } },
        }),
    )
}

fn entries(lines: &[String]) -> Vec<TraceEntry> {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(telemetry::TRACE_FILENAME);
    std::fs::write(&path, lines.join("\n")).unwrap();
    telemetry::read_trace(&path).unwrap()
}

fn utc() -> FixedOffset {
    Utc.fix()
}

/// Two Works: one reply is cut off, one call got none.
fn two_works() -> Vec<String> {
    vec![
        request(1, "wk-a", 1, 1),
        request(2, "wk-b", 1, 2),
        reply(3, "wk-a", 1, 1, "max_tokens", "truncated"),
        line(
            4,
            "turn",
            Some("wk-a"),
            1,
            json!({ "read": ["src/a.rs", "src/b.rs"], "matched": [], "matched_partial": false,
                    "changed": ["src/a.rs"], "created": [], "deleted": [], "error": null }),
        ),
        line(5, "lost", None, 0, json!({ "count": 2 })),
    ]
}

#[test]
fn cut_off_reply_and_missing_reply_stand_out_in_the_timeline() {
    let expected = "\
00:00:01  implementer  wk-a  a1  t1    call sonnet: REPLY CUT OFF at the output limit  (in 10 +7 cached out 5 tokens, 1.5s)
00:00:02  implementer  wk-b  a1  t1    call sonnet: NO REPLY
00:00:04  implementer  wk-a  a1  t1    turn ended
          read: src/a.rs, src/b.rs
          changed: src/a.rs
00:00:05  director     -     -   -     LOST: 2 trace lines could not be written
";
    assert_eq!(render(&entries(&two_works()), false, utc()), expected);
}

#[test]
fn refusal_and_full_context_window_stand_out_like_a_cut_off_reply() {
    for (stop, expected) in [
        ("refusal", "call sonnet: THE MODEL REFUSED  ("),
        (
            "model_context_window_exceeded",
            "call sonnet: REPLY CUT OFF, the context window is full  (",
        ),
        ("tool_use", "call sonnet: ok, tool_use  ("),
    ] {
        let lines = [request(1, "wk-a", 1, 1), reply(2, "wk-a", 1, 1, stop, "ok")];
        let shown = render(&entries(&lines), false, utc());
        assert!(shown.contains(expected), "{stop}: {shown}");
    }
}

/// The stop reason arrives before the end of the stream.
#[test]
fn reply_that_failed_after_its_stop_reason_is_shown_as_failed() {
    for stop in ["refusal", "model_context_window_exceeded", "max_tokens", "tool_use"] {
        let lines = [request(1, "wk-a", 1, 1), reply(2, "wk-a", 1, 1, stop, "retryable")];
        let shown = render(&entries(&lines), false, utc());
        assert!(
            shown.contains("call sonnet: FAILED (retryable, HTTP 200): "),
            "{stop}: {shown}"
        );
    }
}

#[test]
fn work_filter_leaves_the_other_work_out_and_keeps_the_lost_lines() {
    let mut kept = entries(&two_works());
    kept.retain(|e| e.matches(Some("wk-b"), None));
    let expected = "\
00:00:02  implementer  wk-b  a1  t1    call sonnet: NO REPLY
00:00:05  director     -     -   -     LOST: 2 trace lines could not be written
";
    assert_eq!(render(&kept, false, utc()), expected);
}

#[test]
fn broken_line_is_named_and_the_lines_around_it_are_shown() {
    let lines = vec![
        request(1, "wk-a", 1, 1),
        "{\"ts\": 17".to_string(),
        request(2, "wk-a", 2, 2),
    ];
    let shown = render(&entries(&lines), false, utc());
    let shown: Vec<&str> = shown.lines().collect();
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(
        shown[1].starts_with("line 2: BROKEN TRACE LINE, not read: "),
        "{shown:?}"
    );
    assert!(shown[2].contains("t2    call sonnet: NO REPLY"), "{shown:?}");
}

#[test]
fn stages_that_failed_or_never_ended_say_so() {
    let stage = |second, turn, data| line(second, "stage", None, turn, data);
    let lines = vec![
        stage(0, 1, json!({ "event": "input", "stage": "direct", "input": {} })),
        stage(
            2,
            1,
            json!({ "event": "output", "stage": "direct", "outcome": "error",
                    "error": "need help:\n  no way on", "output": {} }),
        ),
        stage(3, 2, json!({ "event": "input", "stage": "direct", "input": {} })),
        // The turn moves on while a stage runs.
        stage(
            3,
            0,
            json!({ "event": "input", "stage": "integrate", "try": 2, "input": {} }),
        ),
        stage(
            4,
            3,
            json!({ "event": "output", "stage": "integrate", "try": 2, "outcome": "ok",
                    "error": null, "output": { "tick": { "id": "tk-1" } } }),
        ),
    ];
    let shown = render(&entries(&lines), false, utc());
    let what: Vec<&str> = shown
        .lines()
        .map(|l| l.split_at(l.find("  stage").or(l.find("  STAGE")).unwrap() + 2).1)
        .collect();
    assert_eq!(
        what,
        [
            "stage direct started",
            "STAGE direct FAILED: need help: no way on  (2.0s)",
            "stage direct started, NO END RECORDED",
            "stage integrate (try 2) started",
            "stage integrate (try 2) ok: Tick tk-1  (1.0s)",
        ]
    );
}

/// A Plan can complete with less than a full audit, and its line says so.
#[test]
fn the_end_of_an_audit_shows_its_verdict() {
    let verdict = "PASSED. DEGRADED, which is less than a full audit, for 1 reason";
    let ended = json!({ "event": "output", "stage": "audit", "outcome": "ok", "error": null,
                        "output": { "audit": { "verdict": verdict } } });
    let shown = render(&entries(&[line(1, "stage", None, 0, ended)]), false, utc());
    assert!(shown.contains(&format!("stage audit ok: {verdict}")), "{shown}");
}

#[test]
fn a_pass_of_the_director_says_why_it_did_nothing() {
    let pass = |second, output| {
        let data = json!({ "event": "output", "stage": "direct", "outcome": "ok", "error": null, "output": output });
        line(second, "stage", None, 1, data)
    };
    let lines = vec![
        pass(
            1,
            json!({ "plan_inactive": true, "not_carried_out": [{ "action": "done" }] }),
        ),
        pass(2, json!({ "shutting_down": true })),
    ];
    let shown = render(&entries(&lines), false, utc());
    assert!(
        shown.contains("stage direct ok: nothing, because the Plan is not active"),
        "{shown}"
    );
    assert!(
        shown.contains("stage direct ok: no model call, because the daemon ends"),
        "{shown}"
    );
}

#[test]
fn full_prints_the_request_and_the_reply_whole_and_control_characters_spelled_out() {
    let long = "y".repeat(400);
    let lines = vec![
        request(1, "wk-a", 1, 1),
        reply(2, "wk-a", 1, 1, "end_turn", "ok"),
        line(
            3,
            "tool",
            Some("wk-a"),
            1,
            json!({ "action": { "type": "run_tool", "tool": "bash", "input": { "command": "make" } },
                    "result": "tool_output", "output": { "exit_code": 2, "stdout": format!("\u{1b}[31m{long}") },
                    "duration_ms": 20 }),
        ),
    ];
    let entries = entries(&lines);
    let plain = render(&entries, false, utc());
    assert!(plain.contains("tool bash make: exit 2  (0.0s)"), "{plain}");
    assert!(!plain.contains("Use tools.") && !plain.contains(&long), "{plain}");

    let full = render(&entries, true, utc());
    assert!(
        full.contains("system: |\n              Be brief.\n              Use tools.\n"),
        "{full}"
    );
    assert!(full.contains("stop_reason: end_turn\n"), "{full}");
    assert!(full.contains(&format!("stdout: \\u{{1b}}[31m{long}\n")), "{full}");
}

#[test]
fn attempt_names_the_files_that_its_patch_lacks() {
    let data = json!({
        "outcome": "error", "reason": "boom", "branch": "b",
        "large_files": [{ "path": "big.txt", "bytes": 2_000_000 }], "not_utf8": ["latin.txt"],
    });
    let shown = render(&entries(&[line(0, "attempt", Some("wk-1"), 1, data)]), false, utc());
    assert!(
        shown.contains("too large for the patch: ") && shown.contains("big.txt"),
        "{shown}"
    );
    assert!(shown.contains("not in the patch, not UTF-8: latin.txt"), "{shown}");
}

#[test]
fn full_reads_as_the_conversation_when_each_call_holds_its_new_messages() {
    let said = |role: &str, text: &str| json!({ "role": role, "content": [{ "type": "text", "text": text }] });
    let round = |second, call, from, messages: Value| {
        let body = json!({ "model": "sonnet", "messages": messages });
        let data = json!({ "event": "request", "call": call, "messages_from": from, "body": body });
        line(second, "call", Some("wk-a"), call, data)
    };
    let lines = vec![
        round(1, 1, 0, json!([said("user", "the brief")])),
        round(
            2,
            2,
            1,
            json!([said("assistant", "a request"), said("user", "a result")]),
        ),
    ];
    let full = render(&entries(&lines), true, utc());
    let texts: Vec<&str> = full.lines().filter_map(|l| l.trim().strip_prefix("text: ")).collect();
    assert_eq!(texts, ["the brief", "a request", "a result"]);
    assert!(full.contains("messages_from: 1\n"), "{full}");
}

#[test]
fn a_check_that_the_operator_has_overruled_neither_failed_nor_passed() {
    let data = json!({ "command": "proof", "exit_code": -1, "duration_ms": 0, "overruled": "the plan\nallows it" });
    let shown = render(&entries(&[line(1, "check", Some("wk-1"), 1, data)]), false, utc());
    let expected = "check `proof`: not run, overruled by the operator: the plan allows it\n";
    assert!(shown.contains(expected), "{shown}");
}

#[test]
fn a_break_line_is_no_failed_check_and_a_weak_test_stands_out() {
    let broken = |second, outcome: &str, code: i32, reason: Value| {
        let data = json!({
            "test": "skips", "file": "src/walk.rs", "outcome": outcome, "reason": reason, "duration_ms": 1500,
            "checks": [{ "command": "cargo test", "exit_code": code, "output_file": "/tmp/out" }],
        });
        line(second, "break", Some("wk-1"), 1, data)
    };
    let lines = [
        broken(1, "caught", 101, Value::Null),
        broken(2, "weak", 0, Value::Null),
        broken(3, "unclear", 101, json!("nothing compiled")),
    ];
    let shown = render(&entries(&lines), false, utc());
    assert!(
        shown.contains("break of `src/walk.rs`: `skips` failed, as wanted  (1.5s)\n"),
        "{shown}"
    );
    assert!(
        shown.contains("break of `src/walk.rs`: WEAK TEST `skips`, every check passed"),
        "{shown}"
    );
    assert!(shown.contains("unclear for `skips`: nothing compiled"), "{shown}");
    assert!(
        shown.contains("          `cargo test`: exit 101, whole output in /tmp/out\n"),
        "{shown}"
    );
    assert!(!shown.contains("CHECK FAILED"), "{shown}");
}

/// A question stops the Plan, so it stands out.
#[test]
fn a_request_for_files_says_who_answered_what() {
    let answered = |requests: Value| {
        let input = json!({ "files": [{ "path": "a.rs" }, { "path": "b.rs" }] });
        let data = json!({
            "action": { "type": "run_tool", "tool": "request_files", "input": input },
            "result": "files_answered", "output": { "requests": requests }, "duration_ms": 1500,
        });
        render(&entries(&[line(0, "tool", Some("wk-a"), 1, data)]), false, utc())
    };
    let request = |path: &str, answer: &str, by: &str| json!({ "path": path, "answer": answer, "answered_by": by, "answer_text": "since\nyes" });
    let shown = answered(json!([
        request("a.rs", "allow", "director"),
        request("b.rs", "ask", "director"),
        request("c.rs", "refuse", "code"),
    ]));
    let expected = "tool request_files a.rs b.rs: a.rs allowed by director: since yes; \
                    b.rs ASKS THE OPERATOR by director: since yes; c.rs refused by code: since yes  (1.5s)";
    assert!(shown.contains(expected), "{shown}");
    assert!(answered(json!([])).contains("tool request_files a.rs b.rs: nothing new"));
    let new = answered(json!([request("new.rs", "allow", "code")]));
    assert!(new.contains(": new.rs is new and on the list now  (1.5s)"), "{new}");
}

/// The one question to the Director about a failed repair has a name and a price of its
/// own. A call of the running Director has neither.
#[test]
fn the_question_to_the_director_about_a_repair_has_its_cost_on_its_line() {
    let call = |second, number, tool: &str, model: &str| {
        let body = json!({ "model": model, "tools": [{ "name": tool }] });
        let usage = json!({ "input_tokens": 100_000, "output_tokens": 10_000,
                            "cache_creation_input_tokens": 20_000, "cache_read_input_tokens": 1_000_000 });
        [
            line(
                second,
                "call",
                None,
                0,
                json!({ "event": "request", "call": number, "body": body }),
            ),
            line(
                second,
                "call",
                None,
                0,
                json!({ "event": "reply", "call": number, "status": 200, "latency_ms": 1500,
                        "stop_reason": "tool_use", "outcome": "ok", "error": null,
                        "body": { "model": model, "usage": usage } }),
            ),
        ]
    };
    let lines = [
        call(1, 1, "direct_repair", "claude-opus-4-7"),
        call(2, 2, "direct", "claude-opus-4-7"),
        call(3, 3, "direct_repair", "nobody"),
    ]
    .concat();
    let shown = render(&entries(&lines), false, utc());
    let lines: Vec<&str> = shown.lines().collect();
    let price = telemetry::digest::cost::format_dollars(telemetry::digest::cost::cost_micros(
        "claude-opus-4-7",
        100_000,
        10_000,
        20_000,
        1_000_000,
    ));
    assert!(
        lines[0].ends_with(&format!(
            "call claude-opus-4-7 direct_repair: ok, tool_use  (in 100000 +1020000 cached out 10000 tokens, 1.5s, {price})"
        )),
        "{shown}"
    );
    assert!(
        lines[1].contains("call claude-opus-4-7: ok") && !lines[1].contains('$'),
        "{shown}"
    );
    assert!(lines[2].ends_with("1.5s, no price known)"), "{shown}");
}

#[test]
fn the_stages_that_change_the_answers_of_the_director_show_them() {
    let audit = json!({ "verdict": "BLOCKED by 1 finding", "directions": [
        { "number": 1, "decided": "one more repair", "cause": "it writes\nwhere it stands",
          "guidance": "Keep the list.", "work": "wk-second" },
        { "number": 2, "decided": "no repair", "cause": "the plan", "question": "May it?",
          "changes": [{ "item": 2, "text": "It may\nwrite" }, { "item": 7, "text": "No" }], "proof": "finding 1" },
    ] });
    let ended = |stage: &str| {
        let data = json!({ "event": "output", "stage": stage, "outcome": "ok", "error": null,
                           "output": { "audit": audit } });
        render(&entries(&[line(1, "stage", None, 0, data)]), false, utc())
    };
    let under = "          answer 1: one more repair, by the Work wk-second\n          \
                 \x20 cause: it writes where it stands\n          \x20 guidance: Keep the list.\n          \
                 answer 2: no repair\n          \x20 cause: the plan\n          \x20 question: May it?\n          \
                 \x20 new text of [2]: It may write\n          \x20 new text of [7]: No\n          \
                 \x20 proof: finding 1\n";
    for stage in ["direct-repair", "order-repair"] {
        let shown = ended(stage);
        assert!(shown.ends_with(under), "{shown}");
        assert!(
            shown.contains(&format!("stage {stage} ok: BLOCKED by 1 finding")),
            "{shown}"
        );
    }
    assert!(!ended("audit").contains("answer 1"));
}

#[test]
fn a_change_to_the_plan_stands_under_its_stage() {
    let amendment = json!({ "number": 2, "state": "void: the branch\nhas changed", "by": "the Director",
                            "changes": [{ "item": 3, "was": "a\nb", "now": "c" }], "proof": "finding 1",
                            "checks": ["sonnet: the plan keeps its promises"] });
    let ended = |output: Value| {
        let data =
            json!({ "event": "output", "stage": "amend-plan", "outcome": "ok", "error": null, "output": output });
        render(&entries(&[line(1, "stage", None, 0, data)]), false, utc())
    };
    let shown = ended(json!({ "amendment": amendment }));
    let under = "          change 2 by the Director: void: the branch has changed\n          \x20 [3] was: a b\n          \
                 \x20 [3] now: c\n          \x20 proof: finding 1\n          \x20 sonnet: the plan keeps its promises\n";
    assert!(shown.ends_with(under), "{shown}");
    assert_eq!(
        ended(json!({})).lines().count(),
        shown.lines().count() - 5,
        "one that was dropped"
    );
}
