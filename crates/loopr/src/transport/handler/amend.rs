//! `plan.amend`: the author answers a stalled Plan. He applies the change that waits, or
//! gives his own words with a copy of the doc. Nobody is asked about his change, and it does
//! not count against `audit.max-amendments`. Nothing here starts the Plan again.

use std::collections::BTreeSet;
use std::str::FromStr;

use decomposer::amendment::{Fault, apply, between, protected};
use decomposer::plan_items;
use domain::{
    AmendedBy, Amendment, AmendmentStanding, AppliedBy, Audit, Plan, PlanId, PlanStatus, Role, Work, now_millis,
};
use ipc::{PlanAmendParams, PlanAmendResult};
use llm::StageRun;
use store::PlanUpdateError;

use super::*;
use crate::daemon::runner::{put_into, take, tip_of, words_of_a_failed_write, write_amendment};
use crate::summary::amendment::{numbers, own_words_command, shown};

#[instrument(
    name = "ipc.plan_amend",
    level = "info",
    skip_all,
    fields(request_id = id, plan_id = %params.plan, accept = ?params.accept),
)]
pub(super) async fn handle_plan_amend<L>(
    id: u64,
    params: PlanAmendParams,
    ctx: &Arc<DaemonContext<L>>,
) -> DaemonResponse
where
    L: LlmClient + Send + Sync + 'static,
{
    match amend(params, ctx).await {
        Ok(result) => match serde_json::to_value(&result) {
            Ok(v) => DaemonResponse::ok(id, v),
            Err(e) => DaemonResponse::err(id, RpcError::Internal(format!("serialize plan.amend: {e}"))),
        },
        Err(e) => {
            warn!(request_id = id, error = %e, "plan.amend: refused");
            DaemonResponse::err(id, e)
        }
    }
}

/// Which of the two forms the operator has used.
enum Form {
    /// The number of the change that he has read.
    Accept(usize),
    Doc {
        text: String,
        reason: String,
        after: Option<usize>,
    },
}

fn form_of(params: PlanAmendParams) -> Result<Form, RpcError> {
    let refused = |why: &str| Err(RpcError::InvalidParams(why.to_string()));
    let after = params.after;
    if after.is_some() && params.doc.is_none() {
        return refused("`--after` belongs to `--doc`. It says which changes your copy has");
    }
    match (params.accept, params.doc, params.reason) {
        (Some(number), None, None) => Ok(Form::Accept(number)),
        (Some(_), Some(_), _) => refused("give `--accept <n>` or `--doc`, not both"),
        (Some(_), None, Some(_)) => refused("`--reason` belongs to `--doc`. The change that waits has its proof"),
        (None, None, _) => refused("give `--accept <n>`, or `--doc <path>` with `--reason`"),
        (None, Some(text), reason) => {
            let reason = reason.unwrap_or_default().trim().to_string();
            if reason.is_empty() {
                return refused("`--doc` needs a `--reason`, and it is empty");
            }
            match ipc::too_long(&text) {
                Some(why) => refused(&why),
                None => Ok(Form::Doc { text, reason, after }),
            }
        }
    }
}

/// A Plan that takes a change, with what was read about it.
struct Taking {
    plan: Plan,
    works: Vec<Work>,
    /// The first round first.
    audits: Vec<Audit>,
}

async fn amend<L>(params: PlanAmendParams, ctx: &Arc<DaemonContext<L>>) -> Result<PlanAmendResult, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let Ok(id) = PlanId::from_str(&params.plan);
    let form = form_of(params)?;

    // Both are held from the first read to the write, as for the change that loopr applies.
    let locks = async { (ctx.git_lock.lock().await, ctx.runners.lock().await) };
    let shutdown = ctx.shutdown();
    // The command waits without a limit, so it has to hear that nobody will carry it out.
    let (_git, _runners) = tokio::select! {
        biased;
        () = shutdown.wait() => {
            return Err(RpcError::Internal(
                "the daemon ends, and the plan was not changed. Run the command again".to_string(),
            ));
        }
        locks = locks => locks,
    };
    let plan = ctx.store.plans().get(&id).await.map_err(map_store_error)?;
    let works = ctx.store.works().list_by_parent_id(&id).await;
    let works = works.map_err(map_store_error)?;
    let audits = ctx.store.audits().list_by_plan_id(&id).await;
    let audits = audits.map_err(map_store_error)?;
    if let Some(why) = why_no_change(&plan, &works, &audits) {
        return Err(RpcError::InvalidRequest(why));
    }
    let taking = Taking { plan, works, audits };
    match form {
        Form::Accept(number) => accept(ctx, taking, number).await,
        Form::Doc { text, reason, after } => own_words(ctx, taking, &text, reason, after).await,
    }
}

