//! What an answer is worth, with scripted answers that are wrong in many ways.

#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::sync::Mutex;

use context::InlineContextBuilder;
use domain::SentenceKind::Rule;
use domain::{AuditFinding, Proof, ProofRun, ProofRuns};
use llm::{FatalReason, LlmError, Message, ToolCall, Usage};

use super::*;
use crate::auditor::AuditorConfig;
use crate::auditor::tests::{Desk, Room};
use crate::reply::script::refused;

const PLAN: &str = "# Tool\n\n## Goals\n\n- It never writes **outside** of\n  its `own` folder\n- a table\n";

fn plan() -> AuditedPlan {
    AuditedPlan {
        text: PLAN.to_string(),
        numbered: PLAN.replace("- It", "- [1] It").replace("- a", "- [2] a"),
        items: vec![
            "It never writes **outside** of\nits `own` folder".to_string(),
            "a table".to_string(),
        ],
        intent: vec!["it is short".to_string()],
        intent_items: Default::default(),
        from_doc: false,
        given_up: Vec::new(),
        dismissed: Vec::new(),
    }
}

/// A no releases a proven defect. The finding is about item 2.
#[test]
fn a_no_needs_the_words_of_the_broken_item_or_the_number_of_another_one() {
    let read = |item: Value, quote: &str| {
        let mut answer = answer(1, "no", quote);
        answer["item"] = item;
        answer_about(1, Some(2), &json!({ "answers": [answer] }), &plan())
    };
    let outside = "It never writes outside of";
    for (item, quote) in [
        (Value::Null, "a table"),
        (json!(0), "`a table`"),
        (json!(2), "\"a table\""),
        (json!(1), outside),
        (json!(1), "[1] It never writes outside"),
    ] {
        assert!(!read(item.clone(), quote).unwrap().0, "{item} {quote}");
    }
    for (item, quote, why) in [
        (Value::Null, outside, "This is not in item [2]"),
        (json!(2), outside, "This is not in item [2]"),
        (json!(1), "a table", "This is not in item [1]"),
        (json!(9), "a table", "the plan has no item 9"),
        // A heading is no item.
        (json!(1), "# Tool ## Goals - It", "This is not in item [1]"),
    ] {
        let refused = read(item, quote).unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    let yes = json!({ "answers": [answer(1, "yes", outside)] });
    assert!(
        answer_about(1, Some(2), &yes, &plan()).unwrap().0,
        "it blocks, and any item can demand it"
    );
}

#[test]
fn a_quote_has_to_be_in_the_plan() {
    for quote in [
        "It never writes **outside** of\n  its `own` folder",
        "never writes outside of",
        "\"writes outside of its own folder\"",
        "[1] It never writes",
        "a table",
    ] {
        assert!(is_quote(quote, &plan()), "{quote}");
    }
    for quote in [
        "",
        "  ",
        "``",
        "It never",
        "table",
        "It must never write outside",
        "never writes outside of any folder",
        "a chair",
    ] {
        assert!(!is_quote(quote, &plan()), "{quote}");
    }
}

/// Broken on both versions, as for a feature that nobody built.
pub(crate) fn missing(found_by: &str) -> AuditFinding {
    let run = |output: &str| ProofRun {
        exit_code: 10,
        output: output.to_string(),
    };
    let runs = ProofRuns {
        not_run: None,
        runs: vec![run("none"), run("none")],
    };
    AuditFinding {
        defect: "there is no table".to_string(),
        proof: Some(Proof {
            start_command: "tool --help".to_string(),
            script: "tool | grep table || exit 10".to_string(),
            old: runs.clone(),
            new: runs,
        }),
        sentence: Some(2),
        found_by: Some(found_by.to_string()),
        ..AuditFinding::default()
    }
}

pub(crate) fn answer(finding: usize, answer: &str, quote: &str) -> Value {
    json!({ "finding": finding, "answer": answer, "quote": quote, "why": "it says so" })
}

/// Answers with its replies in order, and keeps the messages that it got.
#[derive(Default)]
struct Model {
    replies: Mutex<VecDeque<Result<Value, LlmError>>>,
    asked: Mutex<Vec<String>>,
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        user: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        assert_eq!((tool.name.as_str(), model), ("answer", Some("claude-opus-4-7")));
        self.asked.lock().unwrap().push(user.to_string());
        let input = self.replies.lock().unwrap().pop_front().expect("one call too many")?;
        let usage = Usage {
            output_tokens: 4000,
            ..Usage::default()
        };
        let call = ToolCall {
            tool_name: tool.name,
            input,
        };
        Ok((call, usage))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("the answer is a tool")
    }
}

