#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::signature::{self, has_thinking, redacted, sign, thinking};
use super::*;

const LIMITS: ResultLimits = ResultLimits {
    max_result_chars: 1_000,
    max_round_chars: 1_500,
};
const FIRST: &str = "the brief";

fn say(text: &str) -> MessageContent {
    MessageContent::Text { text: text.to_string() }
}

fn ask(id: &str) -> MessageContent {
    MessageContent::ToolUse {
        id: id.to_string(),
        name: format!("tool-{id}"),
        input: json!({"path": id}),
    }
}

fn reply(content: Vec<MessageContent>, stop_reason: StopReason) -> Reply {
    Reply::new(Turn { content, stop_reason })
}

/// A round of one tool with this result.
fn round(conversation: &mut Conversation, id: &str, result: &str) {
    let reply = reply(vec![ask(id)], StopReason::ToolUse);
    conversation.add_round(reply, vec![ResultText::plain(result)], LIMITS);
}

/// `count` rounds. A conversation then has twice as many messages and one more.
fn rounds(count: usize) -> Conversation {
    let mut conversation = Conversation::new(FIRST);
    for i in 0..count {
        round(&mut conversation, &format!("r{i}"), &format!("result {i}"));
    }
    conversation
}

fn results(message: &Message) -> Vec<(&str, &str, bool)> {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            MessageContent::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Some((tool_use_id.as_str(), content.as_str(), *is_error)),
            _ => None,
        })
        .collect()
}

