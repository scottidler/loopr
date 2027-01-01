//! The question to the Director after a repair of the final audit that failed.

use domain::{
    Audit, AuditFinding, BundleId, Direction, DirectionAnswer, FailureCause, ProofRuns, ProofVerdict, Review,
    ReviewIssue, Severity, Work,
};
use llm::Message;
use serde::Serialize;
use tracing::instrument;

use crate::implementer::{CHARS_PER_TOKEN, InlineContextBuilder};
use crate::{AssembledContext, AuditChanges, Block, ContextError, intent_block};

/// What `build_for_direction` tells the Director.
#[derive(Debug, Clone)]
pub struct DirectionRequest<'a> {
    /// The plan, with a number in front of each item.
    pub plan: &'a str,
    /// The items of the Intent of the plan. Empty without one.
    pub intent: &'a [String],
    /// The text of each item. `[N]` is `items[N - 1]`.
    pub items: &'a [String],
    /// The one that is asked about. It is finished, and it blocks.
    pub audit: &'a Audit,
    pub history: &'a RepairHistory<'a>,
}

/// What the audits and the repairs of a Plan have left behind, apart from the audit that
/// is asked about.
#[derive(Debug, Clone, Default)]
pub struct RepairHistory<'a> {
    /// The audits before it, the first round first.
    pub earlier: Vec<EarlierAudit<'a>>,
    /// The oldest first.
    pub given_up: Vec<GivenUpRepair<'a>>,
    /// What a repair may change beside the tests, in the form of `Work.files`: the files
    /// of all Works of the Plan. Empty when one of them may change every file.
    pub allowed_files: Vec<String>,
    /// How many repairs can still be ordered, the next one included.
    pub repairs_left: u32,
    pub max_repairs: u32,
}

#[derive(Debug, Clone)]
pub struct EarlierAudit<'a> {
    pub audit: &'a Audit,
    /// From its commit to the one of the next audit.
    pub changes: AuditChanges,
}

/// A repair that ended without a merge.
#[derive(Debug, Clone)]
pub struct GivenUpRepair<'a> {
    pub work: &'a Work,
    /// The last review of each of its Bundles.
    pub reviews: &'a [Review],
    pub last_bundle: LastBundle,
}

/// The code of the last Bundle of a repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastBundle {
    /// No attempt came that far.
    None,
    /// Its commit does not exist any more.
    Gone,
    Changes(AuditChanges),
}

#[derive(Serialize)]
struct RoundsCtx<'a> {
    intent: Option<Block>,
    plan: Block,
    audits: Vec<AuditCtx<'a>>,
    changes: Vec<ChangesCtx>,
    given_up: Vec<GivenUpCtx<'a>>,
    directions: Vec<DirectionCtx<'a>>,
    allowed_files: &'a [String],
    last_round: u32,
    open_findings: Vec<usize>,
    open_checks: Vec<&'a str>,
    repairs_left: u32,
    max_repairs: u32,
}

#[derive(Serialize)]
struct AuditCtx<'a> {
    round: u32,
    commit: &'a str,
    findings: Vec<FindingCtx>,
    red_checks: Vec<CheckCtx>,
}

#[derive(Serialize)]
struct FindingCtx {
    number: usize,
    status: String,
    sentence_number: Option<usize>,
    sentence: Option<Block>,
    repeats: Option<RepeatsCtx>,
    defect: Block,
    proof: Option<ProofCtx>,
}

/// The finding of an earlier audit in this message that has the defect and the script.
#[derive(Serialize)]
struct RepeatsCtx {
    round: u32,
    finding: usize,
}

#[derive(Serialize)]
struct ProofCtx {
    start_command: Block,
    script: Block,
    old: Vec<Block>,
    new: Vec<Block>,
}

#[derive(Serialize)]
struct CheckCtx {
    command: Block,
    exit_code: i32,
    output: Block,
}

#[derive(Serialize)]
struct ChangesCtx {
    from: u32,
    to: u32,
    change: Block,
}

#[derive(Serialize)]
struct GivenUpCtx<'a> {
    id: &'a str,
    ordered: String,
    attempts: Vec<AttemptCtx>,
    code: Block,
}

#[derive(Serialize)]
struct AttemptCtx {
    heading: String,
    reason: Block,
    issues: Vec<Block>,
}

#[derive(Serialize)]
struct DirectionCtx<'a> {
    number: usize,
    round: u32,
    answer: &'static str,
    cause: Block,
    guidance: Option<Block>,
    files: &'a [String],
    question: Option<Block>,
    changes: Vec<ChangeCtx>,
    proof: Option<Block>,
}

#[derive(Serialize)]
struct ChangeCtx {
    item: usize,
    text: Block,
}

