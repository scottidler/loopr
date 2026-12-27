use super::*;

/// The lines are recorded ones of Codex 0.177.4, shortened. That of the token count is
/// made from the fields that the harness of operator step 5 read.
#[test]
fn the_events_of_codex_are_read() {
    let tokens = |input, cached_input, output| {
        Event::Used(TokenCount {
            input,
            cached_input,
            output,
        })
    };
    for (line, expected) in [
        (
            r#"{"type":"thread.started","thread_id":"01a2b5a8"}"#,
            Event::Began("01a2b5a8".to_string()),
        ),
        (r#"{"type":"turn.started"}"#, Event::Other),
        (
            r#"{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"ls","exit_code":null}}"#,
            Event::Other,
        ),
        (
            r#"{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"ls","exit_code":2}}"#,
            Event::Ran {
                command: "ls".to_string(),
                exit: Some(2),
            },
        ),
        (
            r#"{"type":"item.completed","item":{"id":"item_16","type":"agent_message","text":"{\n}"}}"#,
            Event::Said("{\n}".to_string()),
        ),
        (
            r#"{"type":"turn.completed","usage":{"input_tokens":209496,"cached_input_tokens":182698,"cache_write_input_tokens":0,"output_tokens":8681,"reasoning_output_tokens":3233}}"#,
            tokens(209_496, 182_698, 8681),
        ),
        (
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":7,"cached_input_tokens":5,"output_tokens":3}}}}"#,
            tokens(7, 5, 3),
        ),
        (
            r#"{"type":"turn.failed","error":{"message":"usage limit\nreached"}}"#,
            Event::Failed("usage limit\\nreached".to_string()),
        ),
        (r#"{"type":"loopr.ended","exit":124}"#, Event::Ended(124)),
        (r#"{"type":"loopr.no-socat"}"#, Event::NoSocat),
    ] {
        assert_eq!(read(line), expected, "{line}");
    }
}

#[test]
fn what_is_no_event_is_kept_short_and_what_is_broken_says_nothing() {
    for line in [
        "",
        "  ",
        "{}",
        r#"{"type":"thread.started"}"#,
        r#"{"type":"item.completed","item":7}"#,
    ] {
        assert_eq!(read(line), Event::Other, "{line}");
    }
    for line in ["socat[168] E read(6)", "[1]", r#"{"type":"turn"#] {
        assert_eq!(read(line), Event::Noise(line.to_string()));
    }
    let Event::Noise(short) = read(&"x".repeat(9000)) else {
        panic!("no noise")
    };
    assert_eq!(short.len(), 500);
}
