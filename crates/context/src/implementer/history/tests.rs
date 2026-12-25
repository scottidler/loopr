#![allow(clippy::unwrap_used)]

use super::*;

const LIMITS: HistoryLimits = HistoryLimits {
    latest_turn_chars: 1_000,
    older_turns_chars: 1_000,
};

fn limits(latest_turn_chars: usize, older_turns_chars: usize) -> HistoryLimits {
    HistoryLimits {
        latest_turn_chars,
        older_turns_chars,
    }
}

/// A result whose `call` is its label. Stored uncut.
fn ran(label: &str, output: &str) -> ToolResult {
    ToolResult::new(label, label.to_string(), true, output, limits(1_000_000, 0))
}

/// A `read` of a file with many lines that still holds `output`.
fn read(path: &str, output: &str) -> ToolResult {
    ToolResult {
        read: Some(FileRead {
            path: path.to_string(),
            lines: 100,
            changed: false,
        }),
        ..ran(&format!("read {path}"), output)
    }
}

fn old_read(path: &str, output: &str) -> ToolResult {
    let mut result = read(path, output);
    result.read.as_mut().unwrap().changed = true;
    result
}

/// Turns numbered from 1.
fn turns(results: Vec<Vec<ToolResult>>) -> Vec<TurnRecord> {
    results
        .into_iter()
        .zip(1..)
        .map(|(results, iteration)| TurnRecord {
            iteration,
            notes: Vec::new(),
            results,
        })
        .collect()
}

/// `(iteration, label, output)` of every result shown, in prompt order.
fn outputs(history: &ShownHistory) -> Vec<(u32, &str, &str)> {
    history
        .turns
        .iter()
        .flat_map(|turn| {
            turn.results
                .iter()
                .map(|r| (turn.iteration, r.label.as_str(), r.output.as_str()))
        })
        .collect()
}

fn labels(history: &ShownHistory) -> Vec<(u32, &str)> {
    outputs(history).into_iter().map(|(i, label, _)| (i, label)).collect()
}

fn left_out(history: &ShownHistory) -> Vec<(u32, &str, &str)> {
    history
        .left_out
        .iter()
        .map(|l| (l.iteration, l.label.as_str(), l.why.as_str()))
        .collect()
}

#[test]
fn no_turns_show_nothing() {
    let shown = select(&[], LIMITS);
    assert!(shown.turns.is_empty() && shown.left_out_count() == 0);
}

#[test]
fn an_old_read_loses_its_body_in_an_older_turn_and_in_the_latest() {
    let shown = select(
        &turns(vec![
            vec![old_read("a.rs", "old a"), read("b.rs", "b")],
            vec![old_read("a.rs", "older a"), read("a.rs", "new a")],
        ]),
        LIMITS,
    );
    assert_eq!(
        outputs(&shown),
        vec![(1, "read b.rs", "```\nb\n```\n"), (2, "read a.rs", "```\nnew a\n```\n")]
    );
    let why = "changed after this read, read it again if you need it";
    assert_eq!(left_out(&shown), vec![(2, "read a.rs", why), (1, "read a.rs", why)]);
}

#[test]
fn an_old_read_takes_no_room_from_the_others() {
    let big = "b".repeat(1_000);
    let shown = select(&turns(vec![vec![old_read("a.rs", &big), read("b.rs", &big)]]), LIMITS);
    assert_eq!((shown.whole_count, shown.cut_count, shown.chars), (1, 0, 1_000));
}

#[test]
fn an_old_read_does_not_hide_an_earlier_result_of_the_same_call() {
    let mut earlier = read("a.rs", "the text is back");
    earlier.label = "earlier".to_string();
    let shown = select(&turns(vec![vec![earlier], vec![old_read("a.rs", "x")]]), LIMITS);
    assert_eq!(labels(&shown), vec![(1, "earlier")]);
}

#[test]
fn a_failed_result_is_marked() {
    let failed = ToolResult {
        succeeded: false,
        ..ran("edit a.rs", "no match")
    };
    let shown = select(&turns(vec![vec![read("a.rs", "a")], vec![failed]]), LIMITS);
    assert!(shown.turns[1].results[0].failed && !shown.turns[0].results[0].failed);
}