fn texts(message: &Message) -> Vec<&str> {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            MessageContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// What the API asks of the messages of a conversation.
fn check(messages: &[Message]) {
    assert!(matches!(messages[0].role, MessageRole::User));
    assert!(results(&messages[0]).is_empty(), "a result without a request");
    for (at, message) in messages.iter().enumerate() {
        assert!(!message.content.is_empty(), "message {at} is empty");
        assert!(
            texts(message).iter().all(|t| !t.trim().is_empty()),
            "blank text in {at}"
        );
        let is_user = matches!(message.role, MessageRole::User);
        assert_eq!(is_user, at % 2 == 0, "two messages in a row have the same role at {at}");
        let after_results = message
            .content
            .iter()
            .skip_while(|block| matches!(block, MessageContent::ToolResult { .. }));
        assert_eq!(
            after_results
                .filter(|b| matches!(b, MessageContent::ToolResult { .. }))
                .count(),
            0,
            "text before a result in {at}"
        );
        if is_user {
            continue;
        }
        let asked: Vec<&str> = message
            .content
            .iter()
            .filter_map(|block| match block {
                MessageContent::ToolUse { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let next = messages.get(at + 1).map(results).unwrap_or_default();
        let answered: Vec<&str> = next.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(asked, answered, "requests of {at} and the results after it");
    }
}

/// A small generator, so that a failure can be repeated by its seed.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

#[test]
fn conversation_is_always_valid_in_1000_random_ones() {
    let (mut dropped, mut left_nothing, mut summarized, mut failed) = (0, 0, 0, 0);
    let mut lost_thinking = 0;
    for seed in 1..=1_000u64 {
        let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
        let mut conversation = Conversation::new(FIRST);
        let mut summary = None;
        for step in 0..40 {
            let blocks = (0..random.below(5))
                .map(|i| match random.below(8) {
                    0 => say("some text"),
                    1 => say(" \n"),
                    2 => MessageContent::Other(json!({"type": "later", "n": i})),
                    3 => thinking("hm"),
                    4 => redacted(),
                    _ => ask(&format!("{step}-{i}")),
                })
                .collect();
            let stop = match random.below(5) {
                0 => StopReason::MaxTokens,
                1 => StopReason::ContextFull,
                2 => StopReason::EndTurn,
                _ => StopReason::ToolUse,
            };
            let mut turn = Turn {
                content: blocks,
                stop_reason: stop,
            };
            signature::check(conversation.messages());
            sign(&mut turn, conversation.messages());
            let reply = Reply::new(turn);
            dropped += usize::from(reply.dropped_request().is_some());
            left_nothing += usize::from(reply.is_empty());
            let results = reply
                .requests()
                .map(|_| {
                    let text = "\u{e9}".repeat(random.below(2_000) as usize);
                    if random.below(2) == 0 {
                        ResultText::plain(text)
                    } else {
                        ResultText::error(text)
                    }
                })
                .collect::<Vec<_>>();
            let needs_text = results.is_empty();
            conversation.add_round(reply, results, LIMITS);
            check(conversation.messages());

            // The text comes before or after the summary, so that one also has
            // to work while the conversation ends in a reply.
            let text_first = random.below(2) == 0;
            for is_text in [text_first, !text_first] {
                if is_text {
                    if needs_text || random.below(3) == 0 {
                        conversation.add_text("a note");
                    }
                } else if random.below(4) == 0
                    && let Some(older) = conversation.older()
                {
                    lost_thinking += usize::from(has_thinking(&older.conversation.messages[older.end..]));
                    if random.below(3) == 0 {
                        failed += 1;
                        older.summary_failed();
                    } else {
                        summarized += 1;
                        let text = format!("recap {step}");
                        older.replace(&text);
                        summary = Some(text);
                    }
                    assert!(!has_thinking(conversation.messages()));
                }
                check(conversation.messages());
            }
            let first = texts(&conversation.messages()[0]);
            assert_eq!(first[0], FIRST);
            let recaps: Vec<&&str> = first.iter().filter(|t| t.contains("recap")).collect();
            assert_eq!(recaps.len(), usize::from(summary.is_some()), "{first:?}");
            assert!(summary.iter().all(|s| recaps[0].ends_with(s)), "{first:?}");
        }
    }
    // Each kind of step has to happen, or the test checks nothing.
    let counts = [dropped, left_nothing, summarized, failed, lost_thinking];
    assert!(counts.iter().all(|&n| n > 500), "{counts:?}");
}

#[test]
fn conversation_drops_only_the_unfinished_request_of_a_cut_off_reply() {
    for stop in [StopReason::MaxTokens, StopReason::ContextFull] {
        let cut_off = reply(vec![say("I start"), ask("a"), ask("b")], stop);
        assert_eq!(cut_off.dropped_request(), Some("tool-b"));
        assert_eq!(cut_off.stop_reason(), stop);
        assert_eq!(
            cut_off.requests().collect::<Vec<_>>(),
            [("tool-a", &json!({"path": "a"}))]
        );
    }
    // A later block means that the request before it is complete.
    let in_text = reply(vec![ask("a"), say(" ")], StopReason::MaxTokens);
    assert_eq!((in_text.dropped_request(), in_text.requests().count()), (None, 1));
    let whole = reply(vec![ask("a"), ask("b")], StopReason::ToolUse);
    assert_eq!((whole.dropped_request(), whole.requests().count()), (None, 2));
}

#[test]
fn conversation_gets_no_message_from_a_reply_with_nothing_left() {
    for content in [vec![], vec![say("")], vec![say(" \n"), ask("a")]] {
        let mut conversation = rounds(1);
        let empty = reply(content, StopReason::MaxTokens);
        assert!(empty.is_empty());
        conversation.add_round(empty, vec![], LIMITS);
        conversation.add_text("try smaller steps");
        assert_eq!(conversation.messages().len(), 3);
        let last = &conversation.messages()[2];
        assert_eq!(results(last), [("r0", "result 0", false)]);
        assert_eq!(texts(last), ["try smaller steps"]);
    }
}

#[test]
fn a_reply_with_only_thinking_adds_no_message() {
    for (content, stop) in [
        (vec![thinking("hm")], StopReason::MaxTokens),
        (vec![thinking("hm")], StopReason::EndTurn),
        (vec![thinking("hm"), redacted()], StopReason::ContextFull),
        (vec![thinking("hm"), ask("a")], StopReason::MaxTokens),
        (vec![thinking("hm"), redacted(), ask("a")], StopReason::ContextFull),
    ] {
        let mut conversation = rounds(1);
        conversation.add_round(reply(content, stop), vec![], LIMITS);
        conversation.add_text("try smaller steps");
        assert_eq!(conversation.messages().len(), 3);
        assert!(!has_thinking(conversation.messages()));
        let last = &conversation.messages()[2];
        assert_eq!(results(last), [("r0", "result 0", false)]);
        assert_eq!(texts(last), ["try smaller steps"]);
    }
}

#[test]
fn a_reply_loses_thinking_only_at_its_end_and_after_blank_text() {
    let (first, second) = (thinking("one"), thinking("two"));
    for (content, left) in [
        (
            vec![first.clone(), second.clone(), ask("a")],
            vec![first.clone(), second.clone(), ask("a")],
        ),
        (
            vec![first.clone(), say("I start"), second.clone()],
            vec![first.clone(), say("I start")],
        ),
        (vec![say(" \n"), first.clone(), ask("a")], vec![ask("a")]),
        (
            vec![first.clone(), say(""), second, say("x"), redacted(), ask("a")],
            vec![first, say("x"), ask("a")],
        ),
    ] {
        let mut conversation = Conversation::new(FIRST);
        let results = vec![ResultText::plain("ok"); usize::from(left.contains(&ask("a")))];
        conversation.add_round(reply(content, StopReason::ToolUse), results, LIMITS);
        assert_eq!(conversation.messages()[1].content, left);
    }
}

#[test]
fn thinking_after_input_that_is_no_object_is_dropped() {
    let broken = MessageContent::ToolUse {
        id: "a".to_string(),
        name: "tool-a".to_string(),
        input: json!("{\"path\": "),
    };
    let (first, second) = (thinking("one"), thinking("two"));
    let mut conversation = Conversation::new(FIRST);
    let content = vec![first.clone(), broken.clone(), second, redacted(), ask("b")];
    let results = vec![ResultText::plain("no"), ResultText::plain("ok")];
    conversation.add_round(reply(content, StopReason::ToolUse), results, LIMITS);
    assert_eq!(conversation.messages()[1].content, [first, broken, ask("b")]);
}

/// Rounds with thinking in every reply, also in the newest ones.
fn rounds_with_thinking(count: usize) -> Conversation {
    let mut conversation = Conversation::new(FIRST);
    for i in 0..count {
        let id = format!("r{i}");
        let mut turn = Turn {
            content: vec![thinking("a plan"), redacted(), say("I look"), ask(&id)],
            stop_reason: StopReason::ToolUse,
        };
        sign(&mut turn, conversation.messages());
        conversation.add_round(Reply::new(turn), vec![ResultText::plain("x".repeat(300))], LIMITS);
    }
    signature::check(conversation.messages());
    conversation
}

#[test]
fn a_shortened_conversation_has_no_thinking() {
    let ways: [(fn(Older<'_>), usize); 3] = [
        (|older| older.replace("the recap"), 7),
        (|older| older.replace(" "), 13),
        (|older| older.summary_failed(), 13),
    ];
    for (shorten, messages) in ways {
        let mut conversation = rounds_with_thinking(6);
        assert!(has_thinking(&conversation.messages()[7..]), "in what stays");
        shorten(conversation.older().unwrap());
        assert!(!has_thinking(conversation.messages()));
        assert_eq!(conversation.messages().len(), messages);
        // Every request still has its result, and no message is empty.
        check(conversation.messages());
        // Nothing else of the newest messages is gone.
        for (at, message) in conversation.messages().iter().rev().take(6).rev().enumerate() {
            let id = format!("r{}", 3 + at / 2);
            if at % 2 == 0 {
                assert_eq!(message.content, [say("I look"), ask(&id)]);
            } else {
                assert_eq!(results(message), [(id.as_str(), "x".repeat(300).as_str(), false)]);
            }
        }
    }
}

#[test]
fn the_text_for_a_summary_has_no_thinking() {
    let mut conversation = rounds_with_thinking(6);
    let text = conversation.older().unwrap().text();
    for absent in ["signature", "thinking", "a plan"] {
        assert!(!text.contains(absent), "{absent}: {text}");
    }
    assert!(
        text.contains("--- assistant ---\nI look\n[tool call: tool-r0"),
        "{text}"
    );
}

#[test]
fn conversation_keeps_blocks_that_it_does_not_know() {
    let block = MessageContent::Other(json!({"type": "later", "n": 1}));
    let mut conversation = Conversation::new(FIRST);
    conversation.add_round(
        reply(vec![block.clone(), say("x")], StopReason::EndTurn),
        vec![],
        LIMITS,
    );
    assert_eq!(conversation.messages()[1].content, [block, say("x")]);
}

#[test]
fn conversation_text_follows_the_results_or_starts_a_message_after_a_reply() {
    let mut conversation = rounds(1);
    conversation.add_text(" \n");
    conversation.add_text("10 rounds are left");
    assert_eq!(texts(&conversation.messages()[2]), ["10 rounds are left"]);

    conversation.add_round(reply(vec![say("done?")], StopReason::EndTurn), vec![], LIMITS);
    conversation.add_text("use a tool to end");
    assert_eq!(conversation.messages().len(), 5);
    check(conversation.messages());
}

#[test]
fn conversation_request_without_a_result_gets_one_that_says_so() {
    let mut conversation = Conversation::new(FIRST);
    let two = reply(vec![ask("a"), ask("b")], StopReason::ToolUse);
    conversation.add_round(two, vec![ResultText::error("no such file")], LIMITS);
    assert_eq!(
        results(&conversation.messages()[2]),
        [("a", "no such file", true), ("b", NOT_RUN, true)]
    );
}

fn result_lengths(sizes: &[usize]) -> Vec<Option<usize>> {
    let mut conversation = Conversation::new(FIRST);
    let asked = sizes.iter().enumerate().map(|(i, _)| ask(&i.to_string())).collect();
    let returned = sizes.iter().map(|&n| ResultText::plain("\u{e9}".repeat(n))).collect();
    conversation.add_round(reply(asked, StopReason::ToolUse), returned, LIMITS);
    results(&conversation.messages()[2])
        .iter()
        .map(|(_, text, _)| {
            text.contains("are missing here")
                .then(|| text.chars().filter(|c| *c == '\u{e9}').count())
        })
        .collect()
}

/// `None` is a whole result, else the characters that are left.
#[test]
fn conversation_limits_one_result_and_all_of_a_round() {
    assert_eq!(result_lengths(&[1_000]), [None]);
    assert_eq!(result_lengths(&[1_001]), [Some(1_000)]);
    assert_eq!(result_lengths(&[600, 900]), [None, None]);
    assert_eq!(result_lengths(&[600, 901]), [None, Some(900)]);
    // A huge result counts with what the first limit leaves of it.
    assert_eq!(result_lengths(&[500, 9_000]), [None, Some(1_000)]);
}

#[test]
fn conversation_is_summarized_from_six_older_messages_on() {
    // 1 first message, 4 older ones, 6 that stay.
    assert!(rounds(5).older().is_none());
    let mut conversation = rounds(6);
    let newest = format!("{:?}", &conversation.messages()[7..]);
    conversation.older().unwrap().replace("the recap");
    assert_eq!(conversation.messages().len(), 7);
    assert_eq!(format!("{:?}", &conversation.messages()[1..]), newest);
    let first = texts(&conversation.messages()[0]);
    assert_eq!((first.len(), first[0]), (2, FIRST));
    assert!(first[1].ends_with("the recap"));
    assert!(conversation.older().is_none(), "too few to summarize again");
}

#[test]
fn conversation_that_ends_in_a_reply_keeps_seven_messages() {
    // The sixth from the end is a result, so its request stays too.
    let mut conversation = rounds(6);
    conversation.add_round(reply(vec![say("done?")], StopReason::EndTurn), vec![], LIMITS);
    conversation.older().unwrap().replace("the recap");
    assert_eq!(conversation.messages().len(), 1 + 7);
    conversation.add_text("go on");
    check(conversation.messages());
}

#[test]
fn conversation_summary_reads_the_task_the_older_messages_and_the_summary_before() {
    let mut conversation = Conversation::new(FIRST);
    let limits = ResultLimits {
        max_result_chars: 50_000,
        max_round_chars: 50_000,
    };
    let big = format!("HEAD{}TAIL", "y".repeat(9_992));
    let asked = reply(vec![say("I look"), ask("big")], StopReason::ToolUse);
    conversation.add_round(asked, vec![ResultText::error(big)], limits);
    for i in 0..5 {
        round(&mut conversation, &format!("r{i}"), &format!("result {i}"));
    }
    let older = conversation.older().unwrap();
    let text = older.text();
    assert!(
        text.contains("--- task ---\nthe brief\n--- assistant ---\nI look\n"),
        "{text}"
    );
    assert!(text.contains(r#"[tool call: tool-big args={"path":"big"}]"#), "{text}");
    assert!(text.contains("--- user ---\n[tool error] HEAD"), "{text}");
    assert!(text.contains("6000 of 10000 characters are missing"), "{text}");
    assert!(
        text.contains("TAIL\n") && text.contains("[tool result] result 1"),
        "{text}"
    );
    assert!(!text.contains("result 2"), "a message that stays: {text}");
    assert!(!text.contains("earlier summary"), "{text}");
    older.replace("recap one");

    for i in 0..3 {
        round(&mut conversation, &format!("s{i}"), "ok");
    }
    let older = conversation.older().unwrap();
    assert!(
        older.text().contains("--- earlier summary ---\n[Context compacted"),
        "{}",
        older.text()
    );
    assert!(
        older.text().contains("recap one\n--- assistant ---"),
        "{}",
        older.text()
    );
    older.replace("recap two");
    let first = texts(&conversation.messages()[0]);
    assert_eq!(first.len(), 2);
    assert!(first[1].ends_with("recap two") && !first[1].contains("recap one"));
}

#[test]
fn conversation_failed_summary_removes_long_old_results_and_waits() {
    // Nothing at all counts as a failed summary too.
    for blank in [false, true] {
        let mut conversation = Conversation::new(FIRST);
        let sizes = [200, 201, 300, 300, 300, 300];
        for (i, size) in sizes.iter().enumerate() {
            round(&mut conversation, &format!("r{i}"), &"x".repeat(*size));
        }
        let older = conversation.older().unwrap();
        if blank {
            older.replace(" \n")
        } else {
            older.summary_failed()
        }

        let left: Vec<usize> = conversation
            .messages()
            .iter()
            .flat_map(results)
            .map(|r| r.1.len())
            .collect();
        let removed = REMOVED_RESULT.len();
        assert_eq!(left, [200, removed, removed, 300, 300, 300]);
        assert_eq!(texts(&conversation.messages()[0]), [FIRST]);
        check(conversation.messages());

        for i in 0..3 {
            assert!(conversation.older().is_none(), "asked again after {i} rounds");
            round(&mut conversation, &format!("s{i}"), "ok");
        }
        assert!(conversation.older().is_some());
    }
}

#[test]
fn conversation_summary_prompt_can_be_told_apart_in_the_trace() {
    // The acceptance criteria of the plan search the trace for these words.
    assert!(SUMMARY_PROMPT.contains("context compactor"));
}