/// Ask about the last two of three findings.
async fn asked(replies: impl IntoIterator<Item = Result<Value, LlmError>>, micros: u64) -> (Audit, Model) {
    let mut audit = Audit::new(domain::PlanId::new(), 1, None, "c1".to_string());
    audit.findings = vec![missing("codex"), missing("codex"), missing("codex")];
    let model = Model {
        replies: Mutex::new(replies.into_iter().collect()),
        ..Model::default()
    };
    let deps = AuditorDeps {
        llm: &model,
        context: &InlineContextBuilder::new(),
        desk: &Desk::new([]),
        config: AuditorConfig {
            model: "claude-opus-4-7".to_string(),
            max_rounds: 1,
            max_time: None,
            max_spent_micros: micros,
            diff_byte_cap: 1000,
        },
    };
    let end = ask_model(&plan(), &mut audit, &[1, 2], &deps).await;
    assert_eq!(end, AuditorEnd::Ended);
    assert!(model.replies.lock().unwrap().is_empty(), "replies are left");
    assert!(audit.findings[0].opinion.is_none(), "nobody asked about that one");
    (audit, model)
}

fn answers(answers: &[Value]) -> Result<Value, LlmError> {
    Ok(json!({ "answers": answers }))
}

const RICH: u64 = 10_000_000;

#[tokio::test]
async fn a_yes_and_a_no_with_their_quotes_are_opinions() {
    let mut no = answer(3, "no", "It never writes outside of its own folder");
    no["item"] = json!(1);
    let reply = answers(&[no, answer(2, "yes", " a table ")]);
    let (audit, model) = asked([reply], RICH).await;
    let opinion = |at: usize| audit.findings[at].opinion.clone().unwrap();
    assert_eq!((opinion(1).demanded, opinion(1).quote.as_str()), (true, "a table"));
    assert_eq!(
        (opinion(2).demanded, opinion(2).by.as_str()),
        (false, "claude-opus-4-7")
    );
    let entry = &audit.reviewers[0];
    assert_eq!((entry.job, entry.spent_micros), (ReviewerJob::Confirmation, 100_000));
    assert_eq!(entry.outcome, Some(ReviewerOutcome::Finished));
    let question = &model.asked.lock().unwrap()[0];
    for words in [
        "- [2] a table",
        "## Finding 2, about item [2]\n\nThe sentence:\n\n```\na table\n```",
        "tool | grep table || exit 10",
        "- On the finished branch: the sentence is broken (exit 10 and 10)",
    ] {
        assert!(question.contains(words), "{words}: {question}");
    }
    assert!(!question.contains("## Finding 1,"), "{question}");
}

/// Each of these is asked for once more, and the good answer beside it is kept.
#[tokio::test]
async fn an_answer_that_does_not_count_is_asked_for_once_more() {
    let good = || answer(2, "yes", "a table");
    let mut without_a_reason = answer(3, "no", "a table");
    without_a_reason["why"] = json!(" ");
    for (wrong, why) in [
        (json!([good()]), "finding 3: there is no answer"),
        (json!([good(), answer(3, "yes", "")]), "`quote` has to be"),
        (
            json!([good(), answer(3, "yes", "it prints a nice table")]),
            "This is not in the plan: \"it prints a nice table\"",
        ),
        (json!([good(), answer(3, "no", "table")]), "at least 4 words in a row"),
        (
            json!([good(), answer(3, "perhaps", "a table")]),
            "has to be \"yes\" or \"no\"",
        ),
        (
            json!([good(), answer(3, "yes", "a table"), answer(3, "no", "a table")]),
            "more than one answer",
        ),
        (json!([good(), without_a_reason]), "`why` is empty"),
        (
            json!([good(), answer(3, "no", "It never writes outside of")]),
            "This is not in item [2]",
        ),
    ] {
        let first = Ok(json!({ "answers": wrong }));
        let (audit, model) = asked([first, answers(&[answer(3, "no", "a table")])], RICH).await;
        let again = model.asked.lock().unwrap()[1].clone();
        assert!(again.contains(why) && !again.contains("- finding 2:"), "{why}: {again}");
        assert!(audit.findings[1].opinion.as_ref().unwrap().demanded);
        assert!(!audit.findings[2].opinion.as_ref().unwrap().demanded);
        assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::Finished));
    }
}

