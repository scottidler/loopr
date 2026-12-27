//! The two tools of a reviewer, and what it reports.

use context::dynamic_fence;
use domain::{AuditFinding, ProofRuns, ProofVerdict, ReviewerJob};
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
        "required": ["sentence", "defect", "start_command", "script", "files"],
        "properties": {
            "sentence": {
                "type": "integer",
                "description": "The number in brackets of the plan item that is broken.",
            },
            "defect": text("What the new code does, on which input, and what the sentence demands instead."),
            "start_command": text("Shows that the built program starts."),
            "script": text("The bash script that proves the defect."),
            "files": {
                "type": "array",
                "items": { "type": "string" },
                "description": "The files that have to change to repair it, relative to the checkout.",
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
        },
        ToolSchema {
            name: "report".to_string(),
            description: "Send the findings and end the audit.".to_string(),
            input_schema: json!({
                "type": "object",
                "required": ["findings"],
                "properties": { "findings": { "type": "array", "maxItems": max_findings, "items": finding } },
            }),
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
    pub(super) start_command: String,
    pub(super) script: String,
    #[serde(default)]
    pub(super) files: Vec<String>,
}

/// The findings of a report, or what is wrong with it. One finding that cannot be
/// read makes all of it unreadable: a finding that is dropped would be lost without
/// a word.
pub(super) fn read_report(input: &Value, item_count: usize, job: ReviewerJob) -> Result<Vec<Reported>, String> {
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
        for (field, text) in [
            ("defect", &read.defect),
            ("start_command", &read.start_command),
            ("script", &read.script),
        ] {
            if text.trim().is_empty() {
                return Err(format!("finding {number} has an empty `{field}`"));
            }
        }
        if !(1..=item_count).contains(&read.sentence) {
            let got = read.sentence;
            return Err(format!(
                "finding {number} names item {got}, and the items of the plan go from 1 to {item_count}"
            ));
        }
        read.files = read.files.iter().filter_map(|file| in_repo(file)).collect();
        Ok(read)
    });
    read.collect()
}

/// `file` relative to the repository. A reviewer sees the code at two places.
fn in_repo(file: &str) -> Option<String> {
    let file = file.trim();
    let file = [CHECKOUT, OTHER_CHECKOUT]
        .iter()
        .find_map(|root| file.strip_prefix(root))
        .unwrap_or(file);
    let parts: Vec<&str> = file.split('/').filter(|part| !matches!(*part, "" | ".")).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Run the proofs. Whether a finding blocks is not decided here.
pub(super) async fn prove(reported: Vec<Reported>, checkouts: &Checkouts, model: &str) -> Vec<AuditFinding> {
    let mut findings = Vec::new();
    for Reported {
        sentence,
        defect,
        start_command,
        script,
        files,
    } in reported
    {
        findings.push(AuditFinding {
            defect,
            blocking: false,
            dismissed: None,
            proof: Some(checkouts.prove(&start_command, &script).await),
            sentence: Some(sentence),
            found_by: Some(model.to_string()),
            files,
            ..AuditFinding::default()
        });
    }
    findings
}

/// Whether a better script could tell more. Code that does not build is not the
/// fault of the script.
pub(super) fn could_not_tell(finding: &AuditFinding) -> bool {
    let failed = |runs: &ProofRuns| runs.not_run.is_none() && runs.verdict() == ProofVerdict::CouldNotTell;
    finding.proof.as_ref().is_some_and(|p| failed(&p.old) || failed(&p.new))
}

/// The findings of both reports. The second one replaces what could not tell in the
/// first one.
pub(super) fn repaired(first: &[AuditFinding], second: Vec<AuditFinding>) -> Vec<AuditFinding> {
    let decided = first.iter().filter(|f| !could_not_tell(f)).cloned();
    decided.chain(second).collect()
}

/// What the reviewer reads about the findings whose proof could not tell. `None` when
/// there are none.
pub(super) fn give_back(findings: &[AuditFinding]) -> Option<String> {
    let undecided = findings.iter().filter(|f| could_not_tell(f));
    let shown: Vec<String> = undecided.map(of_finding).collect();
    (!shown.is_empty()).then(|| {
        format!(
            "The proofs of these findings could not tell. The other findings of your report are recorded. You get one \
             more try: repair the start command or the script, and report again, with these findings only. Leave \
             one out to withdraw it.\n\n{}",
            shown.join("\n")
        )
    })
}

fn of_finding(finding: &AuditFinding) -> String {
    let mut text = format!("## A finding about item {}\n\n", finding.sentence.unwrap_or_default());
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