/// Why this Plan takes no change now, and what to do about it.
fn why_no_change(plan: &Plan, works: &[Work], audits: &[Audit]) -> Option<String> {
    let id = &plan.id;
    let new_plan = "or create a new Plan from your changed doc with `loopr plan create --doc <path>`";
    if plan.doc.is_none() {
        return Some(format!(
            "{id} is from a goal and not from a planning doc, and only a planning doc has items that can be changed. \
             Write a planning doc and run `loopr plan create --doc <path>`"
        ));
    }
    if let Some(open) = works.iter().find(|w| !w.status.is_terminal()) {
        return Some(format!(
            "{} of {id} is open ({}). While a phase is still to be built, its brief has the old words. Let loopr \
             finish the Works first (`loopr show {id}` says what it waits for), {new_plan}",
            open.id, open.status
        ));
    }
    match plan.status {
        PlanStatus::Stalled => {}
        PlanStatus::Active | PlanStatus::Auditing | PlanStatus::Draft | PlanStatus::Pending => {
            return Some(format!(
                "{id} is {}, and only a stalled Plan takes a change. Wait until it stalls, or stall it with \
                 `loopr plan override {id} --to stalled`",
                plan.status
            ));
        }
        PlanStatus::Complete | PlanStatus::Superseded | PlanStatus::Abandoned => {
            return Some(format!(
                "{id} is {}, and only a stalled Plan takes a change. To build other words, create a new Plan with \
                 `loopr plan create --doc <path>`",
                plan.status
            ));
        }
    }
    match audits.last() {
        None => Some(format!(
            "{id} has had no final audit, and loopr changes no plan before it. Go on with `loopr plan override {id} \
             --to active`, {new_plan}"
        )),
        Some(last) if last.outcome.is_none() => Some(format!(
            "the last audit of {id} ({}) is unfinished, and goes on with the words that it began with. Revive the \
             Plan first, so that the round ends: `loopr plan override {id} --to active`",
            last.id
        )),
        Some(_) => None,
    }
}

fn goes_on(plan: &Plan) -> String {
    format!(
        "`loopr plan override {} --to active` goes on with the Plan: another round of the audit looks at the branch \
         with the new words",
        plan.id
    )
}

/// Apply change `number`, when it is the one that waits. Another one can wait by now, with words
/// that the author has not read.
async fn accept<L>(ctx: &Arc<DaemonContext<L>>, taking: Taking, number: usize) -> Result<PlanAmendResult, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let Taking {
        mut plan,
        works,
        audits,
    } = taking;
    let id = plan.id.clone();
    let refused = |why: String| Err(RpcError::InvalidRequest(why));
    let Some(last) = audits.last() else {
        return refused(format!("{id} has had no final audit, so no change waits"));
    };
    let or_else = format!(
        "Give your own words with `{}`, or go on with `loopr plan override {id} --to active`",
        own_words_command(&plan)
    );
    let tip = tip_of(ctx, &plan).await.map_err(RpcError::Internal)?;
    let standing = |a: &Amendment| plan.standing_of(a, &audits, Some(&tip));
    let waits = |a: &Amendment| standing(a) == AmendmentStanding::Waiting;
    let what_waits = plan.amendments.iter().rposition(waits).map(|at| {
        format!(
            "Change {0} waits for you: read it with `loopr show {id}`, and `loopr plan amend {id} --accept {0}` \
             applies it",
            at + 1
        )
    });
    let or_what_waits = || {
        what_waits
            .clone()
            .unwrap_or(format!("No change waits for you. {or_else}"))
    };
    let named = number.checked_sub(1).and_then(|at| plan.amendments.get(at));
    let Some(named) = named else {
        return refused(format!("the plan has no change {number}. {}", or_what_waits()));
    };
    match standing(named) {
        AmendmentStanding::Waiting => {}
        AmendmentStanding::Applied => {
            let mut notes = vec![format!("change {number} is applied already, so nothing was written")];
            notes.extend(what_waits);
            return Ok(PlanAmendResult {
                plan_id: id.to_string(),
                items: named.items(),
                changed: false,
                notes,
                next: goes_on(&plan),
            });
        }
        AmendmentStanding::Void(why) => {
            return refused(format!("change {number} is void, because {why}. {}", or_what_waits()));
        }
    }

    let mut amendment = named.clone();
    let mut stage = stage_of(ctx, &plan, &amendment);
    if let Err(why) = put_into(&mut plan, last, &amendment) {
        stage.fail(&why);
        return refused(format!("the change that waits cannot be applied: {why}. {or_else}"));
    }
    amendment.applied_at = Some(now_millis());
    amendment.applied_by = Some(AppliedBy::Author);
    let saved = save(ctx, plan, works, &audits, &amendment, stage).await?;
    Ok(PlanAmendResult {
        plan_id: id.to_string(),
        items: amendment.items(),
        changed: true,
        notes: Vec::new(),
        next: goes_on(&saved),
    })
}

