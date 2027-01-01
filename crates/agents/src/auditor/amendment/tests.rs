//! What the answer of a model about a change to the plan is worth. The model is scripted.
//! `codex/amendment/tests.rs` has the part with Codex.

#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::sync::Mutex;

use context::InlineContextBuilder;
use llm::{FatalReason, LlmError, Message, ToolCall, Usage};

use super::*;
use crate::auditor::tests::{Desk, Room};
use crate::auditor::{MEASURED_CHECKER, Permit};
use crate::reply::script::refused;

/// Answers with its replies in order, and keeps what it was asked.
#[derive(Default)]
pub(crate) struct Model {
    replies: Mutex<VecDeque<Result<Value, LlmError>>>,
    asked: Mutex<Vec<(String, String)>>,
}

impl Model {
    pub(crate) fn new(replies: impl IntoIterator<Item = Result<Value, LlmError>>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            ..Self::default()
        }
    }

    fn messages(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|(_, user)| user.clone())
            .collect()
    }
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        system: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        assert_eq!((tool.name.as_str(), model), ("check_change", Some(MEASURED_CHECKER)));
        self.asked.lock().unwrap().push((system.to_string(), user.to_string()));
        let input = self.replies.lock().unwrap().pop_front().expect("one call too many")?;
        let usage = Usage {
            output_tokens: 1_000,
            ..Usage::default()
        };
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, usage))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("the answer is a tool")
    }
}

pub(crate) fn keeps() -> Value {
    json!({ "answer": "keeps", "items": [] })
}

pub(crate) fn changes(items: &[(usize, &str)]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|(item, why)| json!({ "item": item, "why": why }))
        .collect();
    json!({ "answer": "changes", "items": items })
}

fn an_audit() -> Audit {
    Audit::new(domain::PlanId::new(), 1, None, "c1".to_string())
}

fn a_change() -> [Change; 1] {
    [Change {
        item: 2,
        was: "sentence 2".to_string(),
        now: "other words".to_string(),
    }]
}

/// Ask with a desk that permits what it is given and then everything.
pub(crate) async fn ask_on(
    model: &Model,
    config: &AuditConfig,
    audit: &mut Audit,
    checkouts: impl Future<Output = Result<Checkouts, ProofError>> + Send,
    desk: &Desk,
    others: u64,
) -> Result<Vec<ReviewerCheck>, AuditorEnd> {
    config.validate().unwrap();
    let deps = RoundDeps {
        llm: model,
        context: &InlineContextBuilder::new(),
        desk,
        config,
    };
    let proposal = Proposal {
        changes: &a_change(),
        proof: "finding 8 shows it",
        protected: &[1, 3],
        direction: 0,
        after: audit.amendments,
    };
    ask(&Room::plan(), proposal, audit, checkouts, &deps, others).await
}

async fn nobody_needs_them() -> Result<Checkouts, ProofError> {
    panic!("nobody but Codex needs the checkouts")
}

/// The default config, and a model that gives these replies.
async fn asked_by_default(
    replies: impl IntoIterator<Item = Result<Value, LlmError>>,
) -> (Vec<ReviewerCheck>, Model, Audit) {
    let (model, mut audit) = (Model::new(replies), an_audit());
    let config = AuditConfig::default();
    let checks = ask_on(&model, &config, &mut audit, nobody_needs_them(), &Desk::new([]), 0).await;
    assert!(model.replies.lock().unwrap().is_empty(), "replies are left");
    (checks.unwrap(), model, audit)
}

fn of_the_model(check: AmendmentCheck) -> ReviewerCheck {
    ReviewerCheck {
        model: MEASURED_CHECKER.to_string(),
        check,
    }
}

// ---------- With the default config ----------

#[tokio::test]
async fn a_keeps_of_the_replacement_alone_lets_a_change_through() {
    let (checks, model, audit) = asked_by_default([Ok(keeps())]).await;
    assert_eq!(checks, [of_the_model(AmendmentCheck::Keeps)]);
    assert!(all_keep(&checks, &AuditConfig::default()));

    let (system, message) = &model.asked.lock().unwrap()[0];
    assert!(system.contains("When you are in doubt, answer `changes`") && !system.contains("JSON object"));
    for words in [
        "- [1] sentence 1",
        "promise: [1], [3].",
        "## Item [2]\n\nIts old text:\n\n```\nsentence 2\n```\n\nIts new text:\n\n```\nother words\n```",
        "finding 8 shows it",
    ] {
        assert!(message.contains(words), "{words}: {message}");
    }
    let [entry] = &audit.reviewers[..] else {
        panic!("somebody else was asked: {:?}", audit.reviewers)
    };
    assert_eq!((entry.model.as_str(), entry.job), (MEASURED_CHECKER, JOB));
    assert_eq!(entry.outcome, Some(ReviewerOutcome::Finished));
    assert!(entry.spent_micros > 0 && !entry.job.is_look());
}