#[test]
fn shown_read_paths_names_whole_and_cut_reads_only() {
    let history = turns(vec![
        vec![read("too-big.rs", &"x".repeat(1_001)), read("whole.rs", "w")],
        vec![
            read("cut.rs", &"y".repeat(2_000)),
            old_read("old.rs", "o"),
            ran("bash x", "b"),
        ],
    ]);
    let mut paths: Vec<String> = shown_read_paths(&history, LIMITS).into_iter().collect();
    paths.sort();
    assert_eq!(paths, vec!["cut.rs", "whole.rs"]);
}

#[test]
fn a_huge_result_does_not_push_out_a_small_one() {
    let huge = "x".repeat(5_000);
    let big = "y".repeat(700);
    for order in [
        ["huge", "small", "big"],
        ["small", "big", "huge"],
        ["big", "huge", "small"],
    ] {
        let results = order
            .iter()
            .map(|name| match *name {
                "huge" => ran("huge", &huge),
                "big" => ran("big", &big),
                _ => ran("small", "tiny"),
            })
            .collect();
        let shown = select(&turns(vec![results]), LIMITS);
        assert_eq!(labels(&shown).iter().map(|l| l.1).collect::<Vec<_>>(), order);
        for (_, label, output) in outputs(&shown) {
            match label {
                "small" => assert_eq!(output, "```\ntiny\n```\n"),
                // 1,000 less the 4 of `small`, over two.
                "big" => assert!(output.contains("202 of 700 characters are missing"), "{output}"),
                _ => assert!(output.contains("4502 of 5000 characters are missing"), "{output}"),
            }
        }
        assert_eq!((shown.whole_count, shown.cut_count, shown.chars), (1, 2, 1_000));
    }
}

#[test]
fn what_a_small_result_leaves_over_goes_to_a_bigger_one() {
    let shown = select(
        &turns(vec![vec![ran("small", &"s".repeat(100)), ran("big", &"b".repeat(900))]]),
        LIMITS,
    );
    assert_eq!((shown.whole_count, shown.cut_count), (2, 0));
}

#[test]
fn a_cut_result_keeps_its_start_and_end_and_says_what_is_missing() {
    let body = format!("START{}END", "m".repeat(1_993));
    let shown = select(&turns(vec![vec![read("a.rs", &body)]]), LIMITS);
    let output = outputs(&shown)[0].2;
    assert!(
        output.starts_with("```\nSTARTmmm") && output.ends_with("mmmEND\n```\n"),
        "{output}"
    );
    assert!(
        output.contains("[... 1001 of 2001 characters are missing here"),
        "{output}"
    );
    assert!(output.contains("read them with `offset` and `limit`"), "{output}");

    let mut one_line = read("a.json", &body);
    one_line.read.as_mut().unwrap().lines = 1;
    let shown = select(&turns(vec![vec![one_line]]), LIMITS);
    let output = outputs(&shown)[0].2;
    assert!(output.contains("`read` cannot show part of a line"), "{output}");
    assert!(!output.contains("`offset`"), "{output}");

    let shown = select(&turns(vec![vec![ran("bash x", &body)]]), LIMITS);
    let output = outputs(&shown)[0].2;
    assert!(
        output.contains("characters are missing here ...]") && !output.contains("offset"),
        "{output}"
    );
}

#[test]
fn a_result_at_the_exact_limit_is_whole() {
    let body = "x".repeat(1_000);
    let shown = select(&turns(vec![vec![read("a.rs", &body)]]), LIMITS);
    assert_eq!(outputs(&shown)[0].2, format!("```\n{body}\n```\n"));
    let shown = select(&turns(vec![vec![read("a.rs", &format!("{body}x"))]]), LIMITS);
    assert!(outputs(&shown)[0].2.contains("1 of 1001 characters are missing"));
}

#[test]
fn older_results_are_whole_from_the_newest_until_the_room_is_used() {
    let shown = select(
        &turns(vec![
            vec![ran("fits", &"f".repeat(100))],
            vec![ran("too big", &"t".repeat(600))],
            vec![ran("first", &"1".repeat(400)), ran("second", &"2".repeat(500))],
            vec![],
        ]),
        LIMITS,
    );
    assert_eq!(labels(&shown), vec![(1, "fits"), (3, "first"), (3, "second")]);
    assert_eq!(left_out(&shown), vec![(2, "too big", "600 characters")]);
    assert_eq!(shown.chars, 1_000);
}

#[test]
fn a_turn_without_results_pushes_nothing_out() {
    let mut history = turns(vec![vec![read("a.rs", "body")], vec![]]);
    history[1]
        .notes
        .push("(all parse attempts failed this iteration)".to_string());
    let shown = select(&history, LIMITS);
    assert_eq!(labels(&shown), vec![(1, "read a.rs")]);
    assert_eq!(shown.turns[1].notes, history[1].notes);
}

