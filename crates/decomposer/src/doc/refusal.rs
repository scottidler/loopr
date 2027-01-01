//! Why loopr does not build a planning doc. Each reason names the place in the
//! doc and what to do about it.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error(
        "The doc has no phase to build. Loopr reads each heading such as \"#### Phase 1: Add the parser\" as one phase"
    )]
    NoPhase,
    #[error("{phase:?} has no task. Write below its heading what to build, or take the phase out")]
    NoTask { phase: String },
    #[error("{phase:?} has no success criterion. Add \"- **Success criteria:** ...\" with what shows that it is done")]
    NoCriterion { phase: String },
    #[error(
        "{phase:?} says {words:?}, so it builds nothing. Do it by hand and mark it as \"(operator step)\" in its heading, or take it out"
    )]
    BuildsNothing { phase: String, words: String },
    #[error(
        "{phase:?} waits for a person: {words:?}. When the answer is yes, add \"Approved by author: <what> (YYYY-MM-DD)\" to the phase"
    )]
    NotApproved { phase: String, words: String },
    #[error("{phase:?} is for the repo {repo}, and this Plan is for {target}. Move it to a doc of its own")]
    OtherRepo {
        phase: String,
        repo: String,
        target: String,
    },
    #[error(
        "The operator step {step:?} stands between {before:?} and {after:?}, and the build would run past it. Split the doc there"
    )]
    StepBetweenPhases {
        step: String,
        before: String,
        after: String,
    },
    #[error("The operator step {step:?} is placed at {place:?}, which the doc does not have. Correct its place")]
    UnknownPlace { step: String, place: String },
    #[error("{phase:?} in line {line} has the heading of an earlier phase. Give each phase a heading of its own")]
    SameHeading { phase: String, line: usize },
    #[error(
        "The heading {heading:?} names several phases, and has success criteria. Give each phase a heading of its own"
    )]
    SeveralPhases { heading: String },
    #[error(
        "Open Questions is not empty ({count} left): {first:?}. Answer each one under Resolved Decisions, and write \"None.\""
    )]
    OpenQuestions { count: usize, first: String },
    #[error(
        "The heading {heading:?} names the intent and also goals, decisions or criteria. Give the Intent and them a heading each"
    )]
    MixedIntent { heading: String },
    #[error(
        "{phase:?} has the heading {heading:?}. An Intent is about the whole doc, and under a phase its items would be tasks. Move it out of the phases"
    )]
    IntentInPhase { phase: String, heading: String },
    #[error("The status of the doc is {status:?}. Write a new doc for what is still to be built")]
    Finished { status: String },
}

/// Every reason at once, so that one correction of the doc is enough.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub Vec<Refusal>);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "loopr cannot build this planning doc:")?;
        self.0.iter().try_for_each(|refusal| write!(f, "\n- {refusal}."))
    }
}

impl std::error::Error for Refused {}