#[tokio::test]
async fn without_an_answer_that_counts_there_is_no_opinion() {
    let unreadable = || Ok(json!({ "answers": "yes" }));
    let (audit, _) = asked([unreadable(), unreadable()], RICH).await;
    let Some(ReviewerOutcome::Failed(why)) = &audit.reviewers[0].outcome else {
        panic!("{:?}", audit.reviewers)
    };
    assert!(why.contains("- finding 2: `answers` is not a list"), "{why}");
    assert!(audit.findings.iter().all(|f| f.opinion.is_none()));

    let no_key = LlmError::Fatal {
        reason: FatalReason::Auth("no key".to_string()),
    };
    let (audit, _) = asked([Err(no_key)], RICH).await;
    assert!(matches!(&audit.reviewers[0].outcome, Some(ReviewerOutcome::Failed(why)) if why.contains("no key")));

    // Paid for, and not asked again: the caller asks the next reviewer.
    let paid = Usage {
        output_tokens: 1_000,
        ..Usage::default()
    };
    let (audit, model) = asked([Err(refused(paid))], RICH).await;
    assert!(matches!(&audit.reviewers[0].outcome, Some(ReviewerOutcome::Failed(why)) if why.contains("refused")));
    assert_eq!(model.asked.lock().unwrap().len(), 1);
    assert!(audit.spent_micros() > 0);

    // As for two different answers in one reply.
    let twice = || {
        Err(LlmError::Fatal {
            reason: FatalReason::SchemaValidation {
                message: "more than once".to_string(),
                usage: Usage::default(),
            },
        })
    };
    let good = answers(&[answer(2, "yes", "a table"), answer(3, "yes", "a table")]);
    let (audit, model) = asked([twice(), good], RICH).await;
    assert!(model.asked.lock().unwrap()[1].contains("These answers do not count:\n\n- more than once"));
    assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::Finished));
    let (audit, _) = asked([twice(), twice()], RICH).await;
    assert!(audit.findings.iter().all(|f| f.opinion.is_none()));

    // The first call fits, and there is no money for a second one.
    let (audit, model) = asked([unreadable()], 250_000).await;
    assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::OutOfMoney));
    assert_eq!(model.asked.lock().unwrap().len(), 1);
    let (audit, model) = asked([], 100_000).await;
    assert_eq!(audit.reviewers[0].outcome, Some(ReviewerOutcome::OutOfMoney));
    assert!(model.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn nobody_is_asked_for_a_plan_that_has_left_its_audit() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    room.audit.findings = vec![missing("codex")];
    let model = Model::default();
    let deps = AuditorDeps {
        llm: &model,
        context: &InlineContextBuilder::new(),
        desk: &Desk::new([Permit::PlanLeft]),
        config: AuditorConfig {
            model: "claude-opus-4-7".to_string(),
            max_rounds: 1,
            max_time: None,
            max_spent_micros: RICH,
            diff_byte_cap: 1000,
        },
    };
    let end = ask_model(&plan(), &mut room.audit, &[0], &deps).await;
    assert_eq!(end, AuditorEnd::PlanLeft);
}

#[tokio::test]
async fn the_other_reviewer_reads_the_intent_of_the_plan() {
    let yes = [
        answer(2, "yes", "It never writes outside of its own folder"),
        answer(3, "yes", "It never writes outside of its own folder"),
    ];
    let (_, model) = asked([answers(&yes)], RICH).await;
    let told = model.asked.lock().unwrap()[0].clone();
    assert!(
        told.contains("# What this plan is for") && told.contains("- it is short"),
        "{told}"
    );
}
