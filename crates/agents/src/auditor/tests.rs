//! The reviewer with a scripted model, in the real sandbox. The model also answers
//! wrongly, not at all, or without a tool.

#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::sync::Mutex;

use context::InlineContextBuilder;
use domain::{AuditSentence, ProofVerdict};
use llm::{
    FatalReason, LlmError, Message, MessageContent, MessageRole, StopReason, ToolCall, ToolSchema, Turn, Usage, asks,
};
use serde_json::{Value, json};

use super::*;
use crate::conversation::signature::{self, after_thinking};
use crate::proof::tests::{Target, dropped_while_running, quick, runs, soon};

/// 4,000 output tokens of Opus.
const CALL_MICROS: u64 = 100_000;

/// Holds on the old code and is broken on the new one.
pub(super) const PROOF: &str = "test ! -e feature || exit 10";

type Replies = VecDeque<Result<Turn, LlmError>>;

/// Answers with its replies in order, and keeps what it was sent.
struct Model {
    replies: Mutex<Replies>,
    sent: Mutex<Vec<Vec<Message>>>,
    answers_as: Option<String>,
}

impl Model {
    fn new(replies: impl IntoIterator<Item = Turn>) -> Self {
        Self::with(replies.into_iter().map(Ok))
    }

    fn with(replies: impl IntoIterator<Item = Result<Turn, LlmError>>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            sent: Mutex::new(Vec::new()),
            answers_as: Some("claude-opus-4-7".to_string()),
        }
    }

    fn calls(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    /// The last user message of a call, the results of tools included.
    fn told(&self, call: usize) -> String {
        let sent = self.sent.lock().unwrap();
        let blocks = sent[call].last().unwrap().content.iter().map(|block| match block {
            MessageContent::Text { text } => text.clone(),
            MessageContent::ToolResult { content, .. } => content.clone(),
            other => panic!("{other:?}"),
        });
        blocks.collect::<Vec<_>>().join("\n")
    }
}

/// What the API refuses.
fn check(messages: &[Message]) {
    for (at, message) in messages.iter().enumerate() {
        let is_user = matches!(message.role, MessageRole::User);
        assert_eq!(is_user, at % 2 == 0, "user and assistant take turns");
        assert!(!message.content.is_empty());
        let asked = message.content.iter().filter_map(|block| match block {
            MessageContent::ToolUse { id, .. } => Some(id.clone()),
            _ => None,
        });
        let asked: Vec<_> = asked.collect();
        let next = messages.get(at + 1).map(|m| m.content.as_slice()).unwrap_or_default();
        let answered = next.iter().filter_map(|block| match block {
            MessageContent::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
            _ => None,
        });
        assert_eq!(asked, answered.collect::<Vec<_>>());
    }
    assert!(messages.len() % 2 == 1, "the last message is of the user");
    signature::check(messages);
}

impl LlmClient for Model {
    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        _: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        panic!("the reviewer has conversations")
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("the reviewer has conversations")
    }

    async fn converse(
        &self,
        _: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        model: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        check(messages);
        assert_eq!(model, Some("claude-opus-4-7"));
        assert_eq!(
            tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["bash", "report"]
        );
        self.sent.lock().unwrap().push(messages.to_vec());
        let reply = self.replies.lock().unwrap().pop_front();
        let usage = Usage {
            output_tokens: 4000,
            model: self.answers_as.clone(),
            ..Usage::default()
        };
        reply.expect("one call too many").map(|mut turn| {
            signature::sign(&mut turn, messages);
            (turn, usage)
        })
    }
}

/// Permits everything until its permits are used up.
pub(super) struct Desk {
    permits: Mutex<VecDeque<Permit>>,
    spent: Mutex<Vec<u64>>,
    /// How many findings each save had.
    findings: Mutex<Vec<usize>>,
}

impl Desk {
    pub(super) fn new(permits: impl IntoIterator<Item = Permit>) -> Self {
        Self {
            permits: Mutex::new(permits.into_iter().collect()),
            spent: Mutex::default(),
            findings: Mutex::default(),
        }
    }