impl InlineContextBuilder {
    #[instrument(
        name = "context.build_for_direction",
        level = "debug",
        skip_all,
        fields(
            role = "director",
            audit_id = %request.audit.id,
            earlier = request.history.earlier.len(),
            given_up = request.history.given_up.len(),
            token_estimate = tracing::field::Empty,
        ),
        err,
    )]
    pub(crate) fn direction_impl(&self, request: &DirectionRequest<'_>) -> Result<AssembledContext, ContextError> {
        let history = request.history;
        let mut audits: Vec<&Audit> = history.earlier.iter().map(|e| e.audit).collect();
        audits.push(request.audit);
        let changes = history.earlier.iter().zip(&audits[1..]);
        let message = RoundsCtx {
            intent: intent_block(request.intent),
            plan: fenced(request.plan),
            audits: audits
                .iter()
                .map(|audit| shown(audit, &audits, request.items))
                .collect(),
            changes: changes
                .map(|(earlier, next)| ChangesCtx {
                    from: earlier.audit.round,
                    to: next.round,
                    change: change(&earlier.changes),
                })
                .collect(),
            given_up: history
                .given_up
                .iter()
                .map(|repair| given_up(repair, &audits))
                .collect(),
            directions: audits.iter().flat_map(|audit| directions(audit)).collect(),
            allowed_files: &history.allowed_files,
            last_round: request.audit.round,
            open_findings: request
                .audit
                .numbered_open_findings()
                .map(|(number, _)| number)
                .collect(),
            open_checks: request.audit.red_checks().map(|c| c.command.as_str()).collect(),
            repairs_left: history.repairs_left,
            max_repairs: history.max_repairs,
        };
        let system_prompt = self
            .loader
            .render("agents/director/answer.pmt", &serde_json::json!({}))?;
        let message = self.loader.render("agents/director/history.pmt", &message)?;
        let token_estimate = (system_prompt.len() + message.len()) / CHARS_PER_TOKEN;
        tracing::Span::current().record("token_estimate", token_estimate);
        Ok(AssembledContext {
            system_prompt,
            messages: vec![Message::user(message)],
            token_estimate,
        })
    }
}

fn shown<'a>(audit: &'a Audit, audits: &[&Audit], items: &[String]) -> AuditCtx<'a> {
    let findings = (1..).zip(&audit.findings);
    let checks = audit.red_checks().map(|check| CheckCtx {
        command: fenced(&check.command),
        exit_code: check.exit_code,
        output: fenced(&check.output),
    });
    AuditCtx {
        round: audit.round,
        commit: &audit.head_commit,
        findings: findings
            .map(|(number, found)| finding(number, found, audits, items))
            .collect(),
        red_checks: checks.collect(),
    }
}

fn finding(number: usize, finding: &AuditFinding, audits: &[&Audit], items: &[String]) -> FindingCtx {
    let sentence = finding
        .sentence
        .and_then(|s| s.checked_sub(1))
        .and_then(|at| items.get(at));
    let proof = finding.proof.as_ref().map(|proof| ProofCtx {
        start_command: fenced(&proof.start_command),
        script: fenced(&proof.script),
        old: runs(&proof.old),
        new: runs(&proof.new),
    });
    FindingCtx {
        number,
        status: status(finding),
        sentence_number: finding.sentence.filter(|_| sentence.is_some()),
        sentence: sentence.map(|text| fenced(text)),
        repeats: repeats(finding, audits),
        defect: fenced(&finding.defect),
        proof,
    }
}

/// `None` as well when the finding that it repeats is not in the message, or not recorded.
fn repeats(finding: &AuditFinding, audits: &[&Audit]) -> Option<RepeatsCtx> {
    let earlier = audits.iter().find(|a| Some(&a.id) == finding.repeats.as_ref())?;
    let number = finding.repeats_finding?;
    earlier.findings.get(number.checked_sub(1)?)?;
    Some(RepeatsCtx {
        round: earlier.round,
        finding: number,
    })
}

fn status(finding: &AuditFinding) -> String {
    let now = finding.proof.as_ref().map(|p| p.new.verdict());
    match &finding.dismissed {
        Some(reason) => format!("The operator has overruled it, for this reason: {reason}"),
        None if finding.blocking && now == Some(ProofVerdict::CouldNotTell) => {
            "It blocks: it was broken before, and the script could not tell whether that is repaired.".to_string()
        }
        None if finding.blocking => "It blocks.".to_string(),
        None if now == Some(ProofVerdict::Holds) => "It does not block: the sentence holds.".to_string(),
        None => "It does not block.".to_string(),
    }
}

/// One entry per run.
fn runs(runs: &ProofRuns) -> Vec<Block> {
    if let Some(why) = &runs.not_run {
        return vec![labelled("- it did not run:", why)];
    }
    let shown = runs.runs.iter().map(|run| match run.output.trim() {
        "" => Block::trusted(format!("- exit {}, and it printed nothing", run.exit_code)),
        output => labelled(&format!("- exit {}:", run.exit_code), output),
    });
    shown.collect()
}

