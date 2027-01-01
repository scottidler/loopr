//! Who looks at what in each round, and what the questions about findings may cost.

#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use context::InlineContextBuilder;
use domain::SentenceKind::Rule;
use llm::{LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use serde_json::json;

use super::*;
use crate::auditor::opinion::tests::{answer, missing};
use crate::auditor::tests::{Desk, Room};
use crate::reply::script::refused;

const OPUS: &str = "claude-opus-4-7";
const SONNET: &str = "claude-sonnet-4-6";

/// The heading of the last change in the message of a reviewer that looks at it.
const SINCE: &str = "# The last change\n";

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
    // The looks are paid for already.
    audit.reviewer(CODEX, ReviewerJob::Branch).outcome = Some(ReviewerOutcome::Finished);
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
async fn an_answer_of_the_replacement_has_a_limit_of_its_own_beside_its_look() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let config = AuditConfig {
        reviewers: vec![OPUS.to_string()],
        replacement: SONNET.to_string(),
        ..AuditConfig::default()
    };
    // Its look has cost all of `replacement-cost-usd`.
    let spent = [(SONNET, 2_500_000), (OPUS, 1_000_000)];
    let (who, why) = asked(&mut room, &config, OPUS, &spent).await;
    assert_eq!((who, why), (vec![SONNET.to_string()], String::new()));
    assert!(room.audit.findings[0].blocking, "the finding has its answer");

    let nothing_for_answers = AuditConfig {
        answers_cost_usd: 0.05,
        ..config
    };
    let (who, why) = asked(&mut room, &nothing_for_answers, OPUS, &spent).await;
    assert!(
        who.is_empty() && why.contains("`audit.answers-cost-usd`"),
        "{who:?} {why}"
    );
    // The limit is for the replacement alone.
    let (who, _) = asked(&mut room, &nothing_for_answers, SONNET, &spent).await;
    assert_eq!(who, [OPUS]);
}

/// A change to the plan is a question too.
#[test]
fn the_answers_and_the_check_of_a_change_share_their_limit() {
    let config = AuditConfig {
        replacement: SONNET.to_string(),
        ..AuditConfig::default()
    };
    let mut audit = Audit::new(domain::PlanId::new(), 1, None, "c1".to_string());
    audit.reviewer(SONNET, ReviewerJob::Branch).spent_micros = 2_000_000;
    audit.reviewer(SONNET, ReviewerJob::Confirmation).spent_micros = 300_000;
    audit.reviewer(SONNET, ReviewerJob::Amendment).spent_micros = 400_000;
    audit.reviewer(OPUS, ReviewerJob::Sentences).spent_micros = 1_000_000;
    // $3.7 is spent, and 0.3 of the dollar for answers is left.
    assert_eq!(config.allowance_of_an_answer(&audit, SONNET, 7_000_000), 4_000_000);
    assert_eq!(config.allowance_of_an_answer(&audit, SONNET, 3_800_000), 3_800_000);
    assert_eq!(config.allowance_of_an_answer(&audit, OPUS, 7_000_000), 7_000_000);
}

/// Each conversation is one command and one report without a finding. One model can be out
/// of order.
struct Lookers {
    failing: Option<&'static str>,
    /// The model and the first message of each conversation.
    began: Mutex<Vec<(String, String)>>,
}

impl LlmClient for Lookers {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("nobody has found anything")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("only looks are due")
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        _: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        let model = model.unwrap();
        if self.failing == Some(model) {
            return Err(refused(Usage::default()));
        }
        if messages.len() > 1 {
            return Ok((asks([("report", json!({ "findings": [] }))]), Usage::default()));
        }
        let texts = messages[0].content.iter().map(|block| match block {
            MessageContent::Text { text } => text.as_str(),
            other => panic!("{other:?}"),
        });
        let began = (model.to_string(), texts.collect::<Vec<_>>().join("\n"));
        self.began.lock().unwrap().push(began);
        let look = asks([("bash", json!({ "version": "new", "command": "true" }))]);
        Ok((look, Usage::default()))
    }
}