    /// What the audit had spent at each save.
    pub(super) fn spent(&self) -> Vec<u64> {
        self.spent.lock().unwrap().clone()
    }

    /// How many findings the last save had.
    pub(super) fn last_findings(&self) -> usize {
        self.findings.lock().unwrap().last().copied().unwrap_or_default()
    }
}

impl AuditDesk for Desk {
    async fn permit(&self) -> Permit {
        self.permits.lock().unwrap().pop_front().unwrap_or(Permit::Granted)
    }

    async fn save(&self, audit: &mut Audit) -> Result<(), String> {
        self.spent.lock().unwrap().push(audit.spent_micros());
        self.findings.lock().unwrap().push(audit.findings.len());
        Ok(())
    }
}

fn bash(command: &str) -> Turn {
    asks([("bash", json!({ "version": "new", "command": command }))])
}

fn report(findings: Value) -> Turn {
    asks([("report", json!({ "findings": findings }))])
}

pub(super) fn finding(script: &str) -> Value {
    json!({ "sentence": 1, "defect": format!("shown by {script}"), "start_command": "true", "script": script })
}

fn says(text: &str, stop_reason: StopReason) -> Turn {
    Turn {
        content: vec![MessageContent::Text { text: text.to_string() }],
        stop_reason,
    }
}

fn sentences(kinds: &[SentenceKind]) -> Vec<AuditSentence> {
    let numbered = kinds.iter().enumerate();
    let sentences = numbered.map(|(at, kind)| AuditSentence {
        number: at + 1,
        kind: *kind,
        heading: "Goals".to_string(),
        text: format!("sentence {}", at + 1),
        looks: Vec::new(),
        unseen: None,
        was_broken: false,
    });
    sentences.collect()
}

/// One target with its checkouts, and an audit of some sentences.
pub(super) struct Room {
    pub(super) target: Target,
    pub(super) checkouts: Checkouts,
    pub(super) audit: Audit,
    max_rounds: u32,
    max_time: Option<Duration>,
    max_spent_micros: u64,
}

impl Room {
    pub(super) async fn new(kinds: &[SentenceKind]) -> Option<Self> {
        let target = Target::new()?;
        let checkouts = target.checkouts(quick(&[])).await;
        let mut audit = target.audit.clone();
        audit.sentences = sentences(kinds);
        Some(Self {
            target,
            checkouts,
            audit,
            max_rounds: 20,
            max_time: None,
            max_spent_micros: 10_000_000,
        })
    }

    pub(super) fn plan() -> AuditedPlan {
        AuditedPlan {
            text: "- sentence 1".to_string(),
            numbered: "- [1] sentence 1".to_string(),
            items: (1..=9).map(|number| format!("sentence {number}")).collect(),
            intent: vec!["it is short".to_string()],
            intent_items: Default::default(),
            given_up: Vec::new(),
            dismissed: Vec::new(),
        }
    }

    async fn run_at(&mut self, model: &Model, desk: &Desk) -> AuditorEnd {
        self.run_job(model, desk, ReviewerJob::Sentences).await
    }

    async fn run_job(&mut self, model: &Model, desk: &Desk, job: ReviewerJob) -> AuditorEnd {
        let deps = AuditorDeps {
            llm: model,
            context: &InlineContextBuilder::new(),
            desk,
            config: AuditorConfig {
                model: "claude-opus-4-7".to_string(),
                max_rounds: self.max_rounds,
                max_time: self.max_time,
                max_spent_micros: self.max_spent_micros,
                diff_byte_cap: 100_000,
            },
        };
        let (target, plan, audit) = (self.target.path(), Self::plan(), &mut self.audit);
        if job.is_at_once() {
            run_branch_auditor(target, &plan, audit, &self.checkouts, &deps).await
        } else {
            run_auditor(target, &plan, audit, &self.checkouts, &deps).await
        }
    }

    /// With nothing in its way.
    async fn run(&mut self, model: &Model) -> ReviewerOutcome {
        assert_eq!(self.run_at(model, &Desk::new([])).await, AuditorEnd::Ended);
        assert!(model.replies.lock().unwrap().is_empty(), "replies are left");
        self.audit.reviewers[0].outcome.clone().unwrap()
    }

