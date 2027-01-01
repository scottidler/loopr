//! Plan summary renderer + atomic writer.
//!
//! Output path: `<target>/.loopr/records/plans/<plan-id>/summary.md`.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::io;
use std::path::Path;

use domain::{Audit, BackgroundItem, Plan, PlanRule, PlanStatus, SourceDoc, Work};

use crate::size::intent_texts;
use crate::summary::amendment::{self, current};
use crate::summary::markdown::{block, code, inline, intent};
use crate::summary::work::push_rule_items;
use crate::summary::{atomic_write, audit, records_root};

/// Render a Plan's summary markdown. Pure: no I/O.
///
/// `children` are the Works belonging to this plan (caller fetches via
/// `WorksStore::list_by_parent_id`). When the slice is empty, the children
/// section is omitted; the plan summary is still useful at decomposition
/// time before child Works land.
///
/// `audits` are its final audits, the first round first, or why they cannot be read.
pub fn render_plan(plan: &Plan, children: &[Work], audits: Result<&[Audit], &str>) -> String {
    // The tip of the branch is not known here, so a change can wait that is void by now.
    let amendments = amendment::shown(plan, audits.ok(), None);
    let audits = audits.map(|audits| audit::shown(audits, children, &plan.amendments));
    let mut s = String::new();
    let _ = writeln!(s, "# Plan {}", plan.id);
    s.push('\n');
    let _ = writeln!(s, "**Status:** {}", status_str(plan.status));
    match audits.as_deref() {
        Ok([]) => {}
        Ok([last, ..]) => {
            let _ = writeln!(s, "**Final audit:** {}", inline(&last.verdict));
        }
        Err(why) => {
            let _ = writeln!(s, "**Final audit:** it cannot be read: {}", inline(why));
        }
    }
    let _ = writeln!(s, "**Children:** {}", children.len());
    s.push('\n');

    let stalled_reason = match (&plan.stalled_reason, plan.status) {
        (Some(reason), _) => Some(block(reason)),
        (None, PlanStatus::Stalled) => Some("Not recorded.\n".to_string()),
        (None, _) => None,
    };
    if let Some(reason) = stalled_reason {
        let _ = writeln!(s, "## Stalled\n{reason}");
    }

    audit::render(&mut s, audits.as_deref().unwrap_or_default());

    let items = intent_texts(&plan.goal);
    if !items.is_empty() {
        let _ = writeln!(s, "## Intent\n{}", intent(&items));
    }

    amendment::render(&mut s, &amendments);

    if let Some(doc) = &plan.doc {
        push_doc(&mut s, doc);
    }

    s.push_str("## Goal\n");
    s.push_str(&plan.goal);
    s.push('\n');
    s.push('\n');

    if !children.is_empty() {
        s.push_str("## Children\n");
        s.push_str("| Work | Status | Title |\n");
        s.push_str("| --- | --- | --- |\n");
        for w in children {
            let _ = writeln!(
                s,
                "| [{}](../../works/{}/summary.md) | {} | {} |",
                w.id,
                w.id,
                work_status_str(w.status),
                w.title
            );
        }
        s.push('\n');
    }

    if plan.doc.is_some() {
        push_owners(&mut s, plan, children);
    }

    push_added_files(&mut s, children);

    let of_today = amendment::with_current_background(plan.clone());
    let unchecked = of_today
        .background
        .iter()
        .flatten()
        .filter(|item| item.checked_by_no_work);
    let mut unchecked = unchecked.peekable();
    if unchecked.peek().is_some() {
        s.push_str("## Checked by no Work\nThe final audit compares them with the merged branch. What a branch cannot show, such as a check \
             after the release, is left to you.\n");
        unchecked.for_each(|item| push_background_item(&mut s, item));
        s.push('\n');
    }

    s.push_str("## Background\n");
    match of_today.background.as_deref() {
        None => s.push_str("Not recorded.\n"),
        Some([]) => s.push_str("None. Every item of the plan has a Work.\n"),
        Some(items) => {
            s.push_str("Items of the plan that no Work owns.\n");
            for item in items {
                push_background_item(&mut s, item);
            }
        }
    }

    s
}