/// A round over two goals, without Codex. `repaired`: it follows a repair of the second one.
/// Returns who began which conversation, and what the round is worth.
async fn looked(
    repaired: bool,
    due_of: fn(&Audit, &AuditConfig, u64) -> Due,
    failing: Option<&'static str>,
) -> Option<(Vec<(String, String)>, Result<Vec<String>, Shortfall>)> {
    let mut room = Room::new(&[Rule, Rule]).await?;
    let config = AuditConfig {
        reviewers: vec![OPUS.to_string()],
        replacement: SONNET.to_string(),
        ..AuditConfig::default()
    };
    let audit = &mut room.audit;
    if repaired {
        audit.round = 2;
        audit.follows = audit.base_commit.clone();
        audit.sentences[1].was_broken = true;
    }
    let model = Lookers {
        failing,
        began: Mutex::default(),
    };
    let deps = RoundDeps {
        llm: &model,
        context: &InlineContextBuilder::new(),
        desk: &Desk::new([]),
        config: &config,
    };
    let due = due_of(audit, &config, 0);
    let end = run_round(room.target.path(), &Room::plan(), audit, &room.checkouts, &deps, due, 0).await;
    assert_eq!(end, AuditorEnd::Ended);
    let worth = conclude_round(audit, &config, due, None).map(|()| audit.degraded.clone());
    Some((model.began.into_inner().unwrap(), worth))
}

/// Who began the conversations.
fn models(began: &[(String, String)]) -> Vec<&str> {
    began.iter().map(|(model, _)| model.as_str()).collect()
}

/// The first row of the table "The final audit without Codex".
#[tokio::test]
async fn in_the_first_round_the_replacement_looks_at_the_branch_and_each_goal_has_its_look() {
    let Some((began, worth)) = looked(false, Due::of, None).await else {
        return;
    };
    assert_eq!(models(&began), [SONNET, OPUS, OPUS]);
    assert!(!began[0].1.contains(SINCE), "{}", began[0].1);
    assert_eq!(worth, Ok(Vec::new()), "a full audit");

    let (began, worth) = looked(false, Due::of, Some(SONNET)).await.unwrap();
    assert_eq!(models(&began), [OPUS, OPUS]);
    let degraded = worth.unwrap();
    assert!(
        degraded.len() == 1 && degraded[0].contains(&format!("{SONNET} did not finish its look at the whole branch")),
        "{degraded:?}"
    );
}

/// The second row.
#[tokio::test]
async fn after_a_repair_the_replacement_looks_at_the_last_change_and_only_what_was_broken_has_its_look() {
    let Some((began, worth)) = looked(true, Due::of, None).await else {
        return;
    };
    assert_eq!(models(&began), [SONNET, OPUS]);
    assert!(began[0].1.contains(SINCE), "{}", began[0].1);
    assert!(began[1].1.contains("sentence 2"), "{}", began[1].1);
    assert_eq!(worth, Ok(Vec::new()));

    let (_, worth) = looked(true, Due::of, Some(SONNET)).await.unwrap();
    assert!(
        matches!(&worth, Err(Shortfall::Looks(why)) if why.contains(&format!("sentence 1 ({SONNET}: "))),
        "{worth:?}"
    );
}

/// The third row.
#[tokio::test]
async fn after_a_change_to_the_plan_everything_is_due_and_a_missing_look_at_the_branch_stalls() {
    let Some((began, worth)) = looked(false, Due::after_a_change, None).await else {
        return;
    };
    assert_eq!(models(&began), [SONNET, OPUS, OPUS]);
    assert!(!began[0].1.contains(SINCE), "{}", began[0].1);
    assert_eq!(worth, Ok(Vec::new()));

    let (began, worth) = looked(false, Due::after_a_change, Some(SONNET)).await.unwrap();
    assert_eq!(models(&began), [OPUS, OPUS]);
    assert!(
        matches!(&worth, Err(Shortfall::Looks(why)) if why.contains("the whole branch")),
        "{worth:?}"
    );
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
