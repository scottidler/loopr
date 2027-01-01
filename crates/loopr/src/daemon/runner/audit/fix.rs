//! The one Work that repairs everything that blocks in an audit.

use std::collections::BTreeSet;

use agents::auditor::listed;
use agents::breaks::{is_test_file, test_scope};
use agents::scope::partition_by_scope;
use context::{dynamic_fence, one_line};
use decomposer::sentences_named;
use domain::{AcceptanceCriteria, Audit, AuditFinding, DirectionAnswer, Work};

use crate::daemon::context::proof_name;

const RULES: &str = "\
- Each finding below has a proof: a start command and a script. Loopr runs both itself in the review, on the commit of \
your Bundle, built anew and without a network. Its result is a check there, so no run of yours has to show it. Run the \
script yourself before you propose: it gets the folder of the built checkout as `$1` and starts in it. It exits 0 when \
the sentence of the plan holds and 10 when it is broken.
- The script shows one input. The sentence of the plan counts for every input, so repair the cause and not the case.
- Write a test in the repository for each finding. It has to fail without your repair: the review breaks the code to find out.
- Never remove, rename or weaken a test that was there before, and do not change one that you move. Loopr compares the tests of both commits, and sends the \
Work back for each one that is gone.
- Change nothing else. After the merge, the change is held against every goal and non-goal of the plan.
";

/// What the Director says for a repair.
struct Order<'a> {
    cause: &'a str,
    guidance: &'a str,
    /// Beside those of the last repair.
    files: &'a [String],
}

/// The Work for all open findings and red checks of `audit`. `works` are those of the
/// Plan with this text, and `files` all files of the audited commit. `direction` is the
/// answer in `audit.directions` that orders it, and `last` the repair before, which that
/// answer is about. The error is why no Work of this Plan can repair it.
pub(super) fn fix_for(
    audit: &Audit,
    direction: Option<usize>,
    last: Option<&Work>,
    plan: &str,
    works: &[Work],
    files: &[String],
) -> Result<Work, String> {
    let order = direction
        .and_then(|at| audit.directions.get(at))
        .and_then(|d| match &d.answer {
            DirectionAnswer::Repair { guidance, files } => Some(Order {
                cause: &d.cause,
                guidance,
                files,
            }),
            DirectionAnswer::Design { .. } | DirectionAnswer::GiveUp => None,
        });
    let open: Vec<(usize, &AuditFinding)> = audit.numbered_open_findings().collect();
    let mut fix = Work::new(audit.plan_id.clone(), format!("Repair what audit {} found", audit.id));
    fix.files = files_for(audit, &open, works, files)?;
    if let Some(order) = &order {
        fix.files = with_the_files_of(order, last, fix.files);
    }
    fix.brief = Some(brief(audit, order.as_ref(), plan, &open));
    let of_findings = open.iter().flat_map(|(number, finding)| {
        let defect = one_line(&finding.defect);
        let proof = finding.proof.is_some().then(|| {
            let name = proof_name(&audit.id, *number);
            format!("The {name} exits 0. Loopr runs it as a check of the review. The finding: {defect}")
        });
        let gone = || format!("Finding {number} is repaired: {defect}");
        let test = format!("A test in the repository covers finding {number}, and passes.");
        [proof.unwrap_or_else(gone), test]
    });
    let of_checks = audit
        .red_checks()
        .map(|check| format!("`{}` exits 0.", one_line(&check.command)));
    fix.acceptance_criteria = AcceptanceCriteria::from_texts(of_findings.chain(of_checks).collect());
    fix.fixes_audit = Some(audit.id.clone());
    fix.direction = direction;
    Ok(fix)
}

/// The Director names only what the last repair could not change, so those files stay. An
/// empty list allows every file, and has to stay empty.
fn with_the_files_of(order: &Order, last: Option<&Work>, files: Vec<String>) -> Vec<String> {
    let of_last = last.map(|work| work.files.as_slice());
    if files.is_empty() || of_last.is_some_and(<[String]>::is_empty) {
        return Vec::new();
    }
    let more = of_last.unwrap_or_default().iter().chain(order.files);
    let all: BTreeSet<String> = files.iter().chain(more).cloned().collect();
    all.into_iter().collect()
}