/// Which phases own each goal and non-goal, and what each of them does for it.
fn push_owners(s: &mut String, plan: &Plan, children: &[Work]) {
    let phases = || children.iter().filter(|work| work.fixes_audit.is_none());
    let rules: BTreeMap<usize, &PlanRule> = phases()
        .flat_map(|work| &work.rules)
        .map(|rule| (rule.number, rule))
        .collect();
    if rules.is_empty() && plan.unproven_owners.is_none() {
        return;
    }
    s.push_str(
        "## Owners of the goals\nEach phase with its tasks and success criteria that do something for the goal, or \
         that could break the non-goal. The model named them, and loopr checked only that they are of that phase.\n",
    );
    if let Some(why) = &plan.unproven_owners {
        let _ = writeln!(s, "\n**Without a proof:** {}\n", inline(why));
    }
    for rule in rules.values() {
        let _ = writeln!(
            s,
            "- [{}] {}: {}",
            rule.number,
            inline(&rule.heading),
            inline(&current(plan, rule.number, &rule.text))
        );
        for work in phases().filter(|work| work.rules.iter().any(|own| own.number == rule.number)) {
            let _ = writeln!(s, "  - {}", inline(&work.title));
            push_rule_items(s, work, rule.number, 2, |number, text| current(plan, number, text));
        }
    }
    s.push('\n');
}

/// The files that joined the list of a phase after the split of the doc.
fn push_added_files(s: &mut String, children: &[Work]) {
    if children.iter().all(|work| work.added_files().next().is_none()) {
        return;
    }
    s.push_str("## Files added to a phase\nThe split of the doc had not given them to the phase.\n");
    for work in children {
        for added in work.added_files() {
            let (path, by) = (code(&added.path), context::who(added.answered_by));
            if added.is_new_file() {
                let _ = writeln!(
                    s,
                    "- {}: {path}, a new file that the Implementer created",
                    inline(&work.title)
                );
                continue;
            }
            let why = inline(&added.answer_text);
            let _ = writeln!(s, "- {}: {path}, allowed by {by}: {why}", inline(&work.title));
        }
    }
    s.push('\n');
}

/// What is built, and what a person does before and after it.
fn push_doc(s: &mut String, doc: &SourceDoc) {
    let _ = writeln!(s, "## Planning doc\n{}\n", inline(&doc.title));
    for step in &doc.steps_before {
        let _ = writeln!(s, "- Before the first phase, by you: {}", inline(step));
    }
    for phase in &doc.phases {
        let model = phase
            .model
            .as_deref()
            .map(|model| format!(" (Model: {}, only shown)", inline(model)));
        let _ = writeln!(s, "- {}{}", inline(&phase.heading), model.unwrap_or_default());
    }
    for step in &doc.steps_after {
        let _ = writeln!(s, "- After the last phase, by you: {}", inline(step));
    }
    s.push('\n');
}

/// The text is quoted, so that a table or a fence of the plan keeps its shape
/// and a heading in it does not become one of the summary.
fn push_background_item(s: &mut String, item: &BackgroundItem) {
    let _ = writeln!(s, "\n- [{}] {}", item.number, item.headings.join(" > "));
    for text in &item.context {
        let _ = writeln!(s, "  Under: {}", text.replace('\n', " "));
    }
    let _ = writeln!(s, "  Reason: {}\n", item.reason);
    for line in item.text.lines() {
        let _ = writeln!(s, "  > {line}");
    }
}

fn status_str(status: PlanStatus) -> &'static str {
    match status {
        PlanStatus::Draft => "Draft",
        PlanStatus::Pending => "Pending",
        PlanStatus::Active => "Active",
        PlanStatus::Auditing => "Auditing",
        PlanStatus::Complete => "Complete",
        PlanStatus::Stalled => "Stalled",
        PlanStatus::Superseded => "Superseded",
        PlanStatus::Abandoned => "Abandoned",
    }
}

fn work_status_str(status: domain::WorkStatus) -> &'static str {
    match status {
        domain::WorkStatus::Draft => "Draft",
        domain::WorkStatus::Pending => "Pending",
        domain::WorkStatus::Ready => "Ready",
        domain::WorkStatus::InProgress => "InProgress",
        domain::WorkStatus::Blocked => "Blocked",
        domain::WorkStatus::InReview => "InReview",
        domain::WorkStatus::Integrated => "Integrated",
        domain::WorkStatus::Done => "Done",
        domain::WorkStatus::Superseded => "Superseded",
        domain::WorkStatus::Abandoned => "Abandoned",
    }
}

