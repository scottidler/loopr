//! The final audits of a Plan as a person reads them. [`shown`] sorts what is in the
//! records, and everything that shows an audit starts from it: `summary.md`,
//! `loopr show`, the trace and `loopr watch`. So all of them say the same, with the
//! same numbers.

use std::fmt::Write;

use context::cut::cut;
use context::{lines, one_line};
use domain::{
    Amendment, Audit, AuditFinding, AuditOutcome, AuditReviewer, AuditSentence, Direction, DirectionAnswer, ProofRuns,
    ProofVerdict, ProposedChange, ReviewerJob, ReviewerOutcome, Work, WorkId, repairs,
};
use ipc::{ShownAudit, ShownDirection, ShownFinding, ShownProof};

use crate::summary::markdown::{block, code, inline};

/// Characters of a script that are shown. The answer of `loopr show` has to fit into
/// one line of the protocol.
const SCRIPT_CHARS: usize = 4_000;

/// Characters of any other text of a model or of a program.
const TEXT_CHARS: usize = 2_000;

/// All `audits` of a Plan, given with the first round first, the last one first.
/// `works` are the Works of the Plan, and `changes` its `Plan.amendments`.
pub fn shown(audits: &[Audit], works: &[Work], changes: &[Amendment]) -> Vec<ShownAudit> {
    let all = (0..audits.len()).rev();
    all.map(|at| shown_one(&audits[at], &audits[..at], &audits[at + 1..], works, changes))
        .collect()
}

fn shown_one(audit: &Audit, earlier: &[Audit], later: &[Audit], works: &[Work], changes: &[Amendment]) -> ShownAudit {
    // A running audit decides what blocks at its end. This says what it would be now.
    let mut judged = audit.findings.clone();
    if audit.outcome.is_none() {
        judged.iter_mut().for_each(AuditFinding::judge);
    }
    let mut its_repairs = repairs(std::slice::from_ref(audit), works);
    its_repairs.retain(|w| w.fixes_audit.as_ref() == Some(&audit.id));
    let was_changed = later.first().is_some_and(|next| next.amendments > audit.amendments);
    let directions = audit.directions.iter().enumerate().map(|(at, direction)| {
        let work = its_repairs.iter().find(|w| w.direction == Some(at));
        // Only the last answer about the last audit can still lead to something.
        let stands = later.is_empty() && at + 1 == audit.directions.len() && direction.is_about_what_is_open(audit);
        answered(at + 1, direction, work.copied(), stands, was_changed)
    });
    let mut shown = ShownAudit {
        verdict: String::new(),
        audit_id: audit.id.clone(),
        round: audit.round,
        commit: audit.head_commit.clone(),
        degraded: audit.degraded.iter().map(|line| text(line)).collect(),
        blocking: Vec::new(),
        red_checks: audit.red_checks().cloned().collect(),
        unanswered: Vec::new(),
        repaired_by: its_repairs.iter().map(|w| w.id.clone()).collect(),
        directions: directions.collect(),
        repaired: Vec::new(),
        dismissed: Vec::new(),
        only_recorded: Vec::new(),
        not_looked_at: not_looked_at(audit),
        reviewers: audit.reviewers.iter().map(reviewer).collect(),
        green_checks: audit
            .checks
            .iter()
            .filter(|check| !check.is_red())
            .map(|check| one_line(&check.command))
            .collect(),
        earlier_checks: audit
            .earlier_checks
            .iter()
            .map(|check| format!("`{}`: exit {}", one_line(&check.command), check.exit_code))
            .collect(),
        interruptions: audit.interruptions.iter().map(|why| text(why)).collect(),
    };
    for check in &mut shown.red_checks {
        check.command = one_line(&check.command);
        check.output = several_lines(&check.output, TEXT_CHARS);
    }
    for (at, finding) in judged.iter().enumerate() {
        let before = finding.repeats.as_ref().and_then(|id| {
            let audit = earlier.iter().find(|a| a.id == *id)?;
            let mut numbered = (1..).zip(&audit.findings);
            numbered
                .find(|(number, f)| is_repeated_by(*number, f, finding))
                .map(|(_, f)| f)
        });
        let (kind, mut why) = classed(finding, before);
        let decides = matches!(kind, Kind::Blocks | Kind::Unanswered);
        if decides && let Some(next) = in_the_next_round(audit, at + 1, finding, later, changes) {
            why.push_str(&format!(". {next}"));
        }
        // Loopr overrules only what is stored as open, and only in the last round.
        let stored = &audit.findings[at];
        let can_be_dismissed = later.is_empty() && decides && (stored.blocking || stored.needs_opinion());
        let sentences = [audit].into_iter().chain(earlier.iter().rev());
        let finding = ShownFinding {
            number: at + 1,
            defect: text(&finding.defect),
            breaks: finding
                .sentence
                .map(|number| named(number, sentences.flat_map(|a| &a.sentences))),
            why,
            found_by: finding.found_by.as_deref().map(one_line),
            files: finding.files.iter().map(|file| one_line(file)).collect(),
            proof: finding.proof.as_ref().filter(|_| decides).map(|proof| ShownProof {
                old: runs(&proof.old),
                new: runs(&proof.new),
                start_command: several_lines(&proof.start_command, TEXT_CHARS),
                script: several_lines(&proof.script, SCRIPT_CHARS),
                output: proof
                    .new
                    .runs
                    .first()
                    .map(|run| several_lines(run.output.trim_end(), TEXT_CHARS))
                    .unwrap_or_default(),
            }),
            dismiss: can_be_dismissed.then(|| format!("loopr audit dismiss {} {} --reason \"...\"", audit.id, at + 1)),
        };
        match kind {
            Kind::Blocks => shown.blocking.push(finding),
            Kind::Unanswered => shown.unanswered.push(finding),
            Kind::Repaired => shown.repaired.push(finding),
            Kind::Dismissed => shown.dismissed.push(finding),
            Kind::Recorded => shown.only_recorded.push(finding),
        }
    }
    shown.verdict = verdict(audit, &shown);
    shown
}

