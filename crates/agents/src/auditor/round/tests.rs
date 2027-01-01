//! What the questions about findings may cost. The looks are paid for already.

#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use context::InlineContextBuilder;
use domain::SentenceKind::Rule;
use llm::{LlmError, Message, ToolCall, ToolSchema, Usage};
use serde_json::json;

use super::*;
use crate::auditor::opinion::tests::{answer, missing};
use crate::auditor::tests::{Desk, Room};
use crate::reply::script::refused;

const OPUS: &str = "claude-opus-4-7";
const SONNET: &str = "claude-sonnet-4-6";

/// Says yes about the first finding, and keeps who was asked.
#[derive(Default)]
struct Model(Mutex<Vec<String>>);

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        tool: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.0.lock().unwrap().push(model.unwrap().to_string());
        let input = json!({ "answers": [answer(1, "yes", "sentence 2")] });
        let tool_name = tool.name;
        Ok((ToolCall { tool_name, input }, Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("only questions are left")
    }
}

/// Who is asked about a finding of `finder` after these costs, and why the Plan stalls.
async fn asked(room: &mut Room, config: &AuditConfig, finder: &str, spent: &[(&str, u64)]) -> (Vec<String>, String) {
    let audit = &mut room.audit;
    audit.findings = vec![missing(finder)];
    audit.reviewers.clear();
    audit.sentences[0].looks.clear();
    for (model, micros) in spent {
        let job = if *model == OPUS { ReviewerJob::Sentences } else { ReviewerJob::Branch };
        let entry = audit.reviewer(model, job);
        entry.spent_micros = *micros;
        entry.outcome = Some(ReviewerOutcome::Finished);
        let look = domain::AuditLook {
            model: model.to_string(),
            job,
            cut_off: None,
        };
        audit.sentences[0].looks.push(look);
    }
    let model = Model::default();
    let deps = RoundDeps {
        llm: &model,
        context: &InlineContextBuilder::new(),
        desk: &Desk::new([]),
        config,
    };
    let due = Due::of(audit, config, 0);
    assert!(due.is_open(audit) && !due.looks_begin, "{due:?}");
    let end = run_round(room.target.path(), &Room::plan(), audit, &room.checkouts, &deps, due, 0).await;
    assert_eq!(end, AuditorEnd::Ended);
    let stalls = match conclude_round(audit, config, due, None) {
        Err(Shortfall::Answers(why)) => why,
        Ok(()) => String::new(),
        other => panic!("{other:?}"),
    };
    (model.0.into_inner().unwrap(), stalls)
}

/// It is never answered with a yes or a no by the lack of money.
#[tokio::test]
async fn a_question_leaves_the_money_of_the_second_round_and_stalls_without_its_own() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let config = AuditConfig {
        reviewers: vec![OPUS.to_string()],
        replacement: SONNET.to_string(),
        ..AuditConfig::default()
    };
    let nearly_all = [(OPUS, 6_950_000)];
    let (who, why) = asked(&mut room, &config, OPUS, &nearly_all).await;
    assert!(who.is_empty(), "{who:?}");
    assert!(
        why.contains("- claude-sonnet-4-6: its money ran out") && why.contains("raise `audit.max-cost-usd`"),
        "{why}"
    );
    assert!(room.audit.findings[0].needs_opinion(), "nobody has answered");

    let more = AuditConfig {
        max_cost_usd: 11.0,
        ..config.clone()
    };
    let without_repairs = AuditConfig {
        max_repairs: 0,
        ..config
    };
    for config in [more, without_repairs] {
        let (who, why) = asked(&mut room, &config, OPUS, &nearly_all).await;
        assert_eq!((who, why), (vec![SONNET.to_string()], String::new()));
        assert!(room.audit.findings[0].blocking);
    }
}

#[tokio::test]
async fn an_answer_of_the_replacement_counts_against_its_own_limit() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let mut config = AuditConfig {
        reviewers: vec![OPUS.to_string()],
        replacement: SONNET.to_string(),
        ..AuditConfig::default()
    };
    let spent = [(SONNET, 2_450_000), (OPUS, 1_000_000)];
    let (who, why) = asked(&mut room, &config, OPUS, &spent).await;
    assert!(
        who.is_empty() && why.contains("`audit.replacement-cost-usd`"),
        "{who:?} {why}"
    );
    // The limit is for the replacement alone.
    let (who, _) = asked(&mut room, &config, SONNET, &spent).await;
    assert_eq!(who, [OPUS]);
    config.replacement_cost_usd = 3.0;
    let (who, why) = asked(&mut room, &config, OPUS, &spent).await;
    assert_eq!((who, why), (vec![SONNET.to_string()], String::new()));
}

/// Refuses every question, and keeps who was asked.
#[derive(Default)]
struct Refuses(Mutex<Vec<String>>);

impl LlmClient for Refuses {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        model: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.0.lock().unwrap().push(model.unwrap().to_string());
        Err(refused(Usage::default()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("only questions are left")
    }
}

/// A round asks before and after the look at the sentences.
#[tokio::test]
async fn a_refused_question_is_not_paid_for_again_in_the_same_run() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let config = AuditConfig {
        reviewers: vec![OPUS.to_string(), CODEX.to_string()],
        replacement: SONNET.to_string(),
        ..AuditConfig::default()
    };
    room.audit.findings = vec![missing(CODEX)];
    let model = Refuses::default();
    let plan = Room::plan();
    let round = Round {
        target: room.target.path(),
        plan: &plan,
        checkouts: &room.checkouts,
        deps: &RoundDeps {
            llm: &model,
            context: &InlineContextBuilder::new(),
            desk: &Desk::new([]),
            config: &config,
        },
        allowance: 7_000_000,
    };
    let mut asked = Vec::new();
    round.ask(&mut room.audit, &mut asked).await.unwrap();
    assert_eq!(*model.0.lock().unwrap(), [OPUS, SONNET]);

    room.audit.findings.push(missing(CODEX));
    round.ask(&mut room.audit, &mut asked).await.unwrap();
    assert_eq!(
        *model.0.lock().unwrap(),
        [OPUS, SONNET, OPUS, SONNET],
        "only for the new one"
    );
    round.ask(&mut room.audit, &mut asked).await.unwrap();
    assert_eq!(model.0.lock().unwrap().len(), 4);
    assert!(room.audit.findings.iter().all(AuditFinding::needs_opinion));
}
