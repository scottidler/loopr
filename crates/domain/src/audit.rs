//! `Audit`: one round of the final audit, which compares the merged branch of a
//! Plan with its plan.

use serde::{Deserialize, Serialize};

use derive::Record;

use crate::amendment::{AmendmentCheck, SavedCheck};
use crate::direction::Direction;
use crate::id::{AuditId, PlanId, now_millis};

/// Persisted at `<target>/.loopr/taskstore/audits.jsonl` via the `Record`
/// derive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Record)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    pub id: AuditId,
    #[record(indexed)]
    pub plan_id: PlanId,
    pub updated_at: i64,
    pub created_at: i64,
    /// Counts from 1 within the Plan.
    pub round: u32,
    /// The commit that the Plan started from. `None` for a Plan from before
    /// `Plan.base_commit`.
    #[serde(default)]
    pub base_commit: Option<String>,
    /// The audited commit: the tip of the Plan's branch when the audit began.
    /// It is `base_commit` when no Work needed a change.
    pub head_commit: String,
    /// Why it was cut short, once per time, oldest first.
    #[serde(default)]
    pub interruptions: Vec<String>,
    /// `None` until the audit is finished.
    #[serde(default)]
    pub outcome: Option<AuditOutcome>,
    #[serde(default)]
    pub findings: Vec<AuditFinding>,
    /// Empty on a skipped audit, and on one from before this field.
    #[serde(default)]
    pub reviewers: Vec<AuditReviewer>,
    /// What the plan demands of the branch, in the order in which it is looked at.
    /// Written when the first reviewer begins.
    #[serde(default)]
    pub sentences: Vec<AuditSentence>,
    /// Why this audit is worth less than a full one, one line each. The Plan can
    /// complete with it.
    #[serde(default)]
    pub degraded: Vec<String>,
    /// The commit that the round before looked at. The proofs of that round run again in
    /// this one. What else is due is in [`Self::due`].
    #[serde(default)]
    pub follows: Option<String>,
    /// What is due, written when the round begins. `None` on a row from before this field:
    /// ask [`Self::due`].
    #[serde(default)]
    pub due: Option<AuditDue>,
    /// How many changes to the plan were applied when this round began. It looks at that
    /// text.
    #[serde(default)]
    pub amendments: usize,
    /// The configured checks on `head_commit`. Each one ran to its end: one that could
    /// not run stalls the Plan and leaves the audit unfinished.
    #[serde(default)]
    pub checks: Vec<AuditCheck>,
    /// The results that `checks` replaced. Those on the same commit are from before a
    /// revival by the operator, which runs the checks once more. The others are from
    /// before a change of the config.
    #[serde(default)]
    pub earlier_checks: Vec<AuditCheck>,
    /// What the Director said about this audit, the oldest first. Only added to:
    /// `Work.direction` is a place in it.
    #[serde(default)]
    pub directions: Vec<Direction>,
    /// What reviewers have said about a change in one of `directions`. Nothing is taken out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_checks: Vec<SavedCheck>,
}

/// What a round of the final audit has to look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuditDue {
    /// Every sentence, and the whole branch: the first round, and the one after a change to
    /// the plan.
    All,
    /// The sentences that were broken, and what changed since.
    Broken,
}

/// One configured check on the merged branch. Nobody can dismiss a red one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditCheck {
    pub command: String,
    #[serde(default)]
    pub kind: CheckKind,
    pub exit_code: i32,
    /// The end of what it printed.
    pub output: String,
}

impl AuditCheck {
    pub fn is_red(&self) -> bool {
        self.exit_code != 0
    }
}

/// The same command can end in another way in each of them, because only the second one
/// has a shell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckKind {
    /// As in a review: `reviewer.check-commands`.
    #[default]
    Review,
    /// As after a merge: `integrator.validation-commands`.
    Merge,
}

/// One reviewer of an audit, and what it cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditReviewer {
    /// A model id, or `codex`.
    pub model: String,
    #[serde(default)]
    pub job: ReviewerJob,
    /// Written after every model call, so that a restart does not start from 0.
    /// In millionths of a dollar.
    pub spent_micros: u64,
    /// What Codex used in all its tries. Loopr does not know its price, so
    /// `spent_micros` is 0 then. `None` for a model that is priced.
    #[serde(default)]
    pub unpriced_tokens: Option<TokenCount>,
    /// `None` while it looks, and when it was cut short.
    #[serde(default)]
    pub outcome: Option<ReviewerOutcome>,
}