/// An answer of the Director in words for a person. `work` is the repair that came of it,
/// and `stands` whether it can still lead to something. `was_changed`: the next round is about
/// another text of the plan.
fn answered(
    number: usize,
    direction: &Direction,
    work: Option<&Work>,
    stands: bool,
    was_changed: bool,
) -> ShownDirection {
    let several = |words: &String| Some(several_lines(words, TEXT_CHARS));
    // Somebody decides about these words, so nothing of them may be missing.
    let whole = |words: &str| lines(words).collect::<Vec<_>>().join("\n");
    let mut shown = ShownDirection {
        number,
        decided: String::new(),
        cause: several_lines(&direction.cause, TEXT_CHARS),
        guidance: None,
        files: Vec::new(),
        question: None,
        changes: Vec::new(),
        proof: None,
        work: work.map(|w| w.id.clone()),
    };
    let decided = match &direction.answer {
        DirectionAnswer::Repair { guidance, files } => {
            shown.guidance = several(guidance);
            shown.files = files.iter().map(|file| one_line(file)).collect();
            "one more repair"
        }
        DirectionAnswer::Design {
            question,
            changes,
            proof,
        } => {
            shown.question = several(question);
            let changes = changes.iter().map(|change| ProposedChange {
                item: change.item,
                text: whole(&change.text),
            });
            shown.changes = changes.collect();
            shown.proof = (!proof.is_empty()).then(|| whole(proof));
            if shown.changes.is_empty() {
                "no repair: the Director says that the plan is the cause, and asks you the question below"
            } else {
                "no repair: the Director says that the plan is the cause, asks you the question below, and gives the \
                 plan a new text"
            }
        }
        DirectionAnswer::GiveUp => "no repair: the Director gives up, because it sees none that would help",
    };
    let became = match (&direction.answer, work, stands) {
        (DirectionAnswer::Repair { .. }, None, true) => ". No Work has been ordered from it yet",
        (DirectionAnswer::Repair { .. }, None, false) => {
            ". No Work has been ordered from it, and it does not count any more"
        }
        (DirectionAnswer::Design { changes, .. }, _, false) if !changes.is_empty() && was_changed => {
            ". The plan has other words since"
        }
        (DirectionAnswer::Design { .. } | DirectionAnswer::GiveUp, _, false) => {
            ". Something has changed since, and it does not count any more"
        }
        _ => "",
    };
    shown.decided = format!("{decided}{became}");
    shown
}

