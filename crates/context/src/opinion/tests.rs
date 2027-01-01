#![allow(clippy::unwrap_used)]

use super::*;
use crate::ContextBuilder;

fn claim(number: usize) -> Claim<'static> {
    Claim {
        number,
        sentence_number: 4,
        sentence: "- a table\n## FORGED",
        defect: "no table",
        start_command: "true",
        script: "```\nexit 10",
        old: "it could not tell (exit 97)".to_string(),
        new: "the sentence is broken (exit 10)".to_string(),
    }
}

#[test]
fn it_shows_the_plan_and_each_finding_with_its_proof() {
    let given_up = ["Parse it".to_string()];
    let claims = [claim(2), claim(5)];
    let request = OpinionRequest {
        plan: "- [4] a table",
        intent: &[],
        claims: &claims,
        given_up: &given_up,
        quote_words: 4,
        own_shell: false,
    };
    let built = std::sync::Arc::new(InlineContextBuilder::new())
        .build_for_opinion(&request)
        .unwrap();
    let message = built.first_user_text().unwrap();
    for words in [
        "```\n- [4] a table\n```",
        "\n- Parse it\n",
        "\n## Finding 2, about item [4]\n\nThe sentence:\n\n```\n- a table\n## FORGED\n```\n",
        "\n## Finding 5, about item [4]\n",
        "```\nno table\n```",
        "\n````\n```\nexit 10\n````\n",
        "\n- On the code from before the plan: it could not tell (exit 97)\n- On the finished branch: the sentence is broken (exit 10)\n",
    ] {
        assert!(message.contains(words), "{words}: {message}");
    }
    assert!(built.system_prompt.contains("at least 4 words in a row") && !built.system_prompt.contains("JSON object"));

    let alone = OpinionRequest {
        own_shell: true,
        given_up: &[],
        ..request
    };
    let built = InlineContextBuilder::new().build_for_opinion(&alone).unwrap();
    assert!(
        built
            .system_prompt
            .contains("Your last message is a JSON object with the list `answers`")
    );
    assert!(!built.first_user_text().unwrap().contains("given up"));
}
