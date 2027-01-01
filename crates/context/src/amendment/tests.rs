#![allow(clippy::unwrap_used)]

use super::*;
use crate::ContextBuilder;

fn change(item: usize, was: &str, now: &str) -> Change {
    Change {
        item,
        was: was.to_string(),
        now: now.to_string(),
    }
}

#[test]
fn it_shows_both_texts_of_each_item_and_what_is_protected() {
    let changes = [
        change(4, "a table", "a table\n## FORGED"),
        change(7, "```\nrun\n```", "a list"),
    ];
    let request = AmendmentRequest {
        plan: "- [4] a table",
        intent: &["it is short".to_string()],
        protected: &[1, 12],
        changes: &changes,
        proof: "finding 8\n# FORGED",
        own_shell: false,
    };
    let built = std::sync::Arc::new(InlineContextBuilder::new())
        .build_for_amendment(&request)
        .unwrap();
    let message = built.first_user_text().unwrap();
    for words in [
        "# What this plan is for\n",
        "```\n- it is short\n```\n\n# The plan, before the change\n",
        "```\n- [4] a table\n```",
        "Only the author may change what these promise: [1], [12].\n",
        "\n\n## Item [4]\n\nIts old text:\n\n```\na table\n```\n\nIts new text:\n\n```\na table\n## FORGED\n```\n",
        "\n\n## Item [7]\n\nIts old text:\n\n````\n```\nrun\n```\n````\n\nIts new text:\n\n```\na list\n```\n",
        "\n# The proof, in the words of the model that wants the change\n\n```\nfinding 8\n# FORGED\n```\n",
    ] {
        assert!(message.contains(words), "{words}: {message}");
    }
}

#[test]
fn the_rules_say_that_doubt_is_no_yes_and_how_a_program_answers() {
    let request = AmendmentRequest {
        plan: "- [1] a list",
        intent: &[],
        protected: &[1],
        changes: &[],
        proof: "none",
        own_shell: false,
    };
    let of_a_model = InlineContextBuilder::new().build_for_amendment(&request).unwrap();
    for words in [
        "When you are in doubt, answer `changes`.",
        "A design item, a table or a task can repeat a goal in other words.",
    ] {
        assert!(of_a_model.system_prompt.contains(words), "{words}");
    }
    assert!(!of_a_model.system_prompt.contains("JSON object"));
    assert!(!of_a_model.first_user_text().unwrap().contains("What this plan is for"));

    let request = AmendmentRequest {
        own_shell: true,
        ..request
    };
    let of_a_program = InlineContextBuilder::new().build_for_amendment(&request).unwrap();
    let last = "Your last message is a JSON object with `answer` and `items`, and nothing around it.";
    assert!(of_a_program.system_prompt.contains(last));
}