enum Kind {
    Blocks,
    Unanswered,
    Repaired,
    Dismissed,
    Recorded,
}

/// What a finding means, and why. `before` is the same finding in the round before.
fn classed(finding: &AuditFinding, before: Option<&AuditFinding>) -> (Kind, String) {
    if let Some(reason) = &finding.dismissed {
        return (Kind::Dismissed, format!("the operator says: {}", text(reason)));
    }
    let opinion = finding.opinion.as_ref().map(|opinion| {
        let does = if opinion.demanded { "demands" } else { "does not demand" };
        let why = match opinion.why.as_str() {
            "" => String::new(),
            why => format!(": {}", text(why)),
        };
        let quote = text(&opinion.quote);
        format!(
            "{} says that the plan {does} it, with the words \"{quote}\"{why}",
            opinion.by
        )
    });
    let proof = finding.proof.as_ref();
    let verdicts = proof.map(|proof| (proof.old.verdict(), proof.new.verdict()));
    if finding.blocking {
        let why = match (verdicts, opinion) {
            (Some((ProofVerdict::Holds, ProofVerdict::Broken)), _) => {
                "the sentence held before the Plan, and the merged branch breaks it".to_string()
            }
            (Some((_, ProofVerdict::CouldNotTell)), _) if finding.broken_on.is_some() => {
                "it was proven before the branch moved, and its script cannot tell any more".to_string()
            }
            (Some((_, ProofVerdict::CouldNotTell)), _) => {
                "it blocked in the round before, and its script cannot tell any more".to_string()
            }
            (_, Some(opinion)) => format!("the merged branch breaks the sentence, and {opinion}"),
            (_, None) => "it was open in the round before".to_string(),
        };
        return (Kind::Blocks, why);
    }
    if finding.needs_opinion() {
        let why = "the merged branch breaks the sentence, but the old code did too, and no other reviewer has said \
                   whether the plan demands it";
        return (Kind::Unanswered, why.to_string());
    }
    let was_broken = |f: &AuditFinding| {
        let is_broken = |p: &domain::Proof| p.new.verdict() == ProofVerdict::Broken;
        f.blocking || f.proof.as_ref().is_some_and(is_broken)
    };
    match verdicts {
        None => (Kind::Recorded, "nobody gave a proof".to_string()),
        Some((_, ProofVerdict::Holds)) if before.is_some_and(was_broken) => {
            (Kind::Repaired, "its proof holds on this commit".to_string())
        }
        Some((_, ProofVerdict::Holds)) => (
            Kind::Recorded,
            "not proven: its script finds the sentence intact on the merged branch".to_string(),
        ),
        Some((_, ProofVerdict::CouldNotTell)) => {
            let new = proof.map(|proof| runs(&proof.new)).unwrap_or_default();
            (
                Kind::Recorded,
                format!("not proven: on the merged branch, its script {new}"),
            )
        }
        Some((_, ProofVerdict::Broken)) => (
            Kind::Recorded,
            match opinion {
                Some(opinion) => format!("proven, but {opinion}"),
                None => "proven, and it does not block".to_string(),
            },
        ),
    }
}

/// Whether `later`, which repeats a finding of the round before, repeats finding `number`
/// of it. A row from before `repeats_finding` is told by its text.
fn is_repeated_by(number: usize, one: &AuditFinding, later: &AuditFinding) -> bool {
    match later.repeats_finding {
        Some(repeated) => repeated == number,
        None => has_the_same_text(one, later),
    }
}

