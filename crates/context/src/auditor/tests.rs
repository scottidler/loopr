#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use domain::SentenceKind;

use super::*;
use crate::ContextBuilder;

fn sentence(number: usize, text: &str) -> AuditSentence {
    AuditSentence {
        number,
        kind: SentenceKind::Rule,
        heading: "Goals".to_string(),
        text: text.to_string(),
        looks: Vec::new(),
        unseen: None,
    }
}

fn request<'a>(changes: &'a AuditChanges, sentences: &'a [AuditSentence]) -> AuditRequest<'a> {
    AuditRequest {
        plan: "- [1] a list",
        base_commit: Some("c0"),
        head_commit: "c1",
        changes,
        build_commands: &[],
        old_unusable: None,
        given_up: &[],
        job: AuditJob::Sentences { sentences, rounds: 20 },
        command_seconds: 240,
        proof_seconds: 90,
        start_seconds: 21,
    }
}

/// The rules, the branch and the sentences. As the daemon holds the builder, behind
/// an `Arc`.
fn built(request: &AuditRequest<'_>) -> [String; 3] {
    let built = Arc::new(InlineContextBuilder::new())
        .build_for_auditor(request)
        .unwrap();
    let [message] = &built.messages[..] else {
        panic!("one message")
    };
    let texts = message.content.iter().map(|block| match block {
        MessageContent::Text { text } => text.clone(),
        other => panic!("{other:?}"),
    });
    let [branch, sentences] = <[String; 2]>::try_from(texts.collect::<Vec<_>>()).unwrap();
    [built.system_prompt, branch, sentences]
}

#[test]
fn it_shows_the_branch_and_then_the_sentences() {
    let diff = AuditChanges::Diff("+a".to_string());
    let (commands, given_up) = (["make".to_string()], ["Parse it".to_string()]);
    let sentences = [sentence(1, "a list"), sentence(4, "a table")];
    let [rules, branch, own] = built(&AuditRequest {
        build_commands: &commands,
        given_up: &given_up,
        old_unusable: Some("no compiler"),
        ..request(&diff, &sentences)
    });
    assert!(rules.contains("after 240 seconds") && rules.contains("after 90 seconds") && rules.contains("within 21 s"));
    assert_eq!(
        branch,
        "# The branch\n\n- The old code is commit c0, the new code is commit c1.\n\
         - The change: `git diff c0 c1` in the new version.\n\
         - Each version was built with these commands, in this order:\n  - `make`\n\
         - These parts of the plan were given up on purpose. What only they should have built is not a defect:\n  - Parse it\n\n\
         The old code is there to read, but it could not be built, so no proof can tell anything about it:\n\n\
         ```\nno compiler\n```\n\n\n\
         # The plan\n\nLoopr put the numbers in brackets in front of the items.\n\n```\n- [1] a list\n```\n\n\n\
         # The change\n\n```\n+a\n```\n\n"
    );
    assert_eq!(
        own,
        "# Your sentences\n\n## [1] Goals\n\n```\na list\n```\n\n\n## [4] Goals\n\n```\na table\n```\n\n\n\
         You have 20 rounds. One round is one of your replies with the results of its commands. The last one is for the report.\n"
    );
}

/// The rules and the message of a look at the whole branch.
fn whole(job: AuditJob<'_>) -> [String; 2] {
    let diff = AuditChanges::Diff("+a".to_string());
    let request = AuditRequest {
        job,
        ..request(&diff, &[])
    };
    let built = InlineContextBuilder::new().build_for_auditor(&request).unwrap();
    let [MessageContent::Text { text }] = &built.messages[0].content[..] else {
        panic!("one block")
    };
    [built.system_prompt, text.clone()]
}

#[test]
fn the_rules_for_the_whole_branch_fit_whoever_looks() {
    let time = Duration::from_secs(1200);
    let [tools, message] = whole(AuditJob::Branch {
        rounds: 60,
        time: Some(time),
    });
    assert!(
        message.contains("- [1] a list") && message.contains("```\n+a\n```"),
        "{message}"
    );
    for words in [
        "You audit the whole plan in one go.",
        "`bash` runs a command in a sandbox",
        "stopped after 240 seconds",
        "- Call `report` once",
        "within 21 seconds",
        "- You have 20 minutes and 60 rounds in all. One round is",
    ] {
        assert!(tools.contains(words), "{words}: {tools}");
    }
    let [alone, same] = whole(AuditJob::BranchAlone { time });
    assert_eq!(same, message);
    for words in [
        "/work/other has the code before it",
        "Your last message is the report",
        "within 21 seconds",
        "- You have 20 minutes in all. A finding",
    ] {
        assert!(alone.contains(words), "{words}: {alone}");
    }
    assert!(!alone.contains("`bash` runs") && !alone.contains("Call `report`") && !alone.contains("rounds"));
    let [untimed, _] = whole(AuditJob::Branch { rounds: 60, time: None });
    assert!(untimed.contains("- You have 60 rounds in all."), "{untimed}");
}

#[test]
fn it_says_what_is_not_there() {
    let [_, branch, _] = built(&AuditRequest {
        base_commit: None,
        ..request(&AuditChanges::None, &[])
    });
    for words in [
        "- The new code is commit c1. The commit of the old code is not recorded, so there is only the new code here.",
        "\n- Nothing had to be built.\n- No part of the plan was given up.\n\n# The plan",
        "The two versions have no difference that can be shown here.",
    ] {
        assert!(branch.contains(words), "{words}: {branch}");
    }
    assert!(!branch.contains("git diff"));
    let [_, branch, _] = built(&request(&AuditChanges::Files("+1 -0 a.rs".to_string()), &[]));
    assert!(branch.contains("too long to show") && branch.contains("```\n+1 -0 a.rs\n```"));
}

/// The first block is read from the cache only when it does not change.
#[test]
fn the_branch_is_the_same_for_all_sentences() {
    let diff = AuditChanges::Diff("+a".to_string());
    let (one, other) = ([sentence(1, "a list")], [sentence(2, "a table")]);
    let (one, other) = (built(&request(&diff, &one)), built(&request(&diff, &other)));
    assert_eq!(one[..2], other[..2]);
    assert_ne!(one[2], other[2]);
}
