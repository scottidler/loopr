//! The two tools of a reviewer, and what it reports.
//!
//! A finding is in the audit as soon as its proof has run. From there on it keeps its
//! number, and no later report of the reviewer takes a proven defect back.

use std::collections::BTreeSet;

use context::dynamic_fence;
use domain::{Audit, AuditFinding, ProofRuns, ProofVerdict, ReviewerJob};
use llm::ToolSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::proof::{Checkouts, Version};
use tools::jail::{CHECKOUT, OTHER_CHECKOUT};

/// Each one costs loopr four runs.
pub(super) fn max_findings(job: ReviewerJob) -> usize {
    // Codex proved up to 11 on one branch.
    if job.is_at_once() { 20 } else { 10 }
}

fn text(what: &str) -> Value {
    json!({ "type": "string", "description": what })
}

pub(super) fn finding_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["sentence", "defect", "start_command", "script", "files", "repairs"],
        "properties": {
            "sentence": {
                "type": "integer",
                "description": "The number in brackets of the plan item that is broken.",
            },
            "defect": text("What the new code does, on which input, and what the sentence demands instead."),
            "start_command": text("Shows that the built program starts. Empty when there is no script."),
            "script": text("The bash script that proves the defect. Empty when nothing can prove it."),
            "files": {
                "type": "array",
                "items": { "type": "string" },
                "description": "The files that have to change to repair it, relative to the checkout.",
            },
            "repairs": {
                "type": "integer",
                "description": "0, or the number of the finding that you got back and whose proof this one repairs.",
            },
        },
    })
}

pub(super) fn tools(job: ReviewerJob) -> Vec<ToolSchema> {
    let finding = finding_schema();
    let max_findings = max_findings(job);
    vec![
        ToolSchema {
            name: "bash".to_string(),
            description: "Run a bash command in the sandbox, in /work/checkout.".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["version", "command"],
                "properties": {
                    "version": {
                        "type": "string",
                        "enum": ["new", "old"],
                        "description": "Which code is in /work/checkout. The other one is in /work/other.",
                    },
                    "command": text("The command."),
                },
            }),
            strict: false,
        },
        ToolSchema {
            name: "report".to_string(),
            description: "Send the findings and end the audit.".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["findings"],
                "properties": { "findings": { "type": "array", "maxItems": max_findings, "items": finding } },
            }),
            strict: false,
        },
    ]
}