/// The change that makes the text of the Plan into `text`, the author's copy of it.
async fn own_words<L>(
    ctx: &Arc<DaemonContext<L>>,
    taking: Taking,
    text: &str,
    reason: String,
    after: Option<usize>,
) -> Result<PlanAmendResult, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let Taking {
        mut plan,
        works,
        audits,
    } = taking;
    let refused = |why: String| RpcError::InvalidRequest(why);
    let Some(doc) = &plan.doc else {
        return Err(refused("the Plan has no planning doc".to_string()));
    };
    let repo = doc.repo.clone();
    let faulted = |fault: Fault| refused(words_of(&plan.goal, text, &fault));
    let proposed = between(&plan.goal, text, &repo).map_err(faulted)?;
    // Behind `between`: a doc that is the text of the plan takes nothing back.
    if let Some(why) = why_outdated(&plan, after) {
        return Err(refused(why));
    }
    let applied = apply(&plan.goal, &repo, &proposed).map_err(faulted)?;

    let mut notes = Vec::new();
    // What `between` does not compare is not in the changes.
    let unix = |text: &str| text.replace("\r\n", "\n").trim_end().to_string();
    if unix(&applied.text) != unix(text) {
        notes.push(
            "your doc differs from the plan also where no words are, such as in blank lines, indentation or \
             checkboxes. That is not taken over: only the words of the items are"
                .to_string(),
        );
    }
    let items: Vec<usize> = applied.changes.iter().map(|change| change.item).collect();
    let amendment = Amendment {
        protected: protected(&plan.goal, &repo, &items),
        changes: applied.changes.clone(),
        proof: reason,
        by: AmendedBy::Author,
        audit: None,
        direction: None,
        tip: None,
        after: plan.applied_amendments().count(),
        checks: Vec::new(),
        applied_at: Some(now_millis()),
        applied_by: Some(AppliedBy::Author),
    };
    // A change that waits is about the old text, so this one makes it void.
    if plan.amendments.iter().any(|a| a.applied_at.is_none()) {
        let tip = tip_of(ctx, &plan).await.map_err(RpcError::Internal)?;
        let waits = |a: &Amendment| plan.standing_of(a, &audits, Some(&tip)) == AmendmentStanding::Waiting;
        if plan.amendments.iter().any(waits) {
            notes.push("the change of the Director that waited is void now".to_string());
        }
    }

    take(&mut plan, applied);
    let mut whole = plan.clone();
    whole.amendments.push(amendment.clone());
    if let Some(why) = size::why_too_big(&whole) {
        return Err(refused(format!("with this change the Plan is too big: {why}")));
    }
    let stage = stage_of(ctx, &plan, &amendment);
    let saved = save(ctx, plan, works, &audits, &amendment, stage).await?;
    Ok(PlanAmendResult {
        plan_id: saved.id.to_string(),
        items,
        changed: true,
        notes,
        next: goes_on(&saved),
    })
}

/// Why a doc with the changes up to `after` is not about the text that `plan` has now. Its old
/// words would become a change of their own, and nobody would have meant them.
fn why_outdated(plan: &Plan, after: Option<usize>) -> Option<String> {
    let newest = plan.newest_applied();
    if newest == after {
        return None;
    }
    let Some(newest) = newest else {
        return Some("no change is applied yet, so your doc can have none. Leave `--after` out".to_string());
    };
    let known = after.unwrap_or_default();
    let unknown = plan.amendments.iter().skip(known).filter(|a| a.applied_at.is_some());
    let items: BTreeSet<usize> = unknown.flat_map(Amendment::items).collect();
    let items: Vec<usize> = items.into_iter().collect();
    let which = match items.is_empty() {
        true => format!("`--after {known}` names no change that is applied last"),
        false => format!(
            "your doc was made before change {newest}, and {} has other words since",
            numbers(&items)
        ),
    };
    Some(format!(
        "{which}. Take the text that the plan has now from `loopr show {}`, put your words into it, and run the command \
         again with `--after {newest}`",
        plan.id
    ))
}