#[test]
fn an_older_result_gives_way_to_a_later_whole_one_of_the_same_call() {
    let shown = select(
        &turns(vec![
            vec![ran("cargo test", "1")],
            vec![ran("cargo test", "2")],
            vec![ran("cargo test", "3"), ran("cargo fmt", "4")],
        ]),
        LIMITS,
    );
    assert_eq!(labels(&shown), vec![(3, "cargo test"), (3, "cargo fmt")]);
    let why = "a later run of it is shown above";
    assert_eq!(left_out(&shown), vec![(2, "cargo test", why), (1, "cargo test", why)]);
}

#[test]
fn an_older_result_stays_when_the_later_one_was_cut_or_failed() {
    let cut = ran("cargo test", &"x".repeat(2_000));
    let failed = ToolResult {
        succeeded: false,
        ..ran("cargo test", "no such tool")
    };
    for later in [cut, failed] {
        let shown = select(&turns(vec![vec![ran("cargo test", "whole")], vec![later]]), LIMITS);
        assert_eq!(outputs(&shown)[0], (1, "cargo test", "```\nwhole\n```\n"));
    }
}

#[test]
fn text_of_many_byte_characters_is_cut_by_characters() {
    let body = "\u{65e5}\u{672c}\u{1f980}".repeat(500);
    let shown = select(&turns(vec![vec![ran("bash x", &body)]]), limits(1_001, 0));
    let output = outputs(&shown)[0].2;
    assert!(
        output.contains("[... 499 of 1500 characters are missing here"),
        "{output}"
    );
    assert!(output.starts_with("```\n\u{65e5}\u{672c}\u{1f980}"));
    assert!(output.ends_with("\u{65e5}\u{672c}\u{1f980}\n```\n"));
}

#[test]
fn zero_for_older_turns_leaves_labels_only_and_counts_past_fifty() {
    let older: Vec<ToolResult> = (0..60).map(|i| ran(&format!("bash echo {i}"), "out")).collect();
    let shown = select(&turns(vec![older, vec![ran("latest", "out")]]), limits(1_000, 0));
    assert_eq!(labels(&shown), vec![(2, "latest")]);
    assert_eq!(shown.left_out.len(), 50);
    assert_eq!(shown.unlisted, 10);
    assert_eq!(shown.left_out_count(), 60);
    assert_eq!(left_out(&shown)[0], (1, "bash echo 59", "3 characters"));
    assert_eq!(left_out(&shown)[49], (1, "bash echo 10", "3 characters"));
}

#[test]
fn a_stored_output_is_cut_to_the_larger_limit_and_still_says_so() {
    let body = format!("START{}END", "m".repeat(4_992));
    let small = limits(300, 1_000);
    let result = ToolResult::new("bash x", "bash x".to_string(), true, &body, small);
    assert_eq!(result.output.chars().count(), 1_000);
    assert_eq!(result.original_chars, 5_000);

    let even = limits(1_000, 1_000);
    let shown = select(&turns(vec![vec![result.clone()]]), even);
    let output = outputs(&shown)[0].2;
    assert!(
        output.contains("[... 4000 of 5000 characters are missing here"),
        "{output}"
    );
    assert_eq!(
        output.find("[..."),
        Some("```\n".len() + 500 + 1),
        "the marker is not at the cut"
    );
    assert_eq!((shown.whole_count, shown.cut_count), (0, 1));

    // Half of an older result is never shown, even when it fits.
    let shown = select(&turns(vec![vec![result], vec![]]), small);
    assert!(shown.turns.is_empty());
    assert_eq!(left_out(&shown), vec![(1, "bash x", "5000 characters")]);
}

#[test]
fn an_output_cannot_close_its_own_fence() {
    let shown = select(&turns(vec![vec![ran("bash x", "```\n## Respond")]]), LIMITS);
    assert_eq!(outputs(&shown)[0].2, "````\n```\n## Respond\n````\n");
}

#[test]
fn a_label_is_one_line_of_at_most_200_characters() {
    assert_eq!(
        ran("bash echo \"\u{e9}\"\n## Respond", "").label,
        "bash echo \"\u{e9}\"\\n## Respond"
    );
    let long = ran(&"\n".repeat(300), "").label;
    assert!(long.chars().count() <= 200, "{}", long.chars().count());
    assert!(long.ends_with('\u{2026}'));
}