/// The input of `bash`, or what is wrong with it.
pub(super) fn read_command(input: &Value) -> Result<(Version, &str), String> {
    let command = input["command"].as_str().filter(|c| !c.trim().is_empty());
    let version = match input["version"].as_str() {
        Some("new") => Some(Version::New),
        Some("old") => Some(Version::Old),
        _ => None,
    };
    match (version, command) {
        (Some(version), Some(command)) => Ok((version, command)),
        (None, _) => Err("`version` has to be \"new\" or \"old\"".to_string()),
        (_, None) => Err("`command` is missing".to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct Reported {
    pub(super) sentence: usize,
    pub(super) defect: String,
    #[serde(default)]
    pub(super) start_command: String,
    /// Blank when the reviewer has no proof.
    #[serde(default)]
    pub(super) script: String,
    #[serde(default)]
    pub(super) files: Vec<String>,
    #[serde(default)]
    pub(super) repairs: Option<usize>,
}

/// What of a report can be read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Report {
    pub(super) findings: Vec<Reported>,
    /// What is wrong with each of the others.
    pub(super) wrong: Vec<String>,
}

impl Report {
    /// The reviewer says that it has found nothing.
    pub(super) fn is_empty(&self) -> bool {
        self.findings.is_empty() && self.wrong.is_empty()
    }
}

/// The error is what is wrong with all of it. The items of the plan go from 1 to `item_count`,
/// and `intent` has the ones that no finding rests on.
pub(super) fn read_report(
    input: &Value,
    item_count: usize,
    intent: &BTreeSet<usize>,
    job: ReviewerJob,
) -> Result<Report, String> {
    let findings = input["findings"].as_array().ok_or("`findings` is not a list")?;
    let max_findings = max_findings(job);
    if findings.len() > max_findings {
        let got = findings.len();
        return Err(format!(
            "it has {got} findings, and at most {max_findings} are read. Send the worst ones"
        ));
    }
    let read = findings.iter().enumerate().map(|(at, finding)| {
        let number = at + 1;
        let mut read: Reported =
            serde_json::from_value(finding.clone()).map_err(|e| format!("finding {number} does not fit: {e}"))?;
        if read.defect.trim().is_empty() {
            return Err(format!("finding {number} has an empty `defect`"));
        }
        if read.start_command.trim().is_empty() && !read.script.trim().is_empty() {
            return Err(format!("finding {number} has a `script` and an empty `start_command`"));
        }
        if !(1..=item_count).contains(&read.sentence) {
            let got = read.sentence;
            return Err(format!(
                "finding {number} names item {got}, and the items of the plan go from 1 to {item_count}"
            ));
        }
        if intent.contains(&read.sentence) {
            let got = read.sentence;
            return Err(format!(
                "finding {number} names item {got}, which is in the Intent of the plan. The Intent says what the plan \
                 is for and is no requirement: name the item that is broken"
            ));
        }
        read.files = read.files.iter().filter_map(|file| in_repo(file)).collect();
        Ok(read)
    });
    let mut report = Report::default();
    for read in read {
        match read {
            Ok(finding) => report.findings.push(finding),
            Err(wrong) => report.wrong.push(wrong),
        }
    }
    Ok(report)
}

/// `file` relative to the repository. A reviewer sees the code at two places.
pub(super) fn in_repo(file: &str) -> Option<String> {
    let file = file.trim();
    let file = [CHECKOUT, OTHER_CHECKOUT]
        .iter()
        .find_map(|root| file.strip_prefix(root))
        .unwrap_or(file);
    let parts: Vec<&str> = file.split('/').filter(|part| !matches!(*part, "" | ".")).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Run the proof. Whether the finding blocks is not decided here.
async fn prove(reported: Reported, checkouts: &Checkouts, model: &str) -> AuditFinding {
    let Reported {
        sentence,
        defect,
        start_command,
        script,
        files,
        repairs: _,
    } = reported;
    let proof = match script.trim() {
        "" => None,
        _ => Some(checkouts.prove(&start_command, &script).await),
    };
    AuditFinding {
        defect,
        proof,
        sentence: Some(sentence),
        found_by: Some(model.to_string()),
        files,
        ..AuditFinding::default()
    }
}

/// What came of the reports of one conversation. Its findings are the last ones of the
/// audit.
pub(super) struct Reports {
    begin: usize,
    /// The places of the findings that went back for a better proof. That happens once.
    given_back: Option<Vec<usize>>,
}

impl Reports {
    pub(super) fn of(audit: &Audit) -> Self {
        Self {
            begin: audit.findings.len(),
            given_back: None,
        }
    }

    pub(super) fn has_findings(&self, audit: &Audit) -> bool {
        audit.findings.len() > self.begin
    }

    /// Take the findings out of the audit, for whoever puts them back.
    pub(super) fn take_out(self, audit: &mut Audit) -> Vec<AuditFinding> {
        audit.findings.split_off(self.begin)
    }

    /// Prove what `report` has and write it into `audit`. The caller saves that before it
    /// asks for more: what comes back is what the reviewer has to repair, if anything.
    pub(super) async fn add(
        &mut self,
        audit: &mut Audit,
        report: Report,
        checkouts: &Checkouts,
        model: &str,
    ) -> Option<String> {
        for reported in report.findings {
            // A reviewer can send all of it again when a part was asked for.
            if audit.findings[self.begin..].iter().any(|f| is_the_same(f, &reported)) {
                continue;
            }
            let repairs = reported.repairs.and_then(|number| number.checked_sub(1));
            let finding = prove(reported, checkouts, model).await;
            match self.replaced_by(audit, repairs, &finding) {
                Some(at) => audit.findings[at] = finding,
                None => audit.findings.push(finding),
            }
        }
        let mut back = Vec::new();
        if !report.wrong.is_empty() {
            back.push(format!(
                "These findings cannot be read, and the others of your report are recorded:\n- {}\n\nReport again, \
                 with only these, corrected.",
                report.wrong.join("\n- ")
            ));
        }
        if self.given_back.is_none() {
            let new = (1..).zip(&audit.findings).skip(self.begin);
            let undecided: Vec<(usize, &AuditFinding)> = new.filter(|(_, f)| could_not_tell(f)).collect();
            if let Some(text) = give_back(&undecided) {
                back.push(text);
                self.given_back = Some(undecided.iter().map(|(number, _)| number - 1).collect());
            }
        }
        (!back.is_empty()).then(|| back.join("\n\n"))
    }

    /// The place of the finding that `finding` stands in for from now on. One that is
    /// broken on the merged branch gives way only to a proof that shows the same there.
    fn replaced_by(&mut self, audit: &Audit, repairs: Option<usize>, finding: &AuditFinding) -> Option<usize> {
        let given_back = self.given_back.as_mut()?;
        let at = given_back.iter().position(|at| Some(*at) == repairs)?;
        if audit.findings[given_back[at]].is_broken() && !finding.is_broken() {
            return None;
        }
        Some(given_back.swap_remove(at))
    }
}

fn is_the_same(finding: &AuditFinding, reported: &Reported) -> bool {
    let proof = finding.proof.as_ref();
    let (start_command, script) = proof.map_or(("", ""), |p| (p.start_command.as_str(), p.script.as_str()));
    (finding.sentence, finding.defect.as_str()) == (Some(reported.sentence), reported.defect.as_str())
        && (start_command, script) == (reported.start_command.as_str(), reported.script.as_str())
}

/// Whether a better script could tell more. Code that does not build is not the
/// fault of the script.
fn could_not_tell(finding: &AuditFinding) -> bool {
    let failed = |runs: &ProofRuns| runs.not_run.is_none() && runs.verdict() == ProofVerdict::CouldNotTell;
    finding.proof.as_ref().is_some_and(|p| failed(&p.old) || failed(&p.new))
}

/// What the reviewer reads about the findings whose proof could not tell, given with
/// their numbers. `None` when there are none.
fn give_back(undecided: &[(usize, &AuditFinding)]) -> Option<String> {
    let shown: Vec<String> = undecided.iter().map(|(number, f)| of_finding(*number, f)).collect();
    (!shown.is_empty()).then(|| {
        format!(
            "The proofs of these findings could not tell. The other findings of your report are recorded. You get one \
             more try: repair the start command or the script, and report again, with these findings only, each with \
             its number in `repairs`. One that you leave out stays recorded as it is.\n\n{}",
            shown.join("\n")
        )
    })
}

fn of_finding(number: usize, finding: &AuditFinding) -> String {
    let mut text = format!(
        "## Finding {number}, about item {}\n\n",
        finding.sentence.unwrap_or_default()
    );
    text.push_str(&dynamic_fence(&finding.defect));
    let versions = finding.proof.iter().flat_map(|p| [("old", &p.old), ("new", &p.new)]);
    for (version, runs) in versions {
        text.push_str(&format!("\nOn the {version} code {}. ", in_words(runs)));
        match (&runs.not_run, runs.runs.first()) {
            (Some(why), _) => text.push_str(&format!("The reason:\n\n{}", dynamic_fence(why))),
            (None, Some(run)) if !run.output.trim().is_empty() => {
                text.push_str(&format!(
                    "The output of the first run:\n\n{}",
                    dynamic_fence(&run.output)
                ));
            }
            _ => text.push_str("It printed nothing.\n"),
        }
    }
    text
}

/// The verdict and the exit codes.
pub(super) fn in_words(runs: &ProofRuns) -> String {
    let verdict = match runs.verdict() {
        ProofVerdict::Holds => "the sentence holds",
        ProofVerdict::Broken => "the sentence is broken",
        ProofVerdict::CouldNotTell => "the proof could not tell",
    };
    let exits: Vec<String> = runs.runs.iter().map(|r| r.exit_code.to_string()).collect();
    if exits.is_empty() {
        return format!("{verdict} (it did not run)");
    }
    format!("{verdict} (exit {})", exits.join(" and "))
}

#[cfg(test)]
mod tests;