fn has_the_same_text(one: &AuditFinding, other: &AuditFinding) -> bool {
    let script = |f: &AuditFinding| f.proof.as_ref().map(|p| (p.start_command.clone(), p.script.clone()));
    one.defect == other.defect && one.sentence == other.sentence && script(one) == script(other)
}

/// What became of an open finding with this number.
fn in_the_next_round(
    audit: &Audit,
    number: usize,
    finding: &AuditFinding,
    later: &[Audit],
    changes: &[Amendment],
) -> Option<String> {
    let next = later.first()?;
    let again = (1..)
        .zip(&next.findings)
        .find(|(_, f)| f.repeats.as_ref() == Some(&audit.id) && is_repeated_by(number, finding, f));
    let Some((number, again)) = again else {
        // Every other finding with a proof is taken over. Until the proofs have run, it is missing
        // here for no reason of its own.
        let applied = changes.iter().filter(|change| change.applied_at.is_some());
        let between = applied.take(next.amendments).skip(audit.amendments);
        let mut items = between.flat_map(Amendment::items);
        let is_changed = finding
            .sentence
            .is_some_and(|sentence| items.any(|item| item == sentence));
        let is_closed = is_changed && finding.proof.is_some() && next.follows.is_some();
        return is_closed.then(|| {
            format!(
                "The plan has other words for its item since, so its proof did not run again in round {}. The item \
                 needs a look of its own there",
                next.round
            )
        });
    };
    let holds = again
        .proof
        .as_ref()
        .is_some_and(|p| p.new.verdict() == ProofVerdict::Holds);
    let now = match (&again.dismissed, holds) {
        (_, true) => "it is repaired",
        (Some(_), false) => "it is still there, and the operator has overruled it",
        (None, false) => "it is still there",
    };
    Some(format!(
        "In round {}, {now}, as finding {number} of {}",
        next.round, next.id
    ))
}

fn verdict(audit: &Audit, shown: &ShownAudit) -> String {
    let count = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    let blocks = [
        count(shown.blocking.len(), "finding", "findings"),
        count(shown.red_checks.len(), "red check", "red checks"),
    ];
    let blocks: Vec<String> = blocks.into_iter().flatten().collect();
    let blocks = (!blocks.is_empty()).then(|| blocks.join(" and "));
    let mut verdict = match (audit.outcome, blocks) {
        (Some(AuditOutcome::Skipped), _) => {
            "SKIPPED: nobody has looked at the merged branch, because `audit.enabled` was false".to_string()
        }
        (Some(AuditOutcome::Reviewed), None) => "PASSED".to_string(),
        (Some(AuditOutcome::Reviewed), Some(blocks)) => format!("BLOCKED by {blocks}"),
        (None, None) => "NOT FINISHED".to_string(),
        (None, Some(blocks)) => format!("NOT FINISHED, and blocked by {blocks} so far"),
    };
    let unanswered = shown.unanswered.len();
    if let Some(waiting) = count(unanswered, "finding waits for an answer", "findings wait for an answer") {
        verdict.push_str(&format!(". {waiting}, or for a dismissal"));
    }
    if let Some(reasons) = count(shown.degraded.len(), "reason", "reasons") {
        verdict.push_str(&format!(". DEGRADED, which is less than a full audit, for {reasons}"));
    }
    verdict
}

fn reviewer(reviewer: &AuditReviewer) -> String {
    let job = match reviewer.job {
        ReviewerJob::Sentences => "sentence by sentence",
        ReviewerJob::Branch => "the whole branch in one go",
        ReviewerJob::Fix => "what changed since the round before",
        ReviewerJob::Confirmation => "only asked whether the plan demands a finding, no look at the code",
        ReviewerJob::Direction => "the Director, only asked what follows a failed repair, no look at the code",
        ReviewerJob::Amendment => "only asked whether a change to the plan keeps its promises, no look at the code",
    };
    let end = match &reviewer.outcome {
        None => "not finished".to_string(),
        Some(ReviewerOutcome::Finished) => "finished".to_string(),
        Some(ReviewerOutcome::OutOfMoney) => "ITS MONEY RAN OUT".to_string(),
        Some(ReviewerOutcome::CutOff(limit)) => format!("CUT OFF: {}", text(limit)),
        Some(ReviewerOutcome::Failed(why)) => format!("FAILED: {}", text(why)),
    };
    let cost = match reviewer.unpriced_tokens {
        Some(tokens) => format!(
            "not priced, {} input tokens ({} of them cached) and {} output tokens",
            tokens.input, tokens.cached_input, tokens.output
        ),
        None => format!("${:.2}", reviewer.spent_micros as f64 / 1_000_000.0),
    };
    format!("{} ({job}): {end}. {cost}", one_line(&reviewer.model))
}