#[tokio::test]
async fn a_changes_has_its_numbers_and_its_words() {
    let reply = changes(&[(3, "It is narrower."), (1, "It is gone.")]);
    let (checks, ..) = asked_by_default([Ok(reply)]).await;
    let said = AmendmentCheck::Changes {
        items: vec![1, 3],
        why: "[3] It is narrower.\n[1] It is gone.".to_string(),
    };
    assert_eq!(checks, [of_the_model(said)]);
    assert!(!all_keep(&checks, &AuditConfig::default()));
}

/// The plan has nine items, and only [1] and [3] are protected. The reviewer sees a promise in
/// another one, and that is no slip.
#[tokio::test]
async fn a_changes_about_an_item_that_is_not_protected_is_an_objection() {
    for items in [
        &[(5, "It allows a log.")][..],
        &[(1, "It is gone."), (9, "It is narrower.")],
    ] {
        let (checks, model, _) = asked_by_default([Ok(changes(items))]).await;
        let [ReviewerCheck { check, .. }] = &checks[..] else {
            panic!("{checks:?}")
        };
        let AmendmentCheck::Changes { items: named, .. } = check else {
            panic!("{check:?}")
        };
        assert_eq!(*named, items.iter().map(|(item, _)| *item).collect::<Vec<_>>());
        assert_eq!(model.messages().len(), 1, "it is not asked for again");
        assert!(!all_keep(&checks, &AuditConfig::default()));
    }
}

/// Each of them is asked for once more, and the second one counts.
#[tokio::test]
async fn an_answer_that_cannot_be_read_is_asked_for_once_more() {
    let unreadable = [
        (json!({ "answer": "keeps" }), "`items` is not a list"),
        (
            json!({ "answer": "maybe", "items": [] }),
            "has to be \"keeps\" or \"changes\"",
        ),
        (changes(&[]), "names at least one item"),
        (
            json!({ "answer": "keeps", "items": [{ "item": 1, "why": "x" }] }),
            "a `keeps` has no `items`",
        ),
        (changes(&[(10, "x")]), "10 is not the number of an item of the plan"),
        // It agrees and objects at once.
        (
            json!({ "answer": "keeps", "items": [], "why": "This drops a required backup." }),
            "`why` is no field of the answer",
        ),
        (
            json!({ "answer": "changes", "items": [{ "item": 1, "why": "x", "holds": true }] }),
            "`holds` is no field of an entry of `items`",
        ),
        (changes(&[(0, "x")]), "0 is not the number of an item of the plan"),
        (
            changes(&[(1, "x"), (99, "y")]),
            "99 is not the number of an item of the plan",
        ),
        (changes(&[(1, " ")]), "[1] has no `why`"),
        (changes(&[(1, "x"), (1, "y")]), "[1] is named twice"),
        (
            json!({ "answer": "changes", "items": [{ "item": "1", "why": "x" }] }),
            "\"1\" is not the number",
        ),
    ];
    for (reply, why) in unreadable {
        let (checks, model, _) = asked_by_default([Ok(reply), Ok(keeps())]).await;
        assert!(all_keep(&checks, &AuditConfig::default()), "{why}");
        let again = model.messages()[1].clone();
        assert!(
            again.contains("This answer does not count:") && again.contains(why),
            "{why}: {again}"
        );
    }
}

#[tokio::test]
async fn without_an_answer_that_counts_nothing_goes_through() {
    let wrong = || Ok(changes(&[(10, "x")]));
    let no_key = LlmError::Fatal {
        reason: FatalReason::Auth("no key".to_string()),
    };
    let but = || Ok(json!({ "answer": "keeps", "items": [], "why": "This drops a required backup." }));
    for (replies, said) in [
        (vec![but(), but()], "`why` is no field of the answer"),
        (vec![wrong(), wrong()], "10 is not the number of an item of the plan"),
        (vec![Err(no_key)], "no key"),
        (vec![Err(refused(Usage::default()))], "refused"),
    ] {
        let (checks, ..) = asked_by_default(replies).await;
        let [
            ReviewerCheck {
                check: AmendmentCheck::NoAnswer { why },
                ..
            },
        ] = &checks[..]
        else {
            panic!("{checks:?}")
        };
        assert!(why.contains(said), "{why}");
        assert!(!all_keep(&checks, &AuditConfig::default()));
    }
}

