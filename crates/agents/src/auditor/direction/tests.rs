//! The question to the Director with a scripted model, which also answers wrongly, not at
//! all, or not in time for the money.

#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::sync::Mutex;

use context::{EarlierAudit, InlineContextBuilder};
use domain::{AuditCheck, CheckKind, PlanId};
use llm::{Message, ToolCall, Usage};

use super::*;
use crate::auditor::opinion::tests::missing;
use crate::auditor::tests::{Desk, Room};
use crate::auditor::{AuditorConfig, Permit, changes};
use crate::proof::tests::Target;
use crate::reply::script::refused;

const OPUS: &str = "claude-opus-4-7";

/// 4,000 output tokens of Opus.
const CALL_MICROS: u64 = 100_000;

const RICH: u64 = 10_000_000;

/// Answers with its replies in order, and keeps the messages that it got.
#[derive(Default)]
struct Model {
    replies: Mutex<VecDeque<Result<Value, LlmError>>>,
    asked: Mutex<Vec<String>>,
    tools: Mutex<Vec<ToolSchema>>,
}

impl Model {
    fn new(replies: impl IntoIterator<Item = Result<Value, LlmError>>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            ..Self::default()
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn usage() -> Usage {
    Usage {
        output_tokens: 4000,
        ..Usage::default()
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
        assert_eq!((tool.name.as_str(), model), ("direct_repair", Some(OPUS)));
        assert!(
            system.starts_with("You direct the repairs of a finished branch."),
            "{system}"
        );
        self.asked.lock().unwrap().push(user.to_string());
        let input = self.replies.lock().unwrap().pop_front().expect("one call too many")?;
        let tool_name = tool.name.clone();
        self.tools.lock().unwrap().push(tool);
        Ok((ToolCall { tool_name, input }, usage()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("the answer is a tool")
    }
}

/// The second round: finding 1 is repaired, finding 2 blocks, and a check is red.
fn second_audit() -> Audit {
    let mut audit = Audit::new(PlanId::new(), 2, None, "c2".to_string());
    audit.outcome = Some(domain::AuditOutcome::Reviewed);
    audit.findings = vec![missing("codex"), missing("codex")];
    audit.findings[1].blocking = true;
    audit.checks = vec![AuditCheck {
        command: "make test".to_string(),
        kind: CheckKind::Merge,
        exit_code: 2,
        output: "1 failed".to_string(),
    }];
    audit
}

async fn asked_with(
    audit: &mut Audit,
    history: &RepairHistory<'_>,
    model: &Model,
    desk: &Desk,
    max_spent_micros: u64,
) -> Result<Direction, NoDirection> {
    asked_about(audit, history, Some(&|_| Ok(())), model, desk, max_spent_micros).await
}

async fn asked_about(
    audit: &mut Audit,
    history: &RepairHistory<'_>,
    try_change: Option<TryChange<'_>>,
    model: &Model,
    desk: &Desk,
    max_spent_micros: u64,
) -> Result<Direction, NoDirection> {
    let deps = AuditorDeps {
        llm: model,
        context: &InlineContextBuilder::new(),
        desk,
        config: AuditorConfig {
            model: OPUS.to_string(),
            max_rounds: 1,
            max_time: None,
            max_spent_micros,
            diff_byte_cap: 1000,
        },
    };
    let direction = ask_director(&Room::plan(), audit, history, try_change, &deps).await;
    assert!(model.replies.lock().unwrap().is_empty(), "replies are left");
    assert!(audit.directions.is_empty(), "the caller saves the answer");
    direction
}

/// A repair may change `src/git.rs` and everything in `web/`.
async fn asked(
    replies: impl IntoIterator<Item = Result<Value, LlmError>>,
    micros: u64,
) -> (Result<Direction, NoDirection>, Audit, Model) {
    let (mut audit, model) = (second_audit(), Model::new(replies));
    let history = RepairHistory {
        allowed_files: vec!["src/git.rs".to_string(), "web/".to_string()],
        repairs_left: 2,
        max_repairs: 3,
        ..RepairHistory::default()
    };
    let direction = asked_with(&mut audit, &history, &model, &Desk::new([]), micros).await;
    (direction, audit, model)
}

fn repair(files: Value) -> Value {
    json!({ "cause": " two lines are one ", "answer": "repair", "guidance": "test both ends", "files": files })
}

/// The plan of `Room` has nine items.
fn design(changes: Value) -> Value {
    json!({ "cause": "two lines are one", "answer": "design", "question": "may it?", "changes": changes,
            "proof": "finding 2" })
}

fn unreadable(message: &str) -> LlmError {
    LlmError::Fatal {
        reason: FatalReason::SchemaValidation {
            message: message.to_string(),
            usage: usage(),
        },
    }
}

#[tokio::test]
async fn each_answer_is_read_and_names_what_was_open() {
    let as_repair = |files: &[&str]| DirectionAnswer::Repair {
        guidance: "test both ends".to_string(),
        files: files.iter().map(|f| f.to_string()).collect(),
    };
    let mut without_files = repair(Value::Null);
    without_files.as_object_mut().unwrap().remove("files");
    // A proof without a change is a field that is not read.
    let question = json!({ "cause": "two lines are one", "answer": "design", "question": "Which text may pass?",
                           "changes": [], "proof": "finding 2" });
    for (reply, answer) in [
        (repair(json!([])), as_repair(&[])),
        (repair(Value::Null), as_repair(&[])),
        (without_files, as_repair(&[])),
        (
            repair(json!(["/work/checkout/src/git.rs", "./web/a.js", "core/tests/push.rs"])),
            as_repair(&["src/git.rs", "web/a.js", "core/tests/push.rs"]),
        ),
        (
            question,
            DirectionAnswer::Design {
                question: "Which text may pass?".to_string(),
                changes: Vec::new(),
                proof: String::new(),
            },
        ),
        (
            design(json!([{ "item": 9, "text": " **a** text\n" }, { "item": 1, "text": "[1](a.md) is a link" }])),
            DirectionAnswer::Design {
                question: "may it?".to_string(),
                changes: [(9, "**a** text"), (1, "[1](a.md) is a link")]
                    .map(|(item, text)| ProposedChange {
                        item,
                        text: text.to_string(),
                    })
                    .to_vec(),
                proof: "finding 2".to_string(),
            },
        ),
        (
            json!({ "cause": "two lines are one", "answer": "give-up" }),
            DirectionAnswer::GiveUp,
        ),
    ] {
        let (direction, audit, model) = asked([Ok(reply)], RICH).await;
        let expected = Direction {
            findings: vec![2],
            red_checks: vec![RedCheck {
                kind: CheckKind::Merge,
                command: "make test".to_string(),
            }],
            cause: "two lines are one".to_string(),
            answer,
        };
        assert_eq!(direction, Ok(expected));
        assert_eq!(model.asked().len(), 1);
        let entry = &audit.reviewers[0];
        assert_eq!((entry.model.as_str(), entry.job), (OPUS, ReviewerJob::Direction));
        assert_eq!(entry.outcome, Some(ReviewerOutcome::Finished));
        assert_eq!(audit.spent_micros(), CALL_MICROS);
    }
}

/// Each of these is asked for again, and the Director reads why.
#[tokio::test]
async fn an_answer_that_does_not_count_is_asked_for_again_with_the_reason() {
    let cut_off = LlmError::Truncated {
        text: "so".to_string(),
        limit: 4000,
        usage: usage(),
    };
    for (wrong, why) in [
        (Ok(json!({ "answer": "give-up" })), "- `cause` is missing"),
        (
            Ok(json!({ "cause": " \n", "answer": "give-up" })),
            "- `cause` is missing",
        ),
        (
            Ok(json!({ "cause": "it is one line", "answer": "repair" })),
            "- `guidance` is missing, and a `repair` needs it",
        ),
        (
            Ok(json!({ "cause": "it is one line", "answer": "design" })),
            "- `question` is missing, and a `design` needs it",
        ),
        (
            Ok(json!({ "cause": "it is one line", "answer": "wait" })),
            "- `answer` has to be \"repair\", \"design\" or \"give-up\"",
        ),
        (
            Ok(repair(json!(["web/a.js", "src/push.rs"]))),
            "- no repair may change `src/push.rs`: no Work of the plan had it",
        ),
        (Ok(repair(json!("src/git.rs"))), "- `files` is not a list of paths"),
        (Err(unreadable("no call of the tool")), "- no call of the tool"),
        (Err(cut_off), "- the reply was cut off"),
    ] {
        let good = json!({ "cause": "it is one line", "answer": "give-up" });
        let (direction, audit, model) = asked([wrong, Ok(good)], RICH).await;
        assert_eq!(direction.unwrap().answer, DirectionAnswer::GiveUp, "{why}");
        let [first, again] = model.asked().try_into().unwrap();
        let told = again.strip_prefix(&first).unwrap();
        assert!(
            told.starts_with(&format!("\n\nYour answer does not count:\n\n{why}")),
            "{why}: {told}"
        );
        assert!(!told.contains("web/a.js"), "{told}");
        assert_eq!(audit.spent_micros(), 2 * CALL_MICROS, "{why}");
    }
}

#[tokio::test]
async fn after_the_third_answer_the_caller_gets_the_last_reason() {
    let replies = [
        Ok(json!({})),
        Err(unreadable("no call of the tool")),
        Ok(repair(json!(["src/push.rs"]))),
    ];
    let (mut audit, model, desk) = (second_audit(), Model::new(replies), Desk::new([]));
    let history = RepairHistory {
        allowed_files: vec!["src/git.rs".to_string()],
        ..RepairHistory::default()
    };
    let Err(NoDirection::Failed(why)) = asked_with(&mut audit, &history, &model, &desk, RICH).await else {
        panic!("{audit:?}")
    };
    assert!(
        why.contains("none of its 3 answers counts") && why.contains("`src/push.rs`"),
        "{why}"
    );
    assert!(
        !why.contains("`cause`") && !why.contains("no call of the tool"),
        "{why}"
    );
    let entry = &audit.reviewers[0];
    assert_eq!(
        (entry.job, entry.spent_micros),
        (ReviewerJob::Direction, 3 * CALL_MICROS)
    );
    assert_eq!(entry.outcome, Some(ReviewerOutcome::Failed(why)));
    // After every call, and at the end.
    let calls = [1, 2, 3, 3].map(|calls| calls * CALL_MICROS);
    assert_eq!(desk.spent(), calls);
}

#[tokio::test]
async fn a_refusal_or_an_error_of_the_model_is_not_asked_again() {
    let (direction, audit, model) = asked([Err(refused(usage()))], RICH).await;
    assert!(
        matches!(&direction, Err(NoDirection::Failed(why)) if why.contains("refused")),
        "{direction:?}"
    );
    assert_eq!((model.asked().len(), audit.spent_micros()), (1, CALL_MICROS));

    let no_key = LlmError::Fatal {
        reason: FatalReason::Auth("no key".to_string()),
    };
    let (direction, audit, model) = asked([Err(no_key)], RICH).await;
    assert!(
        matches!(&direction, Err(NoDirection::Failed(why)) if why.contains("no key")),
        "{direction:?}"
    );
    assert_eq!((model.asked().len(), audit.spent_micros()), (1, 0));
}

#[tokio::test]
async fn without_the_money_for_it_no_call_is_made() {
    let (direction, audit, model) = asked([], CALL_MICROS).await;
    assert_eq!(direction, Err(NoDirection::OutOfMoney));
    assert!(model.asked().is_empty());
    assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::OutOfMoney));
    // The first call fits, and there is nothing left for a second one.
    let (direction, audit, model) = asked([Ok(json!({}))], 3 * CALL_MICROS).await;
    assert_eq!(direction, Err(NoDirection::OutOfMoney));
    assert_eq!((model.asked().len(), audit.spent_micros()), (1, CALL_MICROS));
}

#[tokio::test]
async fn nobody_is_asked_without_a_permit() {
    for (permit, end) in [
        (Permit::PlanLeft, NoDirection::PlanLeft),
        (
            Permit::Refused("the budget is spent".to_string()),
            NoDirection::Stopped("the budget is spent".to_string()),
        ),
    ] {
        let (mut audit, model) = (second_audit(), Model::default());
        let history = RepairHistory::default();
        let direction = asked_with(&mut audit, &history, &model, &Desk::new([permit]), RICH).await;
        assert_eq!(direction, Err(end));
        assert!(model.asked().is_empty());
    }
}

/// As the caller collects it: the change between two audited commits, with the cap.
#[tokio::test]
async fn the_director_reads_the_change_between_the_audits_or_its_files() {
    let Some(target) = Target::new() else { return };
    let (first, mut second) = (target.audit.clone(), second_audit());
    second.head_commit = target.commit("later");
    for (cap, there, not_there) in [
        (10_000, "diff --git a/later b/later", "too long to show"),
        (20, "+1 -0 later", "diff --git"),
    ] {
        let changes = changes(target.path(), Some(&first.head_commit), &second.head_commit, cap);
        let history = RepairHistory {
            earlier: vec![EarlierAudit {
                audit: &first,
                changes: changes.await.unwrap(),
            }],
            ..RepairHistory::default()
        };
        let model = Model::new([Ok(json!({ "cause": "one line", "answer": "give-up" }))]);
        let direction = asked_with(&mut second.clone(), &history, &model, &Desk::new([]), RICH).await;
        assert_eq!(direction.unwrap().findings, [2]);
        let question = &model.asked()[0];
        assert!(question.contains("## From audit 1 to audit 2\n"), "{question}");
        assert!(
            question.contains(there) && !question.contains(not_there),
            "{cap}: {question}"
        );
    }
}

#[tokio::test]
async fn the_director_reads_the_intent_of_the_plan() {
    let (_, _, model) = asked([Ok(repair(json!([])))], RICH).await;
    let told = &model.asked()[0];
    assert!(
        told.contains("# What this plan is for") && told.contains("- it is short"),
        "{told}"
    );
}

/// Each of these is asked for again, and the next reply counts.
#[tokio::test]
async fn a_change_that_cannot_be_one_is_asked_for_again_with_the_reason() {
    let one = |item: i64, text: &str| json!([{ "item": item, "text": text }]);
    let mut without_proof = design(one(2, "it"));
    without_proof["proof"] = json!(" ");
    let leave_out = |item: usize, mark: &str| {
        format!(
            "- the new text of [{item}] begins with `{mark}`. Leave that out and begin with the words: loopr keeps the \
             number and the mark that the item has in the plan\n\n"
        )
    };
    let no_list = "- `changes` is not a list of entries with `item`, a number, and `text`\n\n";
    for (wrong, why) in [
        (design(one(10, "it")), "- the plan has no item [10]\n\n".to_string()),
        (design(one(0, "it")), "- the plan has no item [0]\n\n".to_string()),
        (
            design(json!([{ "item": 2, "text": "it" }, { "item": 3, "text": "it" }, { "item": 2, "text": "other" }])),
            "- `changes` names [2] twice: give it one new text\n\n".to_string(),
        ),
        (
            design(one(2, " \n")),
            "- the new text of [2] is empty, and no change can remove an item\n\n".to_string(),
        ),
        (
            without_proof,
            "- `proof` is missing, and `changes` need it\n\n".to_string(),
        ),
        (design(one(2, "- it")), leave_out(2, "-")),
        (design(one(2, "2. it")), leave_out(2, "2.")),
        (design(one(2, "[2] it")), leave_out(2, "[2]")),
        (design(one(2, "[2] - **it**")), leave_out(2, "[2] -")),
        (design(one(-1, "it")), no_list.to_string()),
        (design(json!("it")), no_list.to_string()),
        (design(json!([{ "item": 2 }])), no_list.to_string()),
        (
            design(json!([{ "item": 10, "text": "it" }, { "item": 3, "text": "" }])),
            "- the plan has no item [10]\n- the new text of [3] is empty, and no change can remove an item\n\n"
                .to_string(),
        ),
    ] {
        let (direction, _, model) = asked([Ok(wrong), Ok(design(one(2, "it")))], RICH).await;
        let DirectionAnswer::Design { changes, .. } = direction.unwrap().answer else {
            panic!("{why}")
        };
        assert_eq!((changes.len(), changes[0].item, changes[0].text.as_str()), (1, 2, "it"));
        let [first, again] = model.asked().try_into().unwrap();
        let told = again.strip_prefix(&first).unwrap();
        assert!(
            told.starts_with(&format!("\n\nYour answer does not count:\n\n{why}")),
            "{why}: {told}"
        );
    }
}

#[tokio::test]
async fn only_for_a_planning_doc_the_tool_takes_changes() {
    for from_doc in [true, false] {
        let model = Model::new([Ok(design(json!([{ "item": 2, "text": "it" }])))]);
        let (mut audit, history) = (second_audit(), RepairHistory::default());
        let takes_all: TryChange<'_> = &|_| Ok(());
        let try_change = from_doc.then_some(takes_all);
        let direction = asked_about(&mut audit, &history, try_change, &model, &Desk::new([]), RICH).await;
        let DirectionAnswer::Design { changes, proof, .. } = direction.unwrap().answer else {
            panic!("no design")
        };
        assert_eq!((changes.is_empty(), proof.is_empty()), (!from_doc, !from_doc));
        let tools = model.tools.lock().unwrap();
        let fields = &tools[0].input_schema["properties"];
        assert_eq!(fields.get("changes").is_some(), from_doc, "{fields}");
        assert_eq!(fields.get("proof").is_some(), from_doc, "{fields}");
        let question = fields["question"]["description"].as_str().unwrap();
        assert_eq!(question.contains("there is no `changes`"), !from_doc, "{question}");
    }
}

/// What the plan cannot take is one of the three tries, and the Director reads why.
#[tokio::test]
async fn a_change_that_the_plan_cannot_take_is_asked_for_again() {
    let only_short: TryChange<'_> = &|changes| match changes[0].text.len() {
        0..=4 => Ok(()),
        _ => Err("[2] is a heading".to_string()),
    };
    let one = |text: &str| Ok(design(json!([{ "item": 2, "text": text }])));
    let told = "Your answer does not count:\n\n- the plan cannot take `changes`: [2] is a heading\n\n";
    let (mut audit, history) = (second_audit(), RepairHistory::default());
    let model = Model::new([one("too long"), one("fits")]);
    let direction = asked_about(&mut audit, &history, Some(only_short), &model, &Desk::new([]), RICH).await;
    let DirectionAnswer::Design { changes, .. } = direction.unwrap().answer else {
        panic!("no design")
    };
    assert_eq!(changes[0].text, "fits");
    assert!(model.asked()[1].contains(told), "{}", model.asked()[1]);

    let model = Model::new([one("too long"), one("much too long"), one("still too long")]);
    let direction = asked_about(&mut audit, &history, Some(only_short), &model, &Desk::new([]), RICH).await;
    assert!(
        matches!(&direction, Err(NoDirection::Failed(why)) if why.ends_with("the plan cannot take `changes`: [2] is a heading")),
        "{direction:?}"
    );
}