fn not_looked_at(audit: &Audit) -> Vec<String> {
    // While it runs, the others have their turn still ahead.
    let ended = audit.unseen().filter(|s| audit.outcome.is_some() || s.unseen.is_some());
    ended
        .map(|s| {
            let why = s.unseen.as_deref().map(|why| format!(" ({})", text(why)));
            format!("[{}] {}{}", s.number, text(&s.text), why.unwrap_or_default())
        })
        .collect()
}

/// The sentence with its number, or the number alone.
fn named<'a>(number: usize, mut sentences: impl Iterator<Item = &'a AuditSentence>) -> String {
    match sentences.find(|s| s.number == number) {
        Some(sentence) => format!("[{number}] {}", text(&sentence.text)),
        None => format!("[{number}]"),
    }
}

fn runs(runs: &ProofRuns) -> String {
    if let Some(why) = &runs.not_run {
        return format!("did not run: {}", text(why));
    }
    let exits: Vec<String> = runs.runs.iter().map(|run| run.exit_code.to_string()).collect();
    let verdict = match runs.verdict() {
        ProofVerdict::Holds => "holds",
        ProofVerdict::Broken => "is broken",
        ProofVerdict::CouldNotTell => "could not tell",
    };
    format!("{verdict} (exit {})", exits.join(" and "))
}

/// Text of a model or a program on one line, without what could drive a terminal.
fn text(text: &str) -> String {
    let words = cut(text.trim(), TEXT_CHARS, "");
    one_line(&words.lines().map(str::trim).collect::<Vec<_>>().join(" "))
}

/// The same with its lines.
fn several_lines(text: &str, keep: usize) -> String {
    lines(&cut(text, keep, "")).collect::<Vec<_>>().join("\n")
}

/// The section of the audits in the summary of a Plan. Nothing before the first one.
pub(super) fn render(s: &mut String, audits: &[ShownAudit]) {
    for (at, audit) in audits.iter().enumerate() {
        if at == 0 {
            s.push_str("## Final audit\n");
        } else {
            let _ = writeln!(s, "## Final audit, round {}\n(an earlier round)\n", audit.round);
        }
        one(s, audit);
    }
}

fn one(s: &mut String, audit: &ShownAudit) {
    let _ = writeln!(s, "**Verdict:** {}\n", inline(&audit.verdict));
    let _ = writeln!(
        s,
        "Audit {}, round {}, of commit {}.",
        code(audit.audit_id.as_ref()),
        audit.round,
        code(&audit.commit)
    );
    let link = |work: &WorkId| format!("[{work}](../../works/{work}/summary.md)");
    match audit.repaired_by.as_slice() {
        [] => {}
        [work] => {
            let _ = writeln!(s, "The Work that repairs what blocks: {}.", link(work));
        }
        works => {
            let links: Vec<String> = works.iter().map(link).collect();
            let _ = writeln!(
                s,
                "The Works that were ordered to repair what blocks, the oldest first: {}.",
                links.join(", ")
            );
        }
    }
    s.push('\n');
    items(s, "Why it is degraded", &audit.degraded);
    directions(s, &audit.directions);
    findings(s, "Blocks", &audit.blocking);
    if !audit.red_checks.is_empty() {
        s.push_str("### Red checks (they block, and nobody can overrule them)\n");
        for check in &audit.red_checks {
            let _ = writeln!(s, "- {}: exit {}\n", code(&check.command), check.exit_code);
            s.push_str(&block(&check.output));
            s.push('\n');
        }
    }
    findings(s, "Waits for an answer or for a dismissal", &audit.unanswered);
    findings(s, "Repaired", &audit.repaired);
    findings(s, "Dismissed by the operator", &audit.dismissed);
    findings(s, "Only recorded, does not block", &audit.only_recorded);
    items(s, "Nobody looked at", &audit.not_looked_at);
    items(s, "Who looked", &audit.reviewers);
    if !audit.green_checks.is_empty() {
        s.push_str("### Green checks\n");
        for command in &audit.green_checks {
            let _ = writeln!(s, "- {}", code(command));
        }
        s.push('\n');
    }
    items(
        s,
        "Earlier results of the checks, which do not count any more",
        &audit.earlier_checks,
    );
    items(s, "It was cut short", &audit.interruptions);
}