/// What a reviewer of an audit does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewerJob {
    /// The sentences of the plan, one by one or in small groups.
    #[default]
    Sentences,
    /// The whole branch in one go.
    Branch,
    /// What changed since the round before, against all goals and non-goals.
    Fix,
    /// Whether the plan demands what another reviewer has found.
    Confirmation,
    /// What happens after a repair that failed. The Director does it.
    Direction,
    /// Whether the plan still promises the same with a change to its text.
    Amendment,
}

impl ReviewerJob {
    /// It looks at the code. The others only answer a question.
    pub fn is_look(self) -> bool {
        match self {
            Self::Sentences | Self::Branch | Self::Fix => true,
            Self::Confirmation | Self::Direction | Self::Amendment => false,
        }
    }

    /// It answers a question of loopr about the plan. The Director's is none of these.
    pub fn is_answer(self) -> bool {
        matches!(self, Self::Confirmation | Self::Amendment)
    }

    /// It looked at the code for every goal and non-goal at once.
    pub fn is_at_once(self) -> bool {
        matches!(self, Self::Branch | Self::Fix)
    }
}

/// The tokens of a program that loopr does not pay by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenCount {
    /// With the cached ones.
    pub input: u64,
    pub cached_input: u64,
    /// With those for reasoning.
    pub output: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewerOutcome {
    /// It had its turn on every sentence. `AuditSentence.unseen` says which of
    /// them it could not look at.
    Finished,
    OutOfMoney,
    /// It reached this limit in its look at the whole branch, and reported what it
    /// had.
    CutOff(String),
    /// It could not go on, for this reason.
    Failed(String),
}

/// An item of the plan that binds the branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditSentence {
    /// The number of the plan item. Counts from 1 over the whole plan.
    pub number: usize,
    pub kind: SentenceKind,
    /// The headings and lead-ins that it needs to be understood.
    pub heading: String,
    /// The plan's own words. Several lines for a table or a fenced block.
    pub text: String,
    #[serde(default)]
    pub looks: Vec<AuditLook>,
    /// Why nobody looked at it, when an audit has ended without that.
    #[serde(default)]
    pub unseen: Option<String>,
    /// The round before had an open finding about it.
    #[serde(default)]
    pub was_broken: bool,
}

impl AuditSentence {
    /// Not only by somebody who looked at everything at once.
    pub fn was_audited_alone(&self) -> bool {
        self.looks.iter().any(|look| look.job == ReviewerJob::Sentences)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SentenceKind {
    /// A goal or a non-goal. The Plan cannot complete while nobody has looked at
    /// one.
    Rule,
    Decision,
    /// An acceptance criterion of the plan.
    Criterion,
    /// Any other item, in a plan without goals and non-goals.
    Requirement,
    /// An item that got new words since the round before, whatever it is, unless it is a
    /// `Rule`. The Plan cannot complete before somebody has looked at it by itself.
    Amended,
}

/// A reviewer looked at a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditLook {
    pub model: String,
    #[serde(default)]
    pub job: ReviewerJob,
    /// It reached this limit, so it may have missed more than usual.
    #[serde(default)]
    pub cut_off: Option<String>,
}

/// How a finished audit ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuditOutcome {
    /// No reviewer looked at the branch.
    Skipped,
    /// The reviewers looked at it. What they found is in `Audit.findings`.
    Reviewed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditFinding {
    pub defect: String,
    /// The Plan cannot complete with it, unless it is dismissed. [`Self::judge`]
    /// writes it.
    pub blocking: bool,
    /// Why the operator overruled it.
    #[serde(default)]
    pub dismissed: Option<String>,
    /// `None` when nobody gave a script that shows it.
    #[serde(default)]
    pub proof: Option<Proof>,
    /// The number of the plan item that it breaks. `None` on a finding from
    /// before this field.
    #[serde(default)]
    pub sentence: Option<usize>,
    /// The model that reported it. `None` as above.
    #[serde(default)]
    pub found_by: Option<String>,
    /// The files that have to change to repair it, as its reviewer says.
    #[serde(default)]
    pub files: Vec<String>,
    /// Whether the plan demands it. Asked only when `proof` does not show that the
    /// Plan broke it.
    #[serde(default)]
    pub opinion: Option<Opinion>,
    /// The audit of the round before, which had this finding too. Its proof ran again.
    #[serde(default)]
    pub repeats: Option<AuditId>,
    /// Its number in that audit. `None` on a row from before this field.
    #[serde(default)]
    pub repeats_finding: Option<usize>,
    /// The branch has moved since its proof showed the defect on this commit. Until the
    /// proof has run on the new one, [`ProofRuns::is_due`] says so.
    #[serde(default)]
    pub broken_on: Option<String>,
}

/// What another reviewer says about a finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opinion {
    /// The model that says it, or `codex`.
    pub by: String,
    pub demanded: bool,
    /// The plan's own words for it. Loopr has found them in the plan.
    pub quote: String,
    pub why: String,
}

