//! Where the Intent of a plan is shown: to the reviewers of the final audit, to the one who
//! is asked about a finding or about a change to the plan, and to the Director after a failed repair.

#![allow(clippy::unwrap_used)]

use context::{
    AmendmentRequest, AssembledContext, AuditChanges, AuditJob, AuditRequest, Claim, ContextBuilder, DirectionRequest,
    InlineContextBuilder, OpinionRequest, RepairHistory,
};
use domain::{Audit, AuditSentence, Change, PlanId, SentenceKind};
use llm::MessageContent;

const HEADING: &str = "# What this plan is for\n";

fn intent() -> Vec<String> {
    vec![
        "A refused save says why".to_string(),
        "A lost edit is worse\nthan an odd message".to_string(),
    ]
}

/// The messages of all jobs of a reviewer, of the question about a finding and of the
/// question to the Director.
fn messages(intent: &[String]) -> Vec<(&'static str, AssembledContext)> {
    let builder = InlineContextBuilder::new();
    let changes = AuditChanges::Diff("+a".to_string());
    let sentences = [AuditSentence {
        number: 1,
        kind: SentenceKind::Rule,
        heading: "Goals".to_string(),
        text: "a list".to_string(),
        looks: Vec::new(),
        unseen: None,
        was_broken: false,
    }];
    let jobs = [
        (
            "auditor of sentences",
            AuditJob::Sentences {
                sentences: &sentences,
                rounds: 20,
            },
        ),
        ("auditor of the branch", AuditJob::Branch { rounds: 2, time: None }),
    ];
    let mut messages: Vec<(&'static str, AssembledContext)> = jobs
        .into_iter()
        .map(|(name, job)| {
            let built = builder.build_for_auditor(&AuditRequest {
                plan: "- [1] a list",
                intent,
                base_commit: Some("c0"),
                head_commit: "c1",
                changes: &changes,
                build_commands: &[],
                old_unusable: None,
                given_up: &[],
                dismissed: &[],
                fix_base: None,
                job,
                command_seconds: 1,
                proof_seconds: 1,
                start_seconds: 1,
            });
            (name, built.unwrap())
        })
        .collect();

    let claims = [Claim {
        number: 1,
        sentence_number: 1,
        sentence: "a list",
        defect: "no list",
        start_command: "true",
        script: "exit 10",
        old: "it holds".to_string(),
        new: "it is broken".to_string(),
    }];
    let opinion = builder.build_for_opinion(&OpinionRequest {
        plan: "- [1] a list",
        intent,
        claims: &claims,
        given_up: &[],
        quote_words: 4,
        own_shell: false,
    });
    messages.push(("question about a finding", opinion.unwrap()));

    let amendment = builder.build_for_amendment(&AmendmentRequest {
        plan: "- [1] a list",
        intent,
        protected: &[1],
        changes: &[Change {
            item: 2,
            was: "one file".to_string(),
            now: "two files".to_string(),
        }],
        proof: "finding 1",
        own_shell: false,
    });
    messages.push(("question about a change", amendment.unwrap()));

    let audit = Audit::new(PlanId::new(), 1, None, "c1".to_string());
    let direction = builder.build_for_direction(&DirectionRequest {
        plan: "- [1] a list",
        intent,
        items: &["a list".to_string()],
        audit: &audit,
        history: &RepairHistory::default(),
    });
    messages.push(("question to the Director", direction.unwrap()));
    messages
}

fn message(built: &AssembledContext) -> String {
    let texts = built.messages.iter().flat_map(|m| &m.content);
    texts
        .map(|content| match content {
            MessageContent::Text { text } => text.as_str(),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn each_message_shows_the_intent_above_the_plan() {
    let block = "# What this plan is for\n\nThe author of the plan wrote this. It says which of its goals matter \
                 more. It is no requirement, and no finding rests on it alone.\n\n\
                 ```\n- A refused save says why\n- A lost edit is worse\n    than an odd message\n```\n\n# The plan";
    for (name, built) in messages(&intent()) {
        let message = message(&built);
        assert!(message.contains(block), "{name}:\n{message}");
        assert_eq!(message.matches(HEADING).count(), 1, "{name}");
    }
}

#[test]
fn the_system_prompts_are_the_same_with_and_without_an_intent() {
    let (with, without) = (messages(&intent()), messages(&[]));
    assert_eq!(with.len(), without.len());
    for ((name, with), (_, without)) in with.iter().zip(&without) {
        assert_eq!(with.system_prompt, without.system_prompt, "{name}");
        assert!(!with.system_prompt.contains("A refused save"), "{name}");
    }
}

#[test]
fn a_plan_without_an_intent_has_no_block() {
    for (name, built) in messages(&[]) {
        let message = message(&built);
        assert!(!message.contains("What this plan is for"), "{name}:\n{message}");
        let before = &message[..message.find("# The plan").unwrap()];
        assert!(!before.contains("```"), "{name}:\n{message}");
    }
}
