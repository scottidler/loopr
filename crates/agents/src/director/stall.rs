//! How the Director stops: the Plan stalls, and the reason says what failed and
//! how the operator goes on.

use std::fmt::Write;

use context::{ContextBuilder, one_line};
use domain::{FailureCause, PlanId, Role, Work, WorkStatus};
use llm::LlmClient;
use tracing::warn;

use super::{DirectorDeps, DirectorError, DirectorStore, WorkSpawner};

/// Characters of the reason of one attempt.
const REASON_CHARS: usize = 300;

/// Persist the Plan to `Stalled` (Director role, OCC), then return the
/// `NeedHelp` error with the text that was saved: `reason`, and [`how_to_go_on`].
/// The runner saves it again when this write fails. The single owner of the
/// "stall-then-NeedHelp" exit shared by every terminal Director path:
/// retry-budget exhaustion, NeedsOperator-grace timeout, the
/// iteration/wall-clock caps, and an LLM-emitted `need_help`. Persisting
/// `Stalled` BEFORE returning is load-bearing: a daemon restart's
/// `resume_live_plans` skips a Stalled Plan instead of
/// respawning a Director that would immediately re-trip the same exit
/// (the invisible-Active-stall bug for `need_help`). A re-fetch +
/// `Stalled -> Stalled` no-op is benign (idempotent if already Stalled, and
/// the first reason stays).
/// The stall is BEST-EFFORT: a budget/need_help exit must TERMINATE the
/// Director, never restart-loop on a failed write. A get/transition/persist
/// failure is logged (`warn!`) and `NeedHelp` is returned regardless, so
/// the Director task exits cleanly; the Plan then stays Active and a
/// daemon-restart reconcile re-attempts. Returning the store error
/// instead would re-enter the restart dispatcher and re-exhaust the same
/// budget immediately.
pub(super) async fn stall_plan_and_need_help<L, S, C, P>(
    deps: &DirectorDeps<L, S, C, P>,
    plan_id: &PlanId,
    reason: String,
) -> DirectorError
where
    L: LlmClient,
    S: DirectorStore,
    C: ContextBuilder,
    P: WorkSpawner,
{
    let plan = deps.store.get_plan(plan_id).await;
    let is_a_doc = plan.as_ref().is_ok_and(|plan| plan.doc.is_some());
    let reason = match deps.store.list_works_for_plan(plan_id).await {
        Ok(works) => {
            let phases = if is_a_doc {
                used_up_phases(&works, deps.config.max_work_attempts) + after_a_given_up_phase(&works)
            } else {
                String::new()
            };
            format!("{reason}\n\n{}{phases}", how_to_go_on(plan_id, &works, is_a_doc))
        }
        Err(e) => {
            warn!(plan_id = %plan_id, error = %e, "director: the Works cannot be read for the reason of the stall");
            format!("{reason}\n\nThe Works could not be read, so this text does not say which are Blocked: {e}")
        }
    };
    match plan {
        Ok(mut plan) => {
            let expected_updated_at = plan.updated_at;
            match plan.stall(format!("the Director stopped: {reason}"), Role::Director) {
                Ok(_) => {
                    if let Err(e) = deps.store.update_plan(plan, expected_updated_at).await {
                        warn!(plan_id = %plan_id, error = %e, "director: stall persist failed; exiting NeedHelp with Plan still Active");
                    }
                }
                Err(e) => {
                    warn!(plan_id = %plan_id, error = %e, "director: stall FSM transition rejected; exiting NeedHelp");
                }
            }
        }
        Err(e) => {
            warn!(plan_id = %plan_id, error = %e, "director: stall get_plan failed; exiting NeedHelp");
        }
    }
    DirectorError::NeedHelp(reason)
}

/// Why the Plan stalls for the operator: a Blocked Work asks whether it may change a file.
/// With the commands that answer it. `None` without such a question.
///
/// Code stalls the Plan for it, without an order of the Director's model.
pub fn waits_for_an_answer(plan_id: &PlanId, works: &[Work]) -> Option<String> {
    let question = open_questions(works)?;
    // Only a phase of a planning doc can ask.
    Some(format!("{question}\n\n{}", how_to_go_on(plan_id, works, true)))
}

