//! What a person reads: one try in full, and all of them in a few lines each.

use std::collections::BTreeMap;

use super::known::Case;
use super::tries::{Call, Ended, Try};
use super::verdict::{Judged, Outcome, outcome};
use super::{Made, score};

pub fn dollars(micros: u64) -> f64 {
    micros as f64 / 1e6
}

/// Why each call after the first one was needed. Only the prompt of a retry has it, and the
/// first call about the owners of the goals is no retry.
pub fn reasons(calls: &[Call]) -> Vec<String> {
    let reason = |call: &Call| {
        if let Some((_, said)) = call.user.rsplit_once("## What is left to repair") {
            let (faults, last) = said
                .split_once("Call submit_phases with the answers to these faults")
                .unwrap_or((said, ""));
            let last = last.split_once("Your last answer to this brought nothing:");
            let last = last.map(|(_, why)| format!("\n    and the call before it: {}", why.trim()));
            return format!("{}{}", faults.trim(), last.unwrap_or_default());
        }
        let Some((_, said)) = call.user.rsplit_once("## Previous Attempt Failed") else {
            return "the owners of the goals".to_string();
        };
        let said = ["It was rejected:", "cannot be used as it is:"]
            .iter()
            .find_map(|words| Some(said.rsplit_once(words)?.1))
            .unwrap_or(said);
        let end = [
            "Keep what is right in that reply",
            "Please fix the issues",
            "Submit one entry for each goal",
        ];
        let end = end.iter().filter_map(|words| said.rfind(words)).min();
        said[..end.unwrap_or(said.len())].trim().to_string()
    };
    calls.iter().skip(1).map(reason).collect()
}

fn longest_brief(made: &Made) -> Option<(usize, &str)> {
    let words = |brief: &str| brief.split_whitespace().count();
    let briefs = made
        .works
        .iter()
        .map(|work| (work.brief.as_deref().map_or(0, words), work.title.as_str()));
    briefs.max_by_key(|(words, _)| *words)
}

/// The words that the model wrote for the longest brief, in any reply: a retry has only the
/// phases that it repairs. loopr adds the items of the doc.
fn longest_written(calls: &[Call]) -> usize {
    let replies = calls.iter().filter_map(|call| call.reply.as_ref().ok());
    let phases = replies.filter_map(|reply| reply["phases"].as_array()).flatten();
    let briefs = phases.filter_map(|phase| phase["brief"].as_str());
    briefs.map(|b| b.split_whitespace().count()).max().unwrap_or(0)
}

/// Everything about one try that a person needs to check the judge by hand, apart from the
/// replies, which are in the files of the calls.
pub fn report(case: &Case, tried: &Try, longest_reply: u32) -> String {
    let mut lines = vec![format!(
        "=== {} try {}: {} calls, {:.0} seconds, ${:.4}, begun {} times",
        case.name,
        tried.number,
        tried.calls.len(),
        tried.seconds,
        dollars(tried.calls.iter().map(|call| call.cost).sum()),
        tried.starts
    )];
    for (index, call) in tried.calls.iter().enumerate() {
        lines.push(format!(
            "call {} (model {}): {} input, {} cache write, {} cache read, {} of {longest_reply} output tokens, \
             {:.0} seconds, ${:.4}{}",
            index + 1,
            call.model.as_deref().unwrap_or("unknown"),
            call.input_tokens,
            call.cache_write_tokens,
            call.cache_read_tokens,
            call.output_tokens,
            call.seconds,
            dollars(call.cost),
            call.reply
                .as_ref()
                .err()
                .map(|why| format!(", no usable reply: {why}"))
                .unwrap_or_default()
        ));
    }
    for (index, reason) in reasons(&tried.calls).iter().enumerate() {
        lines.push(format!("why call {} was needed: {reason}", index + 2));
    }
    let mut list = |name: &str, entries: &[String]| {
        lines.push(format!("--- {name}: {}", entries.len()));
        lines.extend(entries.iter().map(|entry| format!("  {entry}")));
    };
    if let Ended::Made(made) = &tried.ended {
        let score = score(case, made);
        list("phases without a Work", &score.without_work);
        list("expected files that are not allowed", &score.not_allowed);
        list("shared goals with the wrong Works", &score.shared_goals);
        list("non-goals that a Work does not say", &score.untold_non_goals);
        list("allowed, and should stay as they are", &score.should_stay);
        list("other goals with the wrong Works", &score.other_goals);
        list("changed when it was built by hand, and not allowed", &score.also_built);
        for (name, entries) in score.open.lists() {
            list(name, &entries);
        }
        let unproven = made.unproven_owners.iter();
        list(
            "goals whose owners nobody has proved",
            &unproven.cloned().collect::<Vec<_>>(),
        );
        list(
            "who owns the goals and non-goals, with the items that show it",
            &owners(made),
        );
        lines.push("--- Works".to_string());
        for work in &made.works {
            lines.push(work.title.clone());
            for sorted in &work.sorted_paths {
                lines.push(format!(
                    "  {}: {}",
                    format!("{:?}", sorted.purpose).to_lowercase(),
                    sorted.path
                ));
            }
            lines.push(format!("  requirements: {:?}", work.plan_requirements));
            lines.push(format!("  criteria:     {:?}", work.plan_criteria));
        }
        if let Some((words, title)) = longest_brief(made) {
            let written = longest_written(&tried.calls);
            lines.push(format!(
                "--- longest brief: {words} words, at {title:?}; the longest that the model wrote has {written}"
            ));
        }
    }
    lines.push(match Judged::of(case, &tried.ended) {
        Judged::Passed => "--- PASSED".to_string(),
        Judged::Failed(why) => format!("--- FAILED\n  {}", why.join("\n  ")),
        Judged::Inconclusive(why) => format!("--- INCONCLUSIVE: {why}"),
    });
    lines.join("\n")
}