impl AuditFinding {
    fn verdicts(&self) -> Option<(ProofVerdict, ProofVerdict)> {
        let proof = self.proof.as_ref()?;
        // A script that cannot tell any more does not show a repair.
        let new = match proof.new.verdict() {
            ProofVerdict::CouldNotTell if self.broken_on.is_some() => ProofVerdict::Broken,
            verdict => verdict,
        };
        Some((proof.old.verdict(), new))
    }

    /// It is proven on the new code, but the old code did not hold either, and nobody
    /// has said yet whether the plan demands it.
    pub fn needs_opinion(&self) -> bool {
        let is_open = self.opinion.is_none() && self.dismissed.is_none() && !self.blocking;
        is_open && matches!(self.verdicts(), Some((old, ProofVerdict::Broken)) if old != ProofVerdict::Holds)
    }

    /// Set `blocking` from the proof and the opinion. One that blocked in the round
    /// before is gone only when its proof holds.
    pub fn judge(&mut self) {
        let blocked_before = self.blocking && self.repeats.is_some();
        self.blocking = match self.verdicts() {
            None => false,
            Some((_, ProofVerdict::Holds)) => false,
            Some(_) if blocked_before => true,
            Some((ProofVerdict::Holds, ProofVerdict::Broken)) => true,
            Some((_, ProofVerdict::Broken)) => self.opinion.as_ref().is_some_and(|o| o.demanded),
            Some((_, ProofVerdict::CouldNotTell)) => false,
        };
    }

    /// Whether its proof has shown the defect on the merged branch.
    pub fn is_broken(&self) -> bool {
        matches!(self.verdicts(), Some((_, ProofVerdict::Broken)))
    }

    /// The branch has moved away from `commit`. What the proof did there does not count
    /// for the new one.
    fn forget_runs_on(&mut self, commit: &str) {
        if !self.is_broken() {
            self.broken_on = None;
        } else if self.broken_on.is_none() {
            self.broken_on = Some(commit.to_string());
        }
        if let Some(proof) = &mut self.proof {
            proof.new = ProofRuns::default();
        }
    }
}

/// A script that shows a defect, and what it did on the code before the Plan and
/// on the merged branch. The runs are no `CheckRun`s: the accept gate reads a
/// nonzero one of those as a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    /// It has to end with 0, or to listen on a port, before the script runs.
    pub start_command: String,
    /// Exit 0: the plan's sentence holds. Exit 10: it is broken.
    pub script: String,
    pub old: ProofRuns,
    pub new: ProofRuns,
}