pub(super) fn open_questions(works: &[Work]) -> Option<String> {
    let mut out = String::new();
    for work in works.iter().filter(|w| w.status == WorkStatus::Blocked) {
        let mut questions = work.open_questions().peekable();
        if questions.peek().is_none() {
            continue;
        }
        let _ = write!(
            out,
            "{}{} ({}) asks whether it may change a file:",
            if out.is_empty() { "" } else { "\n" },
            work.id,
            one_line(&work.title)
        );
        for request in questions {
            let question = one_line(&request.answer_text);
            let _ = write!(out, "\n- `{}`: {question}", one_line(&request.path));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The attempts of every Blocked Work with one line each, the commands that go
/// on, and what becomes of the Works that still run.
fn how_to_go_on(plan_id: &PlanId, works: &[Work], is_a_doc: bool) -> String {
    let mut out = String::new();
    let blocked: Vec<&Work> = works.iter().filter(|w| w.status == WorkStatus::Blocked).collect();
    for work in &blocked {
        let _ = writeln!(out, "{} is Blocked: {}", work.id, one_line(&work.title));
        for entry in &work.failed_attempts {
            let cause = entry.cause.to_string();
            let _ = writeln!(out, "{}", ended(entry.attempt, &cause, &entry.reason));
        }
        // An abort, a dependency that gave up, and a row from before the list.
        if work
            .failed_attempts
            .last()
            .is_none_or(|e| e.attempt != work.attempt_count)
        {
            let cause = work
                .blocked_cause
                .as_ref()
                .map_or("not recorded".to_string(), ToString::to_string);
            let reason = work.blocked_reason.as_deref().unwrap_or_default();
            let _ = writeln!(out, "{}", ended(work.attempt_count, &cause, reason));
        }
        out.push('\n');
    }

    out.push_str("To go on:\n");
    // In a doc, `work override` refuses the phases after one that was given up.
    let can_go_on = |work: &&&Work| !is_a_doc || work.blocked_cause != Some(FailureCause::DependencyGaveUp);
    let mut has_question = false;
    for work in blocked.iter().filter(can_go_on) {
        for request in work.open_questions() {
            has_question = true;
            let path = shell_word(&request.path);
            let _ = writeln!(out, "    loopr work allow {} {path} --reason \"...\"", work.id);
        }
        let _ = writeln!(out, "    loopr work override {} --status ready", work.id);
    }
    let _ = write!(out, "    loopr plan override {plan_id} --to active");
    if !blocked.is_empty() {
        out.push_str(
            "\nThe order for a Work only marks it, and the one for the Plan starts it. With a Work that is still \
             Blocked, the Plan can stop again at once.",
        );
    }
    if has_question {
        out.push_str("\nWithout `loopr work allow`, the next attempt goes on without that file.");
    }

    let unfinished: Vec<String> = works
        .iter()
        .filter(|w| matches!(w.status, WorkStatus::InProgress | WorkStatus::InReview))
        .map(|w| w.id.to_string())
        .collect();
    if !unfinished.is_empty() {
        let _ = write!(
            out,
            "\n\nNot finished: {}. An attempt that runs now goes on to its end. What the Reviewer accepts then waits \
             until the Plan is active again.",
            unfinished.join(", ")
        );
    }
    out
}

/// `path` as one word of a shell.
fn shell_word(path: &str) -> String {
    let is_plain = |c: char| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '+' | '@');
    match path.chars().all(is_plain) && !path.starts_with('-') {
        true => path.to_string(),
        false => format!("'{}'", path.replace('\'', "'\\''")),
    }
}

/// loopr never splits a phase of a planning doc, so its author has to.
fn used_up_phases(works: &[Work], max_attempts: u32) -> String {
    let mut used_up = works
        .iter()
        .filter(|w| w.status == WorkStatus::Blocked && w.attempt_count >= max_attempts && w.fixes_audit.is_none())
        .peekable();
    if used_up.peek().is_none() {
        return String::new();
    }
    let names: Vec<String> = used_up.map(|w| format!("{:?}", one_line(&w.title))).collect();
    format!(
        "\n\nAll attempts are used up for {}. When it is too big for one Work, split the phase in the planning doc \
         and create a new Plan for what is left: loopr does not split a phase, and this Plan keeps the doc as it was.",
        names.join(", ")
    )
}

/// Each phase needs the one before it.
fn after_a_given_up_phase(works: &[Work]) -> &'static str {
    if !works
        .iter()
        .any(|w| w.blocked_cause == Some(FailureCause::DependencyGaveUp))
    {
        return "";
    }
    "\n\nA phase was given up, and nothing after it can be built in this Plan. To go on, create a new Plan with \
     `loopr plan create --doc` from the phases that are left."
}

fn ended(attempt: u32, cause: &str, reason: &str) -> String {
    let mut line = match attempt {
        0 => format!("- without an attempt: {cause}"),
        _ => format!("- attempt {attempt}: {cause}"),
    };
    if let Some(reason) = reason.lines().map(str::trim).find(|l| !l.is_empty()) {
        line.push_str(": ");
        let reason = one_line(reason);
        line.extend(reason.chars().take(REASON_CHARS));
        if reason.chars().count() > REASON_CHARS {
            line.push_str(" [...]");
        }
    }
    line
}