/// The files of the Works that own the broken sentences, the ones that a finding names
/// and a Work of the Plan had, and the tests. A red check has no sentence, and some
/// sentences have no owner: then the files of all Works count.
fn files_for(
    audit: &Audit,
    open: &[(usize, &AuditFinding)],
    works: &[Work],
    files: &[String],
) -> Result<Vec<String>, String> {
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    let mut outside = Vec::new();
    let mut needs_all = audit.red_checks().next().is_some();
    for (number, finding) in open {
        let owners = finding.sentence.map(|s| owners_of(s, works)).unwrap_or_default();
        needs_all |= owners.is_empty();
        allowed.extend(owners.iter().flat_map(|w| w.files.iter().cloned()));
        for file in &finding.files {
            if is_test_file(file) || works.iter().any(|w| may_change(w, file)) {
                allowed.insert(file.clone());
            } else {
                outside.push(format!("- {} (finding {number})", one_line(file)));
            }
        }
    }
    if !outside.is_empty() {
        return Err(format!(
            "the audit {} has blocking findings, and their repair needs files that no Work of this Plan had:\n{}\n\
             Loopr changes only files that the Plan gave to a Work. Repair it on the branch of the Plan yourself, or \
             overrule a finding with `loopr audit dismiss {} <finding> --reason \"...\"`. Then \
             `loopr plan override {} --to active` goes on. The findings:\n{}",
            audit.id,
            outside.join("\n"),
            audit.id,
            audit.plan_id,
            listed(open)
        ));
    }
    if needs_all {
        allowed.extend(works.iter().flat_map(|w| w.files.iter().cloned()));
    }
    // A Work without files may change all of them, and a list with only tests may not.
    if !allowed.is_empty() {
        allowed.extend(test_scope(files));
    }
    Ok(allowed.into_iter().collect())
}

fn owners_of(sentence: usize, works: &[Work]) -> Vec<&Work> {
    let owns = |w: &&Work| w.plan_requirements.contains(&sentence) || w.plan_criteria.contains(&sentence);
    works.iter().filter(owns).collect()
}

fn may_change(work: &Work, file: &str) -> bool {
    let (inside, _) = partition_by_scope(&[file.to_string()], &work.files);
    !inside.is_empty()
}

fn brief(audit: &Audit, order: Option<&Order>, plan: &str, open: &[(usize, &AuditFinding)]) -> String {
    let directed = order.map(|order| {
        format!(
            "## From the Director\n\nA repair before this one has failed. The Director has read all audits and all \
             repairs of this Plan, and these are its words. Why that repair has failed:\n\n{}\nWhat has to be \
             different this time, and which inputs your tests need:\n\n{}\n## What the audit has found\n\n",
            dynamic_fence(order.cause),
            dynamic_fence(order.guidance)
        )
    });
    let mut brief = directed.unwrap_or_default();
    brief.push_str(&format!(
        "The merged branch was compared with the plan, at commit {}. It breaks the plan in the places below. Repair \
         each of them.\n\n{RULES}",
        audit.head_commit
    ));
    for (number, finding) in open {
        brief.push_str(&format!("\n## Finding {number}\n\n"));
        if let Some(sentence) = finding.sentence {
            brief.push_str(&format!("It breaks item [{sentence}] of the plan. "));
        }
        brief.push_str(&format!("What was found:\n\n{}", dynamic_fence(&finding.defect)));
        if let Some(proof) = &finding.proof {
            brief.push_str(&format!(
                "\nThe start command:\n\n{}\nThe script:\n\n{}",
                dynamic_fence(&proof.start_command),
                dynamic_fence(&proof.script)
            ));
            let printed = proof.new.runs.first().map(|run| run.output.trim()).unwrap_or_default();
            if !printed.is_empty() {
                brief.push_str(&format!(
                    "\nWhat it printed on the merged branch:\n\n{}",
                    dynamic_fence(printed)
                ));
            }
        }
    }
    for check in audit.red_checks() {
        brief.push_str(&format!(
            "\n## A configured check is red\n\nIt ended with exit {} on the merged branch:\n\n{}\nIts output:\n\n{}",
            check.exit_code,
            dynamic_fence(&check.command),
            dynamic_fence(&check.output)
        ));
    }
    let numbers: Vec<usize> = open.iter().filter_map(|(_, finding)| finding.sentence).collect();
    let broken = sentences_named(plan, &numbers);
    if !broken.is_empty() {
        // Both agents know this heading, and rank what is below it.
        brief.push_str("\n## From the Plan\n");
        for sentence in broken {
            brief.push_str(&format!("\n{}\n", one_line(&sentence.heading)));
            for (at, line) in sentence.text.lines().enumerate() {
                let mark = if at == 0 { format!("- [{}] ", sentence.number) } else { "  ".to_string() };
                brief.push_str(&format!("{mark}{line}\n"));
            }
        }
    }
    brief
}

#[cfg(test)]
mod tests;
