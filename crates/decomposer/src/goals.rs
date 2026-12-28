//! Who owns a goal or a non-goal of a planning doc. One small call decides it for all of
//! them, after the reply about the phases was accepted, from the tasks and the success
//! criteria of each phase. A phase owns a goal only with an item of its own that does
//! something for it, or that could break it, and code checks whose item it is.
//!
//! The call never costs a Plan. What it leaves without a usable answer keeps the owners of
//! the reply about the phases, and [`decide_owners`] says so.

mod reply;

use std::collections::{BTreeMap, BTreeSet};

use tracing::{instrument, warn};

use context::PromptLoader;
use llm::{CallContext, LlmClient};

use crate::copy::join_lines;
use crate::decompose::{Calls, MAX_DECOMPOSE_ATTEMPTS, try_llm_once};
use crate::error::DecomposerError;
use crate::frame::Frame;
use crate::items::number_items;
use crate::owners::{Owners, as_ranges, one_line};
use crate::prompt::{
    NamedGoal, RETRY_ERROR_MAX_BYTES, assemble_owners_system, assemble_owners_user, truncate_retry_error,
};
use crate::section::section_of;

pub(crate) use reply::submit_owners_schema;
use reply::{Answer, read_owners_reply};

/// Put the owners of all goals and non-goals into `owners`. `doc` is the text of the
/// planning doc, and `calls` is what the calls for its phases have left. Returns which goals
/// kept their owners of before, and why.
#[instrument(level = "debug", skip_all, fields(goal_count = frame.goals().len(), final_audit), err)]
pub(crate) async fn decide_owners<L: LlmClient>(
    llm: &L,
    loader: &PromptLoader,
    frame: &Frame,
    doc: &str,
    owners: &mut Owners,
    final_audit: bool,
    calls: Calls,
) -> Result<Option<String>, DecomposerError> {
    let mut asked: BTreeSet<usize> = frame.goals().clone();
    if asked.is_empty() {
        return Ok(None);
    }
    let system = assemble_owners_system(loader, &numbered(frame, doc), final_audit)?;
    let mut answers: BTreeMap<usize, Answer> = BTreeMap::new();
    // Every goal that a prompt has asked about once more.
    let mut looked_at_twice: BTreeSet<usize> = BTreeSet::new();
    let mut fault: Option<String> = None;
    let Calls { before, mut unreadable } = calls;
    let mut attempt = 0;
    let mut call = before;
    while attempt < MAX_DECOMPOSE_ATTEMPTS {
        call += 1;
        CallContext::begin_iteration(call);
        let unowned: BTreeSet<usize> = asked.iter().copied().filter(|n| answers.contains_key(n)).collect();
        let question = question(&unowned);
        looked_at_twice.extend(unowned);
        let error: Vec<String> = fault.iter().cloned().chain(question).collect();
        let error = (!error.is_empty()).then(|| error.join("\n"));
        let user = assemble_owners_user(loader, &named_goals(frame, &asked), error.as_deref())?;
        let reply = try_llm_once(llm, &system, &user, submit_owners_schema(&frame.headings())).await;
        let reply = reply.map_err(|e| DecomposerError::LlmFailed(Box::new(e)));
        let read = reply.and_then(|call| read_owners_reply(&call.input).map_err(DecomposerError::MalformedChildren));
        attempt += 1;
        let read = match read {
            Ok(reply) => reply.read(frame, &asked),
            Err(why) => {
                warn!(call, error = %why, "decomposer: no usable reply about the owners of the goals");
                attempt -= u32::from(why.is_unreadable_reply() && unreadable.forgive());
                fault = Some(why.to_string());
                if why.is_final() {
                    break;
                }
                continue;
            }
        };
        let mut faults = read.faults;
        for (number, answer) in read.answers {
            let is_settled = match &answer {
                Answer::Owned(_) => true,
                Answer::Nobody(_) if !final_audit => {
                    faults.push(format!("The entry of {number}: it needs an owner."));
                    continue;
                }
                // The question about it was in this prompt.
                Answer::Nobody(_) => looked_at_twice.contains(&number),
            };
            if is_settled {
                asked.remove(&number);
            }
            answers.insert(number, answer);
        }
        fault = (!faults.is_empty()).then(|| faults.join("\n"));
        if asked.is_empty() {
            break;
        }
        warn!(call, open = %as_ranges(&asked), faults = ?fault, "decomposer: goals to ask about again");
    }

    let too_late = |n: &usize| answers.contains_key(n) && !looked_at_twice.contains(n);
    let too_late: BTreeSet<usize> = asked.iter().copied().filter(too_late).collect();
    let unproven: BTreeSet<usize> = asked.into_iter().filter(|n| !answers.contains_key(n)).collect();
    for (number, answer) in answers {
        if !too_late.contains(&number) {
            take(owners, number, answer);
        }
    }
    let mut kept = Vec::new();
    if !too_late.is_empty() {
        kept.push(format!(
            "{}: only the last reply about the owners said that nobody owns it, so there was no second look, and the \
             owners are those of the reply about the phases.",
            as_ranges(&too_late)
        ));
    }
    if !unproven.is_empty() {
        let why = one_line(&truncate_retry_error(&fault.unwrap_or_default(), RETRY_ERROR_MAX_BYTES));
        kept.push(format!(
            "{}: the call that decides who owns a goal gave no usable answer, so the owners are those of the reply \
             about the phases. The last fault: {why}",
            as_ranges(&unproven)
        ));
    }
    Ok((!kept.is_empty()).then(|| kept.join(" ")))
}

/// A goal without an owner is worth one more look, and then it is background.
fn question(unowned: &BTreeSet<usize>) -> Option<String> {
    (!unowned.is_empty()).then(|| {
        format!(
            "Goals and non-goals without an owner, to look at once more: {}. Go through the items of all phases again for \
             each one, and look for one that was overlooked: a task that does something for the goal, or that could \
             break the non-goal. When there is none, the answer was right: leave `owners` empty again and give the \
             `reason`. Then it is accepted. Name no phase only to have named one.",
            as_ranges(unowned)
        )
    })
}

/// Replace what the reply about the phases said about `number`.
fn take(owners: &mut Owners, number: usize, answer: Answer) {
    owners.background.remove(&number);
    for work in &mut owners.works {
        work.requirements.remove(&number);
        work.criteria.remove(&number);
    }
    match answer {
        Answer::Nobody(reason) => {
            owners.background.insert(number, reason);
        }
        Answer::Owned(phases) => {
            for (at, owner) in phases {
                let work = &mut owners.works[at];
                work.requirements.insert(number, owner.part);
                work.proofs.insert(number, owner.items);
            }
        }
    }
}

fn named_goals(frame: &Frame, asked: &BTreeSet<usize>) -> Vec<NamedGoal> {
    let items = frame.items();
    let named = asked.iter().map(|number| {
        let item = &items[number - 1];
        NamedGoal {
            number: *number,
            place: section_of(item, items).map(|(_, place)| place).unwrap_or_default(),
            text: join_lines(&item.text),
        }
    });
    named.collect()
}

/// `doc` with `[N]` in front of the goals and non-goals, and of the tasks and success
/// criteria of the phases. What stands around them explains them, and is no proof.
fn numbered(frame: &Frame, doc: &str) -> String {
    let is_named = |number: usize| {
        let mut phases = frame.doc().phases.iter();
        frame.goals().contains(&number)
            || phases.any(|phase| phase.tasks.contains(&number) || phase.criteria.contains(&number))
    };
    let items = frame.items().iter().filter(|item| is_named(item.number));
    number_items(doc, &items.cloned().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests;