/// "[21] Phase 4 (101, 103), Phase 5 (110)", one line per goal with an owner.
pub fn owners(made: &Made) -> Vec<String> {
    let mut goals: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for work in &made.works {
        for rule in &work.rules {
            let known = work.rule_items.iter().find(|proof| proof.rule == rule.number);
            let items = known.iter().flat_map(|proof| &proof.items);
            let items: Vec<String> = items.map(|item| item.number.to_string()).collect();
            let phase = work.title.split(':').next().unwrap_or_default();
            let owner = format!("{phase} ({})", items.join(", "));
            goals.entry(rule.number).or_default().push(owner);
        }
    }
    let lines = goals
        .iter()
        .map(|(goal, owners)| format!("[{goal}] {}", owners.join(", ")));
    lines.collect()
}

/// " (Phase 1: 2, Phase 4: 1)", or nothing.
fn per_phase(counts: &[(&str, usize)]) -> String {
    let counts: Vec<String> = counts
        .iter()
        .map(|(phase, count)| format!("{phase}: {count}"))
        .collect();
    match counts.is_empty() {
        true => String::new(),
        false => format!(" ({})", counts.join(", ")),
    }
}

/// One line per try, and the result.
pub fn summary(cases: &[Case], tries: &[Try], longest_reply: u32) -> (String, Outcome) {
    let mut lines = Vec::new();
    for case in cases {
        for tried in tries.iter().filter(|tried| tried.case == case.name) {
            let longest = tried.calls.iter().map(|call| call.output_tokens).max().unwrap_or(0);
            let said = match &tried.ended {
                Ended::Made(made) => {
                    let score = score(case, made);
                    format!(
                        "{} files not allowed{}, {} phases without a Work, {} shared goals wrong, {} files that should stay, {} other goals \
                         wrong, {} goals, non-goals and decisions that no Work owns, {} criteria that no Work \
                         checks, {} paths not sorted",
                        score.not_allowed.len(),
                        per_phase(&score.missing_files),
                        score.without_work.len(),
                        score.shared_goals.len(),
                        score.should_stay.len(),
                        score.other_goals.len(),
                        score.open.goals.len(),
                        score.open.criteria.len(),
                        score.open.paths.len()
                    )
                }
                Ended::Rejected(_) => "no reply that the product accepts".to_string(),
                Ended::Cut(_) => "cut short by the cost cap".to_string(),
                Ended::NoReply(_) => "no reply".to_string(),
            };
            let judged = match Judged::of(case, &tried.ended) {
                Judged::Passed => "PASSED",
                Judged::Failed(_) => "FAILED",
                Judged::Inconclusive(_) => "INCONCLUSIVE",
            };
            lines.push(format!(
                "{} try {}: {judged}, {said}, {} calls, at most {longest} of {longest_reply} output tokens, {:.0} \
                 seconds, ${:.4}",
                case.name,
                tried.number,
                tried.calls.len(),
                tried.seconds,
                dollars(tried.calls.iter().map(|call| call.cost).sum())
            ));
        }
    }
    let outcome = outcome(cases, tries);
    lines.push(match &outcome {
        Outcome::Pass => "RESULT: PASS".to_string(),
        Outcome::Fail(why) => format!("RESULT: FAIL\n  {}", why.join("\n  ")),
        Outcome::Inconclusive(why) => format!("RESULT: INCONCLUSIVE\n  {}", why.join("\n  ")),
    });
    (lines.join("\n"), outcome)
}