/// Without the line break at its end, because the template has a blank line after it.
fn fenced(text: &str) -> Block {
    Block::trusted(Block::fenced(text).as_str().trim_end())
}

/// A list entry with foreign text in it.
fn labelled(label: &str, text: &str) -> Block {
    Block::trusted(format!("{label}\n{}", Block::indented(text).as_str()))
}

fn change(changes: &AuditChanges) -> Block {
    match changes {
        AuditChanges::Diff(diff) => fenced(diff),
        AuditChanges::Files(files) => Block::trusted(format!(
            "The diff is too long to show here. These files changed, each with its added and its deleted lines:\n\n{}",
            fenced(files).as_str()
        )),
        AuditChanges::None => Block::trusted("Nothing that can be shown here."),
    }
}

fn given_up<'a>(repair: &GivenUpRepair<'a>, audits: &[&Audit]) -> GivenUpCtx<'a> {
    let work = repair.work;
    let audit = audits.iter().find(|a| Some(&a.id) == work.fixes_audit.as_ref());
    let of = audit.map_or("an audit that is not shown here".to_string(), |a| {
        format!("audit {}", a.round)
    });
    GivenUpCtx {
        id: work.id.as_ref(),
        ordered: match work.direction {
            Some(at) => format!("which your answer {} on {of} ordered", at + 1),
            None => format!("the first one, for {of}"),
        },
        attempts: attempts(work, repair.reviews),
        code: match &repair.last_bundle {
            LastBundle::None => Block::trusted("No attempt came as far as a Bundle."),
            LastBundle::Gone => Block::trusted("Its commit does not exist any more, so the code cannot be shown."),
            LastBundle::Changes(changes) => change(changes),
        },
    }
}

fn attempts(work: &Work, reviews: &[Review]) -> Vec<AttemptCtx> {
    let failed = work.failed_attempts.iter().map(|attempt| AttemptCtx {
        heading: format!("Attempt {}: {}", attempt.attempt, attempt.cause),
        reason: Block::indented(&attempt.reason),
        issues: issues(attempt.bundle_id.as_ref(), reviews),
    });
    let mut attempts: Vec<AttemptCtx> = failed.collect();
    // An attempt that the operator stopped has no entry, and neither has one from before them.
    if work
        .failed_attempts
        .iter()
        .all(|entry| entry.attempt != work.attempt_count)
    {
        let cause = work.blocked_cause.as_ref().map(FailureCause::to_string);
        let cause = cause.unwrap_or_else(|| "the cause is not recorded".to_string());
        let reason = work
            .blocked_reason
            .as_deref()
            .unwrap_or("How it ended is not recorded.");
        attempts.push(AttemptCtx {
            heading: match work.attempt_count {
                0 => format!("It ended without an attempt: {cause}"),
                number => format!("Attempt {number}: {cause}"),
            },
            reason: Block::indented(reason),
            issues: Vec::new(),
        });
    }
    attempts
}

fn issues(bundle: Option<&BundleId>, reviews: &[Review]) -> Vec<Block> {
    let review = bundle.and_then(|id| reviews.iter().find(|r| &r.bundle_id == id));
    let reasons = review.map(|r| r.reasons.as_slice()).unwrap_or_default();
    reasons.iter().map(issue).collect()
}

fn issue(issue: &ReviewIssue) -> Block {
    let severity = match issue.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
    };
    let line = issue.line.map(|line| format!(":{line}")).unwrap_or_default();
    let suggestion = issue.suggestion.as_ref().map(|s| format!("\nSuggestion: {s}"));
    Block::hanging(&format!(
        "[{severity}] {}{line}: {}{}",
        issue.file,
        issue.message,
        suggestion.unwrap_or_default()
    ))
}

fn directions(audit: &Audit) -> impl Iterator<Item = DirectionCtx<'_>> {
    let numbered = (1..).zip(&audit.directions);
    numbered.map(|(number, Direction { cause, answer, .. })| {
        let mut shown = DirectionCtx {
            number,
            round: audit.round,
            answer: "give-up",
            cause: fenced(cause),
            guidance: None,
            files: &[],
            question: None,
            changes: Vec::new(),
            proof: None,
        };
        match answer {
            DirectionAnswer::Repair { guidance, files } => {
                shown.answer = "repair";
                shown.guidance = Some(fenced(guidance));
                shown.files = files;
            }
            DirectionAnswer::Design {
                question,
                changes,
                proof,
            } => {
                shown.answer = "design";
                shown.question = Some(fenced(question));
                let changes = changes.iter().map(|change| ChangeCtx {
                    item: change.item,
                    text: fenced(&change.text),
                });
                shown.changes = changes.collect();
                shown.proof = (!proof.is_empty()).then(|| fenced(proof));
            }
            DirectionAnswer::GiveUp => {}
        }
        shown
    })
}

#[cfg(test)]
mod tests;