    /// One look at the whole branch, with nothing in its way.
    async fn run_branch(&mut self, model: &Model) -> ReviewerOutcome {
        let end = self.run_job(model, &Desk::new([]), ReviewerJob::Branch).await;
        assert_eq!(end, AuditorEnd::Ended);
        assert!(model.replies.lock().unwrap().is_empty(), "replies are left");
        let entry = self.audit.reviewer("claude-opus-4-7", ReviewerJob::Branch);
        entry.outcome.clone().unwrap()
    }

    /// The limits of the looks at a sentence.
    pub(super) fn looks(&self, at: usize) -> Vec<Option<&str>> {
        let looks = self.audit.sentences[at].looks.iter();
        looks.map(|look| look.cut_off.as_deref()).collect()
    }

    fn unseen(&self, at: usize) -> &str {
        self.audit.sentences[at].unseen.as_deref().unwrap()
    }

    pub(super) fn verdicts(&self) -> Vec<(ProofVerdict, ProofVerdict)> {
        let proofs = self.audit.findings.iter().map(|f| f.proof.as_ref().unwrap());
        proofs.map(|p| (p.old.verdict(), p.new.verdict())).collect()
    }
}

use SentenceKind::{Amended, Criterion, Decision, Rule};
pub(super) const BROKEN: (ProofVerdict, ProofVerdict) = (ProofVerdict::Holds, ProofVerdict::Broken);

#[test]
fn rules_are_alone_and_others_are_in_groups_of_one_kind() {
    let kinds = [&[Rule; 2][..], &[Decision; 7], &[Criterion; 2]].concat();
    let mut audit = Audit::new(domain::PlanId::new(), 1, None, "c1".to_string());
    audit.sentences = sentences(&kinds);
    let expected: Vec<Vec<usize>> = vec![vec![0], vec![1], vec![2, 3, 4, 5, 6], vec![7, 8], vec![9, 10]];
    assert_eq!(groups(&audit), expected);
    for seen in [0, 3, 9] {
        audit.sentences[seen].looks.push(AuditLook {
            model: "opus".to_string(),
            job: ReviewerJob::Sentences,
            cut_off: None,
        });
    }
    assert_eq!(groups(&audit), [vec![1], vec![2, 4, 5, 6, 7], vec![8], vec![10]]);
    audit.sentences = sentences(&[Amended; 2]);
    assert_eq!(groups(&audit), [[0], [1]], "a changed item is alone too");
}

#[tokio::test]
async fn every_group_has_its_own_conversation_and_folder() {
    let Some(mut room) = Room::new(&[Rule, Decision, Decision]).await else {
        return;
    };
    let model = Model::new([
        bash("cat feature > mine; ls ../other"),
        bash("ls; exit 3"),
        report(json!([finding(PROOF)])),
        bash("ls"),
        report(json!([])),
    ]);
    let desk = Desk::new([]);
    assert_eq!(room.run_at(&model, &desk).await, AuditorEnd::Ended);
    assert_eq!(room.audit.reviewers[0].outcome, Some(ReviewerOutcome::Finished));

    let first = model.told(0);
    assert!(first.contains("- [1] sentence 1") && first.contains("+text") && first.contains("You have 20 rounds"));
    assert!(first.contains("\n## [1] Goals") && !first.contains("## [2]"), "{first}");
    assert_eq!(model.told(1), "exit 0\nprogram\n");
    assert_eq!(model.told(2), "exit 3\nfeature\nmine\nprogram\n");
    let second = model.told(3);
    assert!(second.contains("\n## [2] Goals") && second.contains("\n## [3] Goals") && !second.contains("## [1]"));
    assert_eq!(model.told(4), "exit 0\nfeature\nprogram\n", "it is another folder");

    for at in 0..3 {
        assert_eq!(room.looks(at), [None], "{at}");
    }
    assert_eq!(room.verdicts(), [BROKEN]);
    let found = &room.audit.findings[0];
    assert_eq!(
        (found.sentence, found.found_by.as_deref()),
        (Some(1), Some("claude-opus-4-7"))
    );
    assert!(!found.blocking);

    // After every call, with every finding, and after every conversation.
    let calls = [1, 2, 3, 3, 3, 4, 5, 5, 5].map(|calls| calls * CALL_MICROS);
    assert_eq!(*desk.spent.lock().unwrap(), calls);
}