fn directions(s: &mut String, directions: &[ShownDirection]) {
    if directions.is_empty() {
        return;
    }
    s.push_str("### What the Director said after a repair failed\n");
    for direction in directions {
        let _ = writeln!(s, "- **Answer {}:** {}", direction.number, inline(&direction.decided));
        if let Some(work) = &direction.work {
            let _ = writeln!(
                s,
                "  - The Work that came of it: [{work}](../../works/{work}/summary.md)"
            );
        }
        if !direction.files.is_empty() {
            let files: Vec<String> = direction.files.iter().map(|file| code(file)).collect();
            let _ = writeln!(
                s,
                "  - Files that the repair may change beside those of the one before: {}",
                files.join(", ")
            );
        }
        let _ = writeln!(s, "\nWhy the last repair has failed:\n\n{}", block(&direction.cause));
        if let Some(guidance) = &direction.guidance {
            let _ = writeln!(s, "What the next repair is told:\n\n{}", block(guidance));
        }
        if let Some(question) = &direction.question {
            let _ = writeln!(s, "The question of the Director to you:\n\n{}", block(question));
        }
        for change in &direction.changes {
            let text = block(&change.text);
            let _ = writeln!(
                s,
                "The new text that it gives item [{}] of the plan:\n\n{text}",
                change.item
            );
        }
        if let Some(proof) = &direction.proof {
            let _ = writeln!(s, "Its proof that the plan cannot stay as it is:\n\n{}", block(proof));
        }
    }
}

fn items(s: &mut String, title: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(s, "### {title}");
    for item in items {
        let _ = writeln!(s, "- {}", inline(item));
    }
    s.push('\n');
}

fn findings(s: &mut String, title: &str, findings: &[ShownFinding]) {
    if findings.is_empty() {
        return;
    }
    let _ = writeln!(s, "### {title}");
    for finding in findings {
        let _ = writeln!(s, "- **Finding {}:** {}", finding.number, inline(&finding.defect));
        if let Some(sentence) = &finding.breaks {
            let _ = writeln!(s, "  - It breaks: {}", inline(sentence));
        }
        let _ = writeln!(s, "  - Why it stands here: {}", inline(&finding.why));
        if let Some(model) = &finding.found_by {
            let _ = writeln!(s, "  - Found by: {}", inline(model));
        }
        if !finding.files.is_empty() {
            let files: Vec<String> = finding.files.iter().map(|file| code(file)).collect();
            let _ = writeln!(s, "  - Files to change: {}", files.join(", "));
        }
        if let Some(command) = &finding.dismiss {
            let _ = writeln!(s, "  - To overrule it: {}", code(command));
        }
        if let Some(proof) = &finding.proof {
            let _ = writeln!(
                s,
                "  - Its proof: before the Plan it {}, on the merged branch it {}\n",
                inline(&proof.old),
                inline(&proof.new)
            );
            let _ = writeln!(s, "The start command:\n\n{}", block(&proof.start_command));
            let _ = writeln!(s, "The script:\n\n{}", block(&proof.script));
            if !proof.output.is_empty() {
                let _ = writeln!(s, "What it printed on the merged branch:\n\n{}", block(&proof.output));
            }
        }
    }
    s.push('\n');
}

#[cfg(test)]
mod tests;
