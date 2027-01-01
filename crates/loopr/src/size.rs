//! What fits into one answer of the daemon. An answer is one line of at most
//! [`ipc::MAX_LINE_BYTES`], and `loopr show` sends a whole record. So a Plan that would not
//! fit is refused before it is saved, and what grows later is shortened, visibly.

use decomposer::{intent_of, plan_items};
use domain::{BackgroundItem, Plan};
use ipc::{RecordResult, ShownPlan};
use serde_json::Value;

/// Room for what stands around a record in the answer.
const ENVELOPE_BYTES: usize = 4096;

/// How many bytes a record may have as JSON.
pub const MAX_RECORD_BYTES: usize = ipc::MAX_LINE_BYTES - ENVELOPE_BYTES;

/// How long a text may stay while a record is too long, one try after the other. The names
/// and ids in a record are shorter than the last one.
const TEXT_BYTES: [usize; 4] = [20_000, 5_000, 1_000, 200];

const CUT: &str = " [... cut, the record in .loopr/taskstore has all of it]";

/// What the reason of a background item is counted with before the model has written it.
const REASON_BYTES: usize = 200;

/// The items of the Intent, as an answer shows them beside the Plan.
pub fn intent_texts(plan: &str) -> Vec<String> {
    intent_of(plan).into_iter().map(|item| item.text).collect()
}

/// Why `plan` cannot be created: its whole record would not fit. Each of its items counts
/// as background, because only the model says which ones are.
pub fn why_too_big(plan: &Plan) -> Option<String> {
    let mut plan = plan.clone();
    let background = plan_items(&plan.goal).into_iter().map(|item| BackgroundItem {
        number: item.number,
        text: item.text,
        headings: item.headings.into_iter().map(|h| h.text).collect(),
        context: item.context,
        reason: "x".repeat(REASON_BYTES),
        checked_by_no_work: false,
    });
    plan.background = Some(background.collect());
    let record = RecordResult::Plan(ShownPlan {
        audits: Vec::new(),
        intent: intent_texts(&plan.goal),
        amendments: crate::summary::amendment::shown(&plan, None, None),
        plan,
        left_out: None,
    });
    let bytes = bytes_of(&serde_json::json!(record));
    (bytes > MAX_RECORD_BYTES).then(|| {
        format!(
            "its record can grow to {bytes} bytes, and `loopr show` can send at most {MAX_RECORD_BYTES}. The record \
             has each list entry together with the headings and the lead-ins above it. Shorten a long text above a \
             long list, or split the plan"
        )
    })
}

/// Shorten `record`, a [`RecordResult`] as JSON, until it fits. One that fits stays as it
/// is. All changes to a plan but the newest are left out first. Then long texts are cut, and each says so. What a Plan has too many of is left out
/// after that, and `left_out` says so. `false` when it is still too long.
pub fn fit(record: &mut Value) -> bool {
    if bytes_of(record) <= MAX_RECORD_BYTES {
        return true;
    }
    let mut left_out = Vec::new();
    if let Some(note) = leave_out_old_amendments(record) {
        record["record"]["left_out"] = note.as_str().into();
        if bytes_of(record) <= MAX_RECORD_BYTES {
            return true;
        }
        left_out.push(note);
    }
    for limit in TEXT_BYTES {
        cut_texts(record, limit);
        if bytes_of(record) <= MAX_RECORD_BYTES {
            return true;
        }
    }
    // The last round of the audit comes first, so it stays the longest.
    let lists = [
        ("/record/audits", "audits"),
        ("/record/plan/background", "background items"),
    ];
    for (list, name) in lists {
        let total = entries(record, list).map_or(0, |entries| entries.len());
        let mut kept = total;
        while kept > 0 {
            kept /= 2;
            if let Some(entries) = entries(record, list) {
                entries.truncate(kept);
            }
            let note = format!("only the first {kept} of {total} {name} are shown");
            let notes: Vec<&str> = left_out.iter().chain([&note]).map(String::as_str).collect();
            record["record"]["left_out"] = notes.join(", ").into();
            if bytes_of(record) <= MAX_RECORD_BYTES {
                return true;
            }
            if kept == 0 {
                left_out.push(note);
            }
        }
    }
    false
}

/// The answer has each change twice: as a person reads it, the newest first, and in the Plan,
/// the oldest first. The result says what is left.
fn leave_out_old_amendments(record: &mut Value) -> Option<String> {
    let in_the_plan = entries(record, "/record/plan/amendments")?;
    let total = in_the_plan.len();
    if total < 2 {
        return None;
    }
    in_the_plan.drain(..total - 1);
    if let Some(shown) = entries(record, "/record/amendments") {
        shown.truncate(1);
    }
    Some(format!("only the newest of {total} changes to the plan is shown"))
}

fn entries<'a>(record: &'a mut Value, list: &str) -> Option<&'a mut Vec<Value>> {
    record.pointer_mut(list)?.as_array_mut()
}

fn cut_texts(value: &mut Value, limit: usize) {
    match value {
        Value::String(text) if text.len() > limit => {
            text.truncate(text.floor_char_boundary(limit - CUT.len()));
            text.push_str(CUT);
        }
        Value::Array(entries) => entries.iter_mut().for_each(|entry| cut_texts(entry, limit)),
        Value::Object(fields) => fields.values_mut().for_each(|field| cut_texts(field, limit)),
        _ => {}
    }
}

fn bytes_of(value: &Value) -> usize {
    value.to_string().len()
}

#[cfg(test)]
mod tests;