/// What a proof did on one version of the code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofRuns {
    /// Why it did not run at all.
    #[serde(default)]
    pub not_run: Option<String>,
    #[serde(default)]
    pub runs: Vec<ProofRun>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofRun {
    pub exit_code: i32,
    /// The end of what the script wrote. Of what the start command wrote, when
    /// that one failed.
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofVerdict {
    Holds,
    Broken,
    CouldNotTell,
}

impl ProofRuns {
    /// Nobody has tried to run it yet.
    pub fn is_due(&self) -> bool {
        self.not_run.is_none() && self.runs.is_empty()
    }

    /// Two runs have to agree. Any other exit code than 0 and 10 says nothing:
    /// `cargo test`, for one, exits 101 for a build error and for a red test.
    pub fn verdict(&self) -> ProofVerdict {
        let exits: Vec<i32> = self.runs.iter().map(|r| r.exit_code).collect();
        match exits[..] {
            [0, 0] => ProofVerdict::Holds,
            [10, 10] => ProofVerdict::Broken,
            _ => ProofVerdict::CouldNotTell,
        }
    }
}

impl Audit {
    pub fn new(plan_id: PlanId, round: u32, base_commit: Option<String>, head_commit: String) -> Self {
        let now = now_millis();
        Self {
            id: AuditId::new(),
            plan_id,
            updated_at: now,
            created_at: now,
            round,
            base_commit,
            head_commit,
            interruptions: Vec::new(),
            outcome: None,
            findings: Vec::new(),
            reviewers: Vec::new(),
            sentences: Vec::new(),
            degraded: Vec::new(),
            follows: None,
            due: None,
            amendments: 0,
            checks: Vec::new(),
            earlier_checks: Vec::new(),
            directions: Vec::new(),
            change_checks: Vec::new(),
        }
    }

    /// What `model` has said about the change in the answer at `direction`, when `after` changes
    /// were applied.
    pub fn saved_check(&self, model: &str, direction: usize, after: usize) -> Option<&AmendmentCheck> {
        let is_it =
            |saved: &&SavedCheck| (saved.direction, saved.after) == (direction, after) && saved.check.model == model;
        self.change_checks.iter().rfind(is_it).map(|saved| &saved.check.check)
    }

    /// Look at `head_commit` when this audit goes on. What was seen of another
    /// commit does not count any more, but its cost does. The findings stay with their
    /// numbers and dismissals, and their proofs have to run again.
    pub fn go_on_at(&mut self, head_commit: String) {
        if self.head_commit != head_commit {
            let before = std::mem::replace(&mut self.head_commit, head_commit);
            self.sentences.clear();
            self.findings.iter_mut().for_each(|f| f.forget_runs_on(&before));
            self.checks.clear();
            self.earlier_checks.clear();
            self.reviewers.iter_mut().for_each(|r| r.outcome = None);
        }
    }

    /// What all reviewers have spent, in millionths of a dollar.
    pub fn spent_micros(&self) -> u64 {
        self.reviewers.iter().map(|r| r.spent_micros).sum()
    }

    /// The entry of the reviewer that does `job` with `model`. An audit that goes on
    /// finds the one from before.
    pub fn reviewer(&mut self, model: &str, job: ReviewerJob) -> &mut AuditReviewer {
        let known = self.reviewers.iter().position(|r| r.model == model && r.job == job);
        let at = known.unwrap_or_else(|| {
            self.reviewers.push(AuditReviewer {
                model: model.to_string(),
                job,
                spent_micros: 0,
                unpriced_tokens: None,
                outcome: None,
            });
            self.reviewers.len() - 1
        });
        &mut self.reviewers[at]
    }

    /// What this round has to look at. Before the field, a round that followed another one
    /// was always about what was broken.
    pub fn due(&self) -> AuditDue {
        let before_the_field = match self.follows {
            Some(_) => AuditDue::Broken,
            None => AuditDue::All,
        };
        self.due.unwrap_or(before_the_field)
    }

    /// The job of whoever looks at everything at once in this round.
    pub fn job_at_once(&self) -> ReviewerJob {
        match self.due() {
            AuditDue::Broken => ReviewerJob::Fix,
            AuditDue::All => ReviewerJob::Branch,
        }
    }

    /// Whether `sentence` still needs a look of its own in this round. A look at
    /// everything at once does not count.
    pub fn needs_own_look(&self, sentence: &AuditSentence) -> bool {
        let is_due = self.due() == AuditDue::All || sentence.was_broken;
        is_due && !sentence.was_audited_alone()
    }

    /// The end of a look at everything at once, with `findings`. When it was cut off
    /// at a limit, it counts only for the sentences that it reported on.
    pub fn branch_was_seen(&mut self, model: &str, findings: Vec<AuditFinding>, cut_off: Option<String>) {
        let job = self.job_at_once();
        let reported: Vec<usize> = findings.iter().filter_map(|f| f.sentence).collect();
        for sentence in &mut self.sentences {
            if cut_off.is_none() || reported.contains(&sentence.number) {
                sentence.looks.push(AuditLook {
                    model: model.to_string(),
                    job,
                    cut_off: cut_off.clone(),
                });
            }
        }
        self.findings.extend(findings);
    }

    /// The sentences that nobody has looked at.
    pub fn unseen(&self) -> impl Iterator<Item = &AuditSentence> {
        self.sentences.iter().filter(|s| s.looks.is_empty())
    }

    /// The findings that keep the Plan from completing.
    pub fn open_findings(&self) -> impl Iterator<Item = &AuditFinding> {
        self.numbered_open_findings().map(|(_, finding)| finding)
    }

    /// The same with their numbers, which count from 1 over all findings of this audit.
    pub fn numbered_open_findings(&self) -> impl Iterator<Item = (usize, &AuditFinding)> {
        let numbered = (1..).zip(&self.findings);
        numbered.filter(|(_, f)| f.blocking && f.dismissed.is_none())
    }

    pub fn red_checks(&self) -> impl Iterator<Item = &AuditCheck> {
        self.checks.iter().filter(|c| c.is_red())
    }

    /// Something keeps the Plan from completing.
    pub fn is_blocked(&self) -> bool {
        self.open_findings().next().is_some() || self.red_checks().next().is_some()
    }

    /// Whether the Plan may complete with `tip` as the last commit of its
    /// branch: this audit is finished, looked at that commit, and nothing in it
    /// blocks.
    pub fn allows_completion_at(&self, tip: &str) -> bool {
        self.outcome.is_some() && self.head_commit == tip && !self.is_blocked()
    }
}

#[cfg(test)]
mod tests;