#[tokio::test]
async fn the_reviewer_reads_the_intent_of_the_plan() {
    let Some(mut room) = Room::new(&[SentenceKind::Rule]).await else {
        return;
    };
    let model = Model::new([bash("true"), report(json!([]))]);
    room.run(&model).await;
    let told = model.told(0);
    assert!(
        told.contains("# What this plan is for") && told.contains("- it is short"),
        "{told}"
    );
}

#[tokio::test]
async fn a_proof_that_could_not_tell_goes_back_once() {
    let Some(mut room) = Room::new(&[Rule, Rule, Rule]).await else {
        return;
    };
    let undecided = finding("echo no input; exit 7");
    let instead_of = |number: usize, script: &str| {
        let mut repaired = finding(script);
        repaired["repairs"] = json!(number);
        repaired
    };
    let model = Model::new([
        // Repaired, with all of the report sent again.
        report(json!([finding(PROOF), undecided])),
        bash("true"),
        report(json!([
            finding(PROOF),
            instead_of(2, "test ! -e feature || exit 10; true")
        ])),
        // Left out.
        report(json!([undecided])),
        report(json!([])),
        // Not better, and a number that did not go back.
        report(json!([undecided])),
        report(json!([instead_of(4, "exit 8"), instead_of(1, "exit 9")])),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    let told = model.told(1);
    assert!(
        told.contains("You get one more try") && told.contains("```\nno input\n```"),
        "{told}"
    );
    assert_eq!(told.matches("## Finding ").count(), 1, "the other one is recorded");
    assert!(told.contains("## Finding 2, about item 1\n"), "{told}");
    let undecided = (ProofVerdict::CouldNotTell, ProofVerdict::CouldNotTell);
    assert_eq!(room.verdicts(), [BROKEN, BROKEN, undecided, undecided, undecided]);
    let defects: Vec<&str> = room.audit.findings[2..].iter().map(|f| f.defect.as_str()).collect();
    assert_eq!(
        defects,
        ["shown by echo no input; exit 7", "shown by exit 8", "shown by exit 9"]
    );
}

/// It is broken on the merged branch, and only its run on the old code says nothing. The
/// Plan is asked about it, whatever the reviewer does then.
#[tokio::test]
async fn a_defect_that_is_proven_on_the_new_code_survives_its_repair() {
    // The old code has no `feature`, so it cannot start there.
    let mut started = finding("exit 10");
    started["start_command"] = json!("test -e feature");
    let instead = |script: &str| {
        let mut repaired = finding(script);
        repaired["repairs"] = json!(1);
        report(json!([repaired]))
    };
    let open = (ProofVerdict::CouldNotTell, ProofVerdict::Broken);
    let could_not_tell = (ProofVerdict::CouldNotTell, ProofVerdict::CouldNotTell);
    let holds = (ProofVerdict::Holds, ProofVerdict::Holds);
    for (second, expected) in [
        (report(json!([])), vec![open]),
        (instead("exit 0"), vec![open, holds]),
        (instead("exit 7"), vec![open, could_not_tell]),
        (instead(PROOF), vec![BROKEN]),
        (says("No.", StopReason::Refusal), vec![open]),
    ] {
        let Some(mut room) = Room::new(&[Rule]).await else {
            return;
        };
        room.run(&Model::new([report(json!([started])), second])).await;
        assert_eq!(room.verdicts(), expected);
        let first = &room.audit.findings[0];
        assert!(first.needs_opinion() || expected == [BROKEN], "{first:?}");
    }
}

/// The daemon can end while the reviewer repairs another proof.
#[tokio::test]
async fn what_is_proven_is_saved_before_anything_is_asked_again() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let model = Model::new([report(json!([finding(PROOF), finding("exit 7")]))]);
    let desk = Desk::new([Permit::Granted, Permit::PlanLeft]);
    assert_eq!(room.run_at(&model, &desk).await, AuditorEnd::PlanLeft);
    assert_eq!(desk.last_findings(), 2);
    assert_eq!(room.verdicts()[0], BROKEN);
}

#[tokio::test]
async fn a_finding_that_cannot_be_read_leaves_the_others_and_is_asked_for_again() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let mut nameless = finding("test ! -e feature || exit 10; true");
    nameless["defect"] = json!(" ");
    let mut without_a_proof = finding("");
    without_a_proof["defect"] = json!("items 1 and 2 contradict each other");
    let model = Model::new([
        report(json!([finding(PROOF), nameless, without_a_proof])),
        report(json!([nameless])),
        report(json!([finding("test ! -e feature || exit 10; true")])),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    for call in [1, 2] {
        let told = model.told(call);
        assert!(
            told.contains("cannot be read") && told.contains("has an empty `defect`"),
            "{told}"
        );
    }
    assert!(model.told(1).contains("finding 2 has") && !model.told(1).contains("one more try"));
    let proofs: Vec<bool> = room.audit.findings.iter().map(|f| f.proof.is_some()).collect();
    assert_eq!(proofs, [true, false, true]);
    assert_eq!(room.audit.findings[1].defect, "items 1 and 2 contradict each other");
}

#[tokio::test]
async fn at_its_limit_it_reports_what_it_has() {
    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    room.max_rounds = 3;
    let mut repaired = finding(PROOF);
    repaired["repairs"] = json!(2);
    let model = Model::new([
        bash("true"),
        bash("true"),
        report(json!([finding(PROOF)])),
        // The second try has its rounds, also when the first one was the last.
        bash("true"),
        bash("true"),
        report(json!([finding("exit 7")])),
        bash("echo again"),
        report(json!([repaired])),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    assert!(
        !model.told(1).contains("last round")
            && model
                .told(2)
                .ends_with("This is your last round. Call `report` now with what you have proven.")
    );
    assert_eq!(room.looks(0), [Some("it used all its 3 rounds")]);
    assert!(!model.told(6).contains("last round"));
    assert_eq!(model.told(7), "exit 0\nagain\n");
    assert_eq!(room.looks(1), [None]);
    assert_eq!(room.verdicts(), [BROKEN, BROKEN]);
}

/// After a repair, one reviewer looks at that change alone, and the others only at the
/// sentences that were broken.
#[tokio::test]
async fn a_later_round_shows_the_last_change_and_asks_about_broken_sentences() {
    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    let follows = room.audit.head_commit.clone();
    let head = room.target.commit("repair");
    room.audit.head_commit = head.clone();
    room.audit.follows = Some(follows.clone());
    room.audit.sentences[1].was_broken = true;
    let looks_and_reports = || [bash("true"), report(json!([]))];
    let model = Model::new([looks_and_reports(), looks_and_reports()].concat());
    let end = room.run_job(&model, &Desk::new([]), ReviewerJob::Branch).await;
    assert_eq!(end, AuditorEnd::Ended);
    let told = model.told(0);
    let (_, change) = told.split_once("# The last change").unwrap();
    assert!(change.contains("b/repair") && !change.contains("b/feature"), "{change}");
    assert!(told.contains(&format!("`git diff {follows} {head}`")), "{told}");
    assert_eq!(room.audit.reviewers[0].job, ReviewerJob::Fix);
    assert!(room.audit.sentences.iter().all(|s| s.looks[0].job == ReviewerJob::Fix));

    assert_eq!(room.run_at(&model, &Desk::new([])).await, AuditorEnd::Ended);
    assert!(model.replies.lock().unwrap().is_empty());
    let told = model.told(2);
    assert!(told.contains("## [2]") && !told.contains("## [1]"), "{told}");
    assert!(
        told.contains("b/feature") && told.contains("b/repair"),
        "it sees all of the branch"
    );
    assert_eq!((room.looks(0).len(), room.looks(1).len()), (1, 2));
}

/// Without a report, nobody knows whether it has looked.
#[tokio::test]
async fn a_reviewer_that_never_reports_has_not_looked() {
    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    room.max_rounds = 2;
    let model = Model::new([
        bash("true"),
        bash("true"),
        bash("true"),
        // Its first report counts when no second one comes.
        report(json!([finding("exit 7")])),
        bash("true"),
        bash("true"),
        bash("true"),
        bash("true"),
        bash("true"),
        bash("true"),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    assert!(model.told(2).contains("`bash` did not run"));
    assert_eq!(
        room.unseen(0),
        "it used all its 2 rounds, and no report of it could be read"
    );
    assert!(room.looks(0).is_empty());
    assert_eq!(room.looks(1), [Some("it used all its 6 rounds")]);
    assert_eq!(room.audit.findings.len(), 1);
}

#[tokio::test]
async fn the_money_ends_the_audit_in_the_middle_of_a_sentence() {
    let Some(mut room) = Room::new(&[Rule, Rule, Rule]).await else {
        return;
    };
    room.max_spent_micros = 8 * CALL_MICROS;
    let model = Model::new([
        bash("true"),
        report(json!([])),
        bash("true"),
        bash("true"),
        bash("true"),
        report(json!([finding(PROOF)])),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::OutOfMoney);
    assert!(!model.told(4).contains("last round") && model.told(5).contains("last round"));
    assert_eq!(room.audit.spent_micros(), 6 * CALL_MICROS);
    assert_eq!(room.looks(0), [None]);
    assert!(room.unseen(1).contains("the money of the audit ran out"));
    assert!(room.looks(1).is_empty() && room.looks(2).is_empty());
    assert_eq!(room.audit.findings.len(), 1, "what it had is kept");

    // The same money again: not a single call. More of it: it goes on.
    assert_eq!(room.run(&Model::new([])).await, ReviewerOutcome::OutOfMoney);
    room.max_spent_micros = 20 * CALL_MICROS;
    let model = Model::new([bash("true"), report(json!([])), bash("true"), report(json!([]))]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    assert!(model.told(0).contains("\n## [2] Goals"));
    assert_eq!(
        (room.looks(0), room.looks(1), room.looks(2)),
        (vec![None], vec![None], vec![None])
    );
    assert_eq!(room.audit.sentences[1].unseen, None);
    assert_eq!(
        (room.audit.spent_micros(), room.audit.reviewers.len()),
        (10 * CALL_MICROS, 1)
    );
}

/// A call that is dearer than the ones before can use up what was left for the report.
#[tokio::test]
async fn no_call_begins_without_the_money_for_it() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    room.max_spent_micros = 5 * CALL_MICROS;
    // Its answer is in the next request, and nothing of that is in the cache.
    let model = Model::new([bash("true"), bash("head -c 19000 /dev/zero | tr '\\0' x"), bash("true")]);
    let desk = Desk::new([]);
    assert_eq!(room.run_at(&model, &desk).await, AuditorEnd::Ended);
    assert_eq!(room.audit.reviewers[0].outcome, Some(ReviewerOutcome::OutOfMoney));
    assert!(room.audit.spent_micros() <= room.max_spent_micros);
    assert!(room.looks(0).is_empty());
}

#[tokio::test]
async fn a_reply_that_makes_no_sense_costs_a_round_and_no_more() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let mut cut_off = report(json!([finding(PROOF)]));
    cut_off.stop_reason = StopReason::MaxTokens;
    let two_reports = asks([
        ("report", json!({ "findings": "none" })),
        ("report", json!({ "findings": [] })),
    ]);
    let model = Model::new([
        says("Everything is fine.", StopReason::EndTurn),
        asks([
            ("read", json!({ "path": "feature" })),
            ("bash", json!({ "command": "ls" })),
        ]),
        asks([("bash", json!("{\"version"))]),
        cut_off,
        says(" ", StopReason::EndTurn),
        two_reports,
        bash("true"),
        report(json!([])),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    for (call, words) in [
        (1, "You stopped without a report"),
        (2, "There is no tool `read`"),
        (2, "`bash` did not run: `version` has to be"),
        (3, "`bash` did not run: `version` has to be"),
        (4, "cut off at the limit of 4000 output tokens"),
        (5, "You stopped without a report"),
        (6, "The report cannot be read: `findings` is not a list"),
        (6, "Only the first report of a reply is read"),
    ] {
        assert!(model.told(call).contains(words), "{call}: {}", model.told(call));
    }
    assert_eq!(room.looks(0), [None]);
    assert!(room.audit.findings.is_empty());
}

#[tokio::test]
async fn a_reviewer_that_only_thinks_is_told_and_goes_on() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let only_thinking = |stop_reason| {
        after_thinking(Turn {
            content: Vec::new(),
            stop_reason,
        })
    };
    let model = Model::new([
        after_thinking(bash("true")),
        only_thinking(StopReason::MaxTokens),
        only_thinking(StopReason::EndTurn),
        after_thinking(report(json!([]))),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    let sizes: Vec<usize> = model.sent.lock().unwrap().iter().map(Vec::len).collect();
    assert_eq!(sizes, [1, 3, 3, 3], "such a reply adds no message");
    assert!(model.told(2).contains("cut off at the limit of 4000 output tokens"));
    assert!(model.told(3).contains("You stopped without a report"));
}

#[tokio::test]
async fn an_empty_report_without_a_look_is_no_look() {
    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    let model = Model::new([
        report(json!([])),
        report(json!([])),
        report(json!([])),
        bash("true"),
        report(json!([])),
    ]);
    assert_eq!(room.run(&model).await, ReviewerOutcome::Finished);
    assert!(model.told(1).contains("you have not run a single command"));
    assert!(room.unseen(0).contains("without running a command"));
    assert!(room.looks(0).is_empty());
    assert_eq!(room.looks(1), [None]);
}

#[tokio::test]
async fn a_refusal_costs_its_sentence_and_an_error_ends_the_reviewer() {
    let Some(mut room) = Room::new(&[Rule, Rule, Rule]).await else {
        return;
    };
    let auth = LlmError::Fatal {
        reason: FatalReason::Auth("no key".to_string()),
    };
    let model = Model::with([
        Ok(says("No.", StopReason::Refusal)),
        Ok(bash("true")),
        Ok(report(json!([]))),
        Err(auth),
    ]);
    let ReviewerOutcome::Failed(why) = room.run(&model).await else {
        panic!("it finished")
    };
    assert!(
        why.contains("the model did not answer") && why.contains("no key"),
        "{why}"
    );
    assert!(room.unseen(0).contains("refused"));
    assert_eq!(room.looks(1), [None], "it is kept");
    assert_eq!(room.audit.unseen().count(), 2);
}

#[tokio::test]
async fn it_asks_before_every_call() {
    for (answer, end) in [
        (Permit::PlanLeft, AuditorEnd::PlanLeft),
        (
            Permit::Refused("too much".to_string()),
            AuditorEnd::Stopped("too much".to_string()),
        ),
    ] {
        let Some(mut room) = Room::new(&[Rule]).await else {
            return;
        };
        let model = Model::new([bash("true")]);
        assert_eq!(room.run_at(&model, &Desk::new([Permit::Granted, answer])).await, end);
        assert_eq!(model.calls(), 1);
        assert_eq!(room.audit.reviewers[0].outcome, None, "it goes on later");
    }
}

/// The API answers with a dated name.
#[tokio::test]
async fn an_answer_without_a_price_costs_what_was_asked_for() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let mut model = Model::new([bash("true"), report(json!([]))]);
    model.answers_as = Some("claude-opus-4-7-20260101".to_string());
    room.run(&model).await;
    assert_eq!(room.audit.spent_micros(), 2 * CALL_MICROS);
}

// ---------- The whole branch ----------

#[tokio::test]
async fn a_look_at_the_whole_branch_counts_for_every_sentence() {
    let Some(mut room) = Room::new(&[Rule, Decision]).await else {
        return;
    };
    let model = Model::new([bash("cat feature"), report(json!([finding(PROOF)]))]);
    assert_eq!(room.run_branch(&model).await, ReviewerOutcome::Finished);
    let first = model.told(0);
    assert!(first.contains("- [1] sentence 1") && first.contains("+text"), "{first}");
    assert!(!first.contains("# Your sentences"), "it has no sentences of its own");
    assert_eq!((room.looks(0), room.looks(1)), (vec![None], vec![None]));
    assert_eq!(room.verdicts(), [BROKEN]);
    assert_eq!(room.audit.unseen().count(), 0);

    // The other reviewer looks at each of them all the same.
    let model = Model::new([bash("true"), report(json!([])), bash("true"), report(json!([]))]);
    assert_eq!(room.run_at(&model, &Desk::new([])).await, AuditorEnd::Ended);
    let jobs = |at: usize| room.audit.sentences[at].looks.iter().map(|l| l.job).collect::<Vec<_>>();
    assert_eq!(jobs(0), [ReviewerJob::Branch, ReviewerJob::Sentences]);
    assert_eq!(jobs(1), [ReviewerJob::Branch, ReviewerJob::Sentences]);
    let spent: Vec<_> = room.audit.reviewers.iter().map(|r| r.spent_micros).collect();
    assert_eq!(spent, [2 * CALL_MICROS, 4 * CALL_MICROS]);
}

#[tokio::test]
async fn a_look_at_the_branch_that_was_cut_off_counts_only_for_what_it_reported() {
    let cut = |room: &Room| (room.looks(0).len(), room.looks(1).len());
    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    room.max_rounds = 2;
    let model = Model::new([bash("true"), report(json!([finding(PROOF)]))]);
    let why = "it used all its 2 rounds";
    assert_eq!(room.run_branch(&model).await, ReviewerOutcome::CutOff(why.to_string()));
    assert_eq!((room.looks(0), cut(&room)), (vec![Some(why)], (1, 0)));

    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    room.max_time = Some(Duration::ZERO);
    let model = Model::new([bash("true"), report(json!([]))]);
    let why = "it used all its 0 seconds".to_string();
    assert_eq!(room.run_branch(&model).await, ReviewerOutcome::CutOff(why));
    assert!(model.told(1).contains("last round"));
    assert_eq!(cut(&room), (0, 0));

    let Some(mut room) = Room::new(&[Rule, Rule]).await else {
        return;
    };
    room.max_spent_micros = 4 * CALL_MICROS;
    let model = Model::new([bash("true"), report(json!([finding(PROOF)]))]);
    assert_eq!(room.run_branch(&model).await, ReviewerOutcome::OutOfMoney);
    assert_eq!((cut(&room), room.audit.findings.len()), ((1, 0), 1));
    // Not enough for another one.
    assert_eq!(room.run_branch(&Model::new([])).await, ReviewerOutcome::OutOfMoney);
}

#[tokio::test]
async fn a_reviewer_of_the_branch_without_a_report_has_failed() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let model = Model::new([says("No.", StopReason::Refusal)]);
    let ReviewerOutcome::Failed(why) = room.run_branch(&model).await else {
        panic!("it finished")
    };
    assert!(why.contains("refused"), "{why}");
    assert!(room.looks(0).is_empty());
}

#[tokio::test]
async fn a_dropped_reviewer_ends_its_processes() {
    let Some(mut room) = Room::new(&[Rule]).await else {
        return;
    };
    let seconds = format!("60.{}", uuid::Uuid::now_v7().as_u128() % 1_000_000_007);
    let marker = format!("sleep\0{seconds}");
    let model = Model::new([bash(&format!("setsid sleep {seconds} & wait"))]);
    dropped_while_running(&marker, room.run_at(&model, &Desk::new([]))).await;
    assert!(soon(|| !runs(&marker)).await, "the command is still running");
    let Room { target, checkouts, .. } = room;
    drop(checkouts);
    assert!(soon(|| target.folders() == 0).await, "its folder is still there");
}

/// 2,000 bytes are 1,000 tokens written to the cache, and the reply has 8,000.
#[test]
fn what_a_call_can_cost_counts_two_bytes_to_a_token_and_a_long_reply() {
    assert_eq!(super::look::reserve("claude-opus-5-6", 2_000), 5_000 + 160_000);
}