/// Why `new` is no change of the words of `old`, and what to do.
fn words_of(old: &str, new: &str, fault: &Fault) -> String {
    let new_plan = "A doc like this is a new Plan: create it with `loopr plan create --doc <path>`";
    match fault {
        Fault::NoChange => "the doc has the same words as the plan, so there is nothing to change. Checkboxes, \
                            indentation and blank lines are not compared. Give an item other words in a copy of the \
                            plan's text, and run the command again"
            .to_string(),
        // It names the first item that differs by itself.
        Fault::OtherCount { .. } => format!("{fault}. {new_plan}"),
        Fault::Heading(_)
        | Fault::OtherNumber(_)
        | Fault::OtherWords { .. }
        | Fault::OtherPlace(_)
        | Fault::OtherRow(_)
        | Fault::OtherPhases => {
            format!("{fault}. {}{new_plan}", first_difference(old, new))
        }
        Fault::HasItemsUnder { .. } => format!("{fault}. {new_plan}"),
        Fault::Unreadable(_) => {
            format!("{fault}\nThis loopr cannot change such a plan. {new_plan}")
        }
        Fault::NewUnreadable(_)
        | Fault::UnknownItem(_)
        | Fault::NamedTwice(_)
        | Fault::Empty(_)
        | Fault::SameText(_)
        | Fault::Mark(_)
        | Fault::ControlCharacter(_)
        | Fault::OpenFence(_)
        | Fault::OpenComment(_)
        | Fault::UnderlinedHeading(_) => format!("{fault}\nChange the doc and run the command again"),
    }
}

/// "The first item that differs is [N] ...", with a blank behind it. Nothing when all items
/// are alike, and only the phases differ.
fn first_difference(old: &str, new: &str) -> String {
    let (old, new) = (plan_items(old), plan_items(new));
    let differs = old
        .iter()
        .zip(&new)
        .find(|(a, b)| (a.kind, &a.text, &a.headings, &a.context) != (b.kind, &b.text, &b.headings, &b.context));
    differs.map_or_else(String::new, |(was, now)| {
        let place = if was.headings == now.headings { "" } else { " under another heading" };
        format!(
            "The first item that differs is [{}], which reads {:?}{place} in your doc. ",
            was.number,
            context::one_line(&now.text)
        )
    })
}

fn stage_of<L>(ctx: &DaemonContext<L>, plan: &Plan, amendment: &Amendment) -> StageRun
where
    L: LlmClient + Send + Sync + 'static,
{
    let mut stage = StageRun::new(ctx.auditor_call(&plan.id), "amend-plan");
    stage.input("items", &amendment.items());
    stage.start();
    stage
}

/// Write the change, and say so in the trace.
async fn save<L>(
    ctx: &Arc<DaemonContext<L>>,
    plan: Plan,
    works: Vec<Work>,
    audits: &[Audit],
    amendment: &Amendment,
    mut stage: StageRun,
) -> Result<Plan, RpcError>
where
    L: LlmClient + Send + Sync + 'static,
{
    let id = plan.id.clone();
    match write_amendment(ctx, plan, works, amendment, Role::Director).await {
        Ok(plan) => {
            // `shown` has the newest first.
            let all = shown(&plan, Some(audits), None);
            let at = plan.amendments.iter().rposition(|a| a == amendment);
            if let Some(shown) = at.and_then(|at| all.get(all.len() - 1 - at)) {
                stage.output("amendment", shown);
            }
            stage.succeed();
            Ok(plan)
        }
        Err(e) => {
            stage.fail(e.to_string());
            Err(match e {
                PlanUpdateError::Stale { .. } => {
                    RpcError::InvalidRequest("the Plan was written meanwhile. Run the command again".to_string())
                }
                PlanUpdateError::Update(why) => RpcError::Internal(format!(
                    "the change could not be saved, or only halfway: {why}. {}. `loopr daemon stop` ends this daemon, \
                     and the next command starts another one",
                    words_of_a_failed_write(&id)
                )),
            })
        }
    }
}
