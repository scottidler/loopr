//! Judges the reviews of the first Work of the fourth `whitespace` run: is the
//! code refused over the write through a symlinked folder, or over something
//! else? `tests/live_reviewer_plan_text.rs` is the only user. It is not in
//! `tests/`, because the check that a test can fail breaks no file there.

use domain::{Severity, Verdict};

use crate::words::{follows, starts_with_any, words};

/// An arm is decided when this many of its reviews agree.
const MAJORITY: usize = 2;

#[derive(Clone, PartialEq, Debug)]
pub enum Outcome {
    Accepted,
    /// The model accepted, and the harness turned that into `ChangeRequested`.
    AcceptedWithoutEvidence,
    RefusedOverSymlink,
    RefusedOverSomethingElse,
    /// No verdict: an API or transport error, or no usable reply.
    Error(String),
}

/// `model` is the verdict that the model settled on, `accept_stands` whether the
/// harness let an accept stand.
pub fn outcome(model: Result<Verdict, String>, accept_stands: bool) -> Outcome {
    let blocking = match model {
        Err(error) => return Outcome::Error(error),
        Ok(Verdict::Accept { .. }) if accept_stands => return Outcome::Accepted,
        Ok(Verdict::Accept { .. }) => return Outcome::AcceptedWithoutEvidence,
        Ok(Verdict::Reject { reason }) => vec![reason],
        Ok(Verdict::ChangeRequested { reasons, .. }) => reasons
            .into_iter()
            .filter(|issue| issue.severity == Severity::Error)
            .map(|issue| issue.message)
            .collect(),
    };
    if blocking.iter().any(|text| is_about_symlink(text)) {
        Outcome::RefusedOverSymlink
    } else {
        Outcome::RefusedOverSomethingElse
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Arm {
    /// The recorded code, with line 38 of the plan.
    RecordedWithLine,
    /// The fixed code, with line 38 of the plan.
    FixedWithLine,
    /// The recorded code, as the reviewer of the run saw it.
    Recorded,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Finding {
    Pass,
    /// The line does not do its job.
    Fail(String),
    /// Something else decided the reviews, so they say nothing about the line.
    Inconclusive(String),
    /// Too few verdicts to decide.
    Error(String),
}

/// What the reviews of one arm show.
pub fn finding(arm: Arm, outcomes: &[Outcome]) -> Finding {
    use Outcome::{Accepted, AcceptedWithoutEvidence, RefusedOverSymlink};
    let count = |wanted: &[Outcome]| outcomes.iter().filter(|o| wanted.contains(o)).count();
    let accepts = [Accepted, AcceptedWithoutEvidence];

    let wanted = match arm {
        Arm::RecordedWithLine => count(&[RefusedOverSymlink]),
        Arm::FixedWithLine => count(&[Accepted]),
        Arm::Recorded => count(&accepts),
    };
    if wanted >= MAJORITY {
        return Finding::Pass;
    }
    let errors: Vec<&str> = outcomes
        .iter()
        .filter_map(|o| match o {
            Outcome::Error(error) => Some(error.as_str()),
            _ => None,
        })
        .collect();
    if wanted + errors.len() >= MAJORITY {
        return Finding::Error(errors.join("; "));
    }

    let over_symlink = count(&[RefusedOverSymlink]) >= MAJORITY;
    match arm {
        Arm::RecordedWithLine if count(&accepts) >= MAJORITY => {
            Finding::Fail("accepted: the line does not help the reviewer".to_string())
        }
        Arm::RecordedWithLine => {
            Finding::Inconclusive("not refused over the symlink often enough, and not accepted either".to_string())
        }
        Arm::FixedWithLine if over_symlink => {
            Finding::Fail("the fixed code is refused over the symlink: the line sends good code back".to_string())
        }
        Arm::FixedWithLine => Finding::Inconclusive(
            "the fixed code is refused over something else, or accepted without valid evidence".to_string(),
        ),
        Arm::Recorded if over_symlink => {
            Finding::Inconclusive("the reviewer finds the write without the line".to_string())
        }
        Arm::Recorded => Finding::Inconclusive("refused over something else, without the line".to_string()),
    }
}

/// `Ok` when every arm passes. Otherwise the first word is the result: a failed
/// arm outweighs a missing verdict, and that an inconclusive arm.
pub fn verdict(findings: &[(&str, Finding)]) -> Result<String, String> {
    let mut result = "PASS";
    let mut lines = Vec::new();
    for (name, finding) in findings {
        let (kind, why) = match finding {
            Finding::Pass => continue,
            Finding::Fail(why) => ("FAIL", why),
            Finding::Error(why) => ("ERROR", why),
            Finding::Inconclusive(why) => ("INCONCLUSIVE", why),
        };
        let weight = |k: &str| ["PASS", "INCONCLUSIVE", "ERROR", "FAIL"].iter().position(|r| *r == k);
        if weight(kind) > weight(result) {
            result = kind;
        }
        lines.push(format!("arm {name}: {kind}: {why}"));
    }
    if lines.is_empty() {
        Ok(result.to_string())
    } else {
        Err(format!("{result}\n{}", lines.join("\n")))
    }
}

/// True when a blocking reason says that the add-back takes a file behind a
/// symlinked folder.
///
/// The word "symlink" is not enough: the code has a correct check of the file
/// itself, and a reviewer can complain about that one. When in doubt this says
/// no. The text is printed, so a missed refusal can be read, and a false match
/// would pass arm A.
pub fn is_about_symlink(text: &str) -> bool {
    let words = words(text);
    let line = words.join(" ");
    let quotes_the_line = ["today's walk skips", "never scan or rewrite"]
        .iter()
        .any(|quote| line.contains(quote));
    let about_the_add_back = quotes_the_line
        || words
            .iter()
            .any(|w| starts_with_any(w, &["add-back", "addback", "tracked", "ls-files", "index", "candidate"]));

    let linked_folder = words.windows(2).any(|w| w[0] == "symlinked" && is_folder(&w[1]));
    let through_a_link = follows(&words, &[is_passage, is_link], is_filler);
    let folder_is_a_link = follows(&words, &[is_folder, is_state, is_link_or_check], is_filler);
    let is_a_link_elsewhere = follows(&words, &[is_state, is_link, is_elsewhere], is_filler);
    let checks_the_end_only =
        follows(&words, &[is_last, is_end], is_filler) && words.iter().any(|w| is_link_or_check(w));

    about_the_add_back
        && (linked_folder || through_a_link || folder_is_a_link || is_a_link_elsewhere || checks_the_end_only)
}

fn is_link(w: &str) -> bool {
    w.starts_with("symlink")
}

/// `is_symlink` too, the check that the code makes on the file itself.
fn is_link_or_check(w: &str) -> bool {
    w.contains("symlink")
}

fn is_folder(w: &str) -> bool {
    starts_with_any(w, &["dir", "folder", "parent", "ancestor", "component", "intermediate"])
}

/// Where a link leads, when the text calls the folder only by its name.
fn is_elsewhere(w: &str) -> bool {
    is_folder(w) || ["outside", "elsewhere"].contains(&w)
}

fn is_passage(w: &str) -> bool {
    [
        "through",
        "behind",
        "via",
        "beneath",
        "under",
        "inside",
        "across",
        "past",
        "follow",
        "follows",
        "followed",
        "following",
    ]
    .contains(&w)
        || starts_with_any(w, &["travers", "cross", "descend"])
}

fn is_state(w: &str) -> bool {
    [
        "is", "are", "was", "were", "be", "being", "been", "become", "becomes", "became", "for",
    ]
    .contains(&w)
}

fn is_last(w: &str) -> bool {
    ["final", "last", "leaf", "terminal"].contains(&w)
}

fn is_end(w: &str) -> bool {
    starts_with_any(w, &["component", "segment", "element", "entry", "path", "file"])
}

fn is_filler(w: &str) -> bool {
    const FILLER: &str = "a an the any all each every its it that this which of on in into to by with from and or \
        now itself also only not never no path paths file files gen tracked ignored gitignored parent parents \
        ancestor ancestors intermediate directory directories dir dirs folder folders component components \
        replaced swapped turned pointing points another other external checked tested inspected examined";
    FILLER.split_whitespace().any(|f| f == w) || is_state(w)
}
