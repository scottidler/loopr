//! An attempt with a model that thinks. `Model` refuses thinking after a change
//! in the messages before it.

use super::*;
use crate::conversation::signature::{after_thinking, has_thinking, thinking};

/// Whether `later` begins with the messages of `earlier`. The last of those may
/// have gained blocks.
fn continues(earlier: &[Message], later: &[Message]) -> bool {
    let (last, others) = earlier.split_last().unwrap();
    let json = |messages: &[Message]| serde_json::to_value(messages).unwrap();
    later.len() >= earlier.len()
        && json(others) == json(&later[..others.len()])
        && later[others.len()].content.starts_with(&last.content)
}

#[tokio::test]
async fn each_request_continues_the_one_before_except_after_a_summary() {
    let config = ImplementerConfig {
        compact_at_tokens: 1_000,
        ..ImplementerConfig::default()
    };
    let output = "x".repeat(300);
    let mut model = Model::default();
    for n in 0..16 {
        let echo = bash(&format!("echo {output} {n}"));
        let mut turn = asks([echo]);
        match n {
            // Nothing is left of these two.
            2 => turn = cut_off(asks([])),
            4 => turn = cut_off(turn),
            // The API wrote thinking after blank text.
            5 | 13 => {
                let blank = MessageContent::Text {
                    text: " \n".to_string(),
                };
                turn.content.splice(0..0, [blank, thinking("more")]);
            }
            9 => turn = says("I will now", StopReason::EndTurn),
            _ => {}
        }
        model = model.then_with(after_thinking(turn), tokens(1_001));
    }
    let model = model
        .then(asks([stop()]))
        .summary(Err(fatal("no summary today")))
        .summary(Ok(("SUMMARY 1", Usage::default())))
        .summary(Ok(("SUMMARY 2", Usage::default())));
    let played = play_with(model, config, &[], real_tools(), |_| {}).await;
    assert_eq!(played.reason(), "stop");
    let model = &played.model;
    assert_eq!((model.calls(), model.summarized().len()), (17, 3));

    // The first one failed, so the messages stay, without the old results.
    let shortened: Vec<usize> = (2..=17)
        .filter(|&n| !continues(&model.sent(n - 1), &model.sent(n)))
        .collect();
    assert_eq!(shortened, [9, 12, 15]);
    for n in 2..=17 {
        assert_eq!(has_thinking(&model.sent(n)), !shortened.contains(&n), "call {n}");
        assert!(!format!("{:?}", model.sent(n)).contains("more"), "call {n}");
    }
    assert!(model.summarized().iter().all(|text| !text.contains("signature")));
}