#[test]
fn an_empty_list_and_a_missing_reviewer_are_no_yes() {
    let alone = AuditConfig::default();
    let mut both = alone.clone();
    both.reviewers.push(CODEX.to_string());
    let of_the_model = of_the_model(AmendmentCheck::Keeps);
    let of_codex = ReviewerCheck {
        model: CODEX.to_string(),
        check: AmendmentCheck::Keeps,
    };
    for (checks, by_one, by_both) in [
        (vec![], false, false),
        (vec![of_the_model.clone()], true, false),
        (vec![of_codex.clone()], false, false),
        (vec![of_the_model, of_codex], true, true),
    ] {
        assert_eq!(
            (all_keep(&checks, &alone), all_keep(&checks, &both)),
            (by_one, by_both),
            "{checks:?}"
        );
    }
}

/// The default: $10 for all audits, of which $3 stay for the next round, and $1 for answers.
#[tokio::test]
async fn the_check_has_the_money_for_answers_and_leaves_the_next_round() {
    let config = AuditConfig::default();
    let about = |others: u64, answered: u64, changes: usize| {
        let config = config.clone();
        async move {
            let (model, mut audit) = (Model::new([Ok(keeps())]), an_audit());
            audit.amendments = changes;
            audit.reviewer(MEASURED_CHECKER, ReviewerJob::Branch).spent_micros = 2_500_000;
            audit.reviewer(MEASURED_CHECKER, ReviewerJob::Confirmation).spent_micros = answered;
            let checks = ask_on(&model, &config, &mut audit, nobody_needs_them(), &Desk::new([]), others).await;
            (checks.unwrap().remove(0).check, model.messages().len())
        }
    };
    assert_eq!(
        about(3_000_000, 0, 0).await,
        (AmendmentCheck::Keeps, 1),
        "its look does not count"
    );
    for (others, answered) in [(4_450_000, 0), (0, 950_000)] {
        let (check, calls) = about(others, answered, 0).await;
        assert!(
            matches!(&check, AmendmentCheck::NotAsked { why } if why.contains("`audit.answers-cost-usd`")),
            "{check:?}"
        );
        assert_eq!(calls, 0);
    }
    // An earlier change has brought its $5.
    assert_eq!(about(4_450_000, 0, 1).await, (AmendmentCheck::Keeps, 1));
}

/// The daemon can end between the answer and the write of the change.
#[tokio::test]
async fn an_answer_that_is_in_the_audit_is_not_asked_for_again() {
    let config = AuditConfig::default();
    let mut audit = an_audit();
    let objects = changes(&[(3, "It is narrower.")]);
    let first = ask_on(
        &Model::new([Ok(objects)]),
        &config,
        &mut audit,
        nobody_needs_them(),
        &Desk::new([]),
        0,
    )
    .await;
    let (spent, first) = (audit.spent_micros(), first.unwrap());
    let nobody = Model::default();
    let again = ask_on(&nobody, &config, &mut audit, nobody_needs_them(), &Desk::new([]), 0).await;
    assert_eq!((again.unwrap(), audit.spent_micros()), (first, spent));
    // Of another text of the plan, it says nothing. The same for no answer at all.
    audit.amendments = 1;
    let wrong = || Ok(changes(&[(10, "x")]));
    for replies in [vec![wrong(), wrong()], vec![Ok(keeps())]] {
        let asked = Model::new(replies);
        let checks = ask_on(&asked, &config, &mut audit, nobody_needs_them(), &Desk::new([]), 0).await;
        assert!(!asked.messages().is_empty(), "{checks:?}");
    }
}

#[tokio::test]
async fn nobody_is_asked_when_the_plan_has_left_its_audit() {
    let (model, mut audit) = (Model::default(), an_audit());
    let desk = Desk::new([Permit::PlanLeft]);
    let config = AuditConfig::default();
    let asked = ask_on(&model, &config, &mut audit, nobody_needs_them(), &desk, 0).await;
    assert_eq!(asked, Err(AuditorEnd::PlanLeft));
}