/// Atomically write the rendered summary to disk under the target.
pub fn write_plan(target: &Path, plan: &Plan, children: &[Work], audits: Result<&[Audit], &str>) -> io::Result<()> {
    let path = records_root(target)
        .join("plans")
        .join(plan.id.as_ref())
        .join("summary.md");
    atomic_write(&path, &render_plan(plan, children, audits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{AcceptanceCriteria, PlanId};
    use std::str::FromStr;

    fn sample_plan() -> Plan {
        let mut p = Plan::new("ship X".to_string());
        p.id = PlanId::from_str("pl-abc").unwrap();
        p.status = PlanStatus::Active;
        p
    }

    fn sample_work(parent: &PlanId, id: &str, status: domain::WorkStatus) -> Work {
        let mut w = Work::new(parent.clone(), format!("title {id}"));
        w.id = domain::WorkId::from_str(id).unwrap();
        w.status = status;
        w.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["x".to_string()]);
        w
    }

    #[test]
    fn render_plan_no_children_omits_table() {
        let p = sample_plan();
        let out = render_plan(&p, &[], Ok(&[]));
        assert!(out.contains("# Plan pl-abc"));
        assert!(out.contains("**Status:** Active"));
        assert!(out.contains("**Children:** 0"));
        assert!(out.contains("## Goal\nship X"));
        assert!(!out.contains("## Children"));
    }

    #[test]
    fn render_plan_with_children_renders_table() {
        let p = sample_plan();
        let children = vec![
            sample_work(&p.id, "wk-1", domain::WorkStatus::Done),
            sample_work(&p.id, "wk-2", domain::WorkStatus::Blocked),
        ];
        let out = render_plan(&p, &children, Ok(&[]));
        assert!(out.contains("**Children:** 2"));
        assert!(out.contains("## Children"));
        assert!(out.contains("| [wk-1](../../works/wk-1/summary.md) | Done | title wk-1 |"));
        assert!(out.contains("| [wk-2](../../works/wk-2/summary.md) | Blocked | title wk-2 |"));
    }

    #[test]
    fn render_plan_tells_no_background_from_one_that_is_not_recorded() {
        let mut p = sample_plan();
        assert!(render_plan(&p, &[], Ok(&[])).ends_with("## Background\nNot recorded.\n"));
        p.background = Some(Vec::new());
        assert!(render_plan(&p, &[], Ok(&[])).ends_with("## Background\nNone. Every item of the plan has a Work.\n"));
    }

    #[test]
    fn render_plan_lists_the_background_with_place_and_reason() {
        let mut p = sample_plan();
        p.background = Some(vec![BackgroundItem {
            number: 7,
            text: "| a |\n| - |".to_string(),
            headings: vec!["Alternatives".to_string(), "Option 2".to_string()],
            context: vec!["Never build\nthese:".to_string(), "a cache".to_string()],
            reason: "not chosen".to_string(),
            checked_by_no_work: false,
        }]);
        let out = render_plan(&p, &[], Ok(&[]));
        assert!(
            out.ends_with("\n- [7] Alternatives > Option 2\n  Under: Never build these:\n  Under: a cache\n  Reason: not chosen\n\n  > | a |\n  > | - |\n"),
            "{out}"
        );
    }

    #[test]
    fn render_plan_lists_what_no_work_checks() {
        let mut p = sample_plan();
        let item = |number, checked_by_no_work| BackgroundItem {
            number,
            text: format!("text {number}"),
            headings: vec!["Acceptance Criteria".to_string()],
            context: Vec::new(),
            reason: "two repos".to_string(),
            checked_by_no_work,
        };
        p.background = Some(vec![item(1, false)]);
        assert!(!render_plan(&p, &[], Ok(&[])).contains("Checked by no Work"));
        p.background = Some(vec![item(1, false), item(2, true)]);
        let out = render_plan(&p, &[], Ok(&[]));
        let section = "## Checked by no Work\nThe final audit compares them with the merged branch. What a branch \
                       cannot show, such as a check after the release, is left to you.\n\n\
                       - [2] Acceptance Criteria\n  Reason: two repos\n\n  > text 2\n\n## Background\n";
        assert!(out.contains(section), "{out}");
    }

    #[test]
    fn render_plan_lists_the_phases_and_steps_of_a_doc() {
        let mut p = sample_plan();
        assert!(!render_plan(&p, &[], Ok(&[])).contains("## Planning doc"));
        let phase = |heading: &str, model: Option<&str>| domain::SourcePhase {
            heading: heading.to_string(),
            model: model.map(str::to_string),
        };
        p.doc = Some(SourceDoc {
            title: "A shop".to_string(),
            repo: "shop".to_string(),
            phases: vec![phase("Phase 1: Cart", Some("opus")), phase("Phase 2: Till", None)],
            steps_before: vec!["Buy paper".to_string()],
            steps_after: vec!["Sell".to_string()],
        });
        let out = render_plan(&p, &[], Ok(&[]));
        let section = "## Planning doc\nA shop\n\n- Before the first phase, by you: Buy paper\n\
                       - Phase 1: Cart (Model: opus, only shown)\n- Phase 2: Till\n\
                       - After the last phase, by you: Sell\n\n## Goal\n";
        assert!(out.contains(section), "{out}");
    }

    #[test]
    fn render_plan_shows_the_items_beside_each_owner_of_a_goal() {
        let mut p = sample_plan();
        let mut children = [
            sample_work(&p.id, "wk-1", domain::WorkStatus::Done),
            sample_work(&p.id, "wk-2", domain::WorkStatus::Pending),
        ];
        let rule = PlanRule {
            number: 3,
            text: "it is fast".to_string(),
            heading: "Goals".to_string(),
        };
        for (work, number) in children.iter_mut().zip([12, 15]) {
            work.rules = vec![rule.clone()];
            work.rule_items = vec![domain::RuleItems {
                rule: 3,
                items: vec![domain::PhaseItem {
                    number,
                    text: format!("task {number}"),
                }],
            }];
        }
        assert!(
            !render_plan(&p, &children, Ok(&[])).contains("## Owners"),
            "a Plan from a goal"
        );
        p.doc = Some(SourceDoc {
            title: "A shop".to_string(),
            repo: "shop".to_string(),
            phases: Vec::new(),
            steps_before: Vec::new(),
            steps_after: Vec::new(),
        });
        let out = render_plan(&p, &children, Ok(&[]));
        let section = "are of that phase.\n- [3] Goals: it is fast\n  - title wk-1\n    - [12] task 12\n  \
                       - title wk-2\n    - [15] task 15\n\n## Background";
        assert!(out.contains(section), "{out}");

        children[1].rule_items.clear();
        p.unproven_owners = Some("3: no usable answer".to_string());
        let out = render_plan(&p, &children, Ok(&[]));
        assert!(
            out.contains("\n**Without a proof:** 3: no usable answer\n\n- [3] Goals"),
            "{out}"
        );
        assert!(
            out.contains("  - title wk-2\n    - no task or success criterion was named for it\n"),
            "{out}"
        );
    }

    #[test]
    fn render_plan_says_why_it_stalled() {
        let mut p = sample_plan();
        assert!(!render_plan(&p, &[], Ok(&[])).contains("## Stalled"));
        p.status = PlanStatus::Stalled;
        assert!(render_plan(&p, &[], Ok(&[])).contains("## Stalled\nNot recorded.\n"));
        p.stalled_reason = Some("no reply".to_string());
        assert!(render_plan(&p, &[], Ok(&[])).contains("## Stalled\n```\nno reply\n```\n\n## Goal\n"));
    }

    /// The Director's own words stand in it, and what the attempts said.
    #[test]
    fn a_stalled_reason_opens_no_section_and_keeps_its_commands() {
        let mut p = sample_plan();
        let command = "    loopr plan override pl-abc --to active";
        p.stalled_reason = Some(format!("stop\r## Goal\n```\n## Goal\n\u{1b}[2J\n{command}"));
        let out = render_plan(&p, &[], Ok(&[]));
        let shown = format!("stop\n## Goal\n```\n## Goal\n\\u{{1b}}[2J\n{command}");
        assert!(
            out.contains(&format!("## Stalled\n````\n{shown}\n````\n\n## Goal\nship X\n")),
            "{out}"
        );
    }

    #[test]
    fn the_verdict_of_the_last_audit_stands_under_the_status() {
        let p = sample_plan();
        assert!(!render_plan(&p, &[], Ok(&[])).contains("audit"));
        let mut first = Audit::new(p.id.clone(), 1, None, "c1".to_string());
        first.outcome = Some(domain::AuditOutcome::Skipped);
        let mut last = Audit::new(p.id.clone(), 2, None, "c2".to_string());
        last.outcome = Some(domain::AuditOutcome::Reviewed);
        let out = render_plan(&p, &[], Ok(&[first, last]));
        assert!(
            out.contains("**Status:** Active\n**Final audit:** PASSED\n**Children:** 0\n\n## Final audit\n"),
            "{out}"
        );
        // Nobody may take that for a Plan without an audit.
        let out = render_plan(&p, &[], Err("disk\n# full"));
        assert!(
            out.contains("**Final audit:** it cannot be read: disk\\\\n# full\n"),
            "{out}"
        );
    }

    #[test]
    fn render_plan_shows_the_intent_above_the_goals() {
        let mut p = sample_plan();
        p.goal = "## Goals\n- a list\n".to_string();
        assert!(!render_plan(&p, &[], Ok(&[])).contains("## Intent"));
        p.goal = "## Goals\n- a list\n\n## Intent\n- it is ``` short\n- it is plain\n".to_string();
        let out = render_plan(&p, &[], Ok(&[]));
        let section = "## Intent\n````\n- it is ``` short\n- it is plain\n````\n\n## Goal\n";
        assert!(out.contains(section), "{out}");
    }

    #[test]
    fn write_plan_creates_file() {
        let td = tempfile::TempDir::new().unwrap();
        let p = sample_plan();
        write_plan(td.path(), &p, &[], Ok(&[])).unwrap();
        let path = td.path().join(".loopr/records/plans/pl-abc/summary.md");
        assert!(path.is_file());
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("# Plan pl-abc"));
    }
}
