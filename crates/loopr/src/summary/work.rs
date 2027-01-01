//! Work summary renderer + atomic writer.
//!
//! Output path: `<target>/.loopr/records/works/<work-id>/summary.md`.

use std::fmt::Write;
use std::io;
use std::path::Path;

use context::dynamic_fence;
use domain::{PathUse, Work, WorkStatus};

use crate::summary::markdown::{code, inline};
use crate::summary::{atomic_write, attempts, records_root};

/// Render a Work's summary markdown. Pure: no I/O.
pub fn render_work(work: &Work) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Work {}", work.id);
    s.push('\n');
    let _ = writeln!(
        s,
        "**Plan:** [{}](../../plans/{}/summary.md)",
        work.parent_id, work.parent_id
    );
    let _ = writeln!(s, "**Status:** {}", status_str(work.status));
    let _ = writeln!(s, "**Attempts:** {}", work.attempt_count);
    if let Some(audit) = &work.fixes_audit {
        let _ = writeln!(
            s,
            "**Repairs:** what the final audit `{audit}` found. The [summary of the Plan](../../plans/{}/summary.md) \
             shows it",
            work.parent_id
        );
    }
    s.push('\n');

    s.push_str("## Title\n");
    s.push_str(&work.title);
    s.push('\n');
    s.push('\n');

    attempts::render(&mut s, work);

    if let Some(brief) = &work.brief {
        s.push_str("## Brief\n");
        s.push_str(&dynamic_fence(brief));
        s.push('\n');
    }

    s.push_str("## Acceptance Criteria\n");
    if work.acceptance_criteria.is_empty() {
        s.push_str("(none specified)\n");
    } else {
        for ac in work.acceptance_criteria.iter() {
            let _ = writeln!(s, "{}. {}", ac.id, ac.text);
        }
    }
    s.push('\n');

    if !work.rule_items.is_empty() {
        s.push_str("## Goals\nWhat the phase does for each goal, and what in it could break a non-goal.\n");
        for rule in &work.rules {
            let _ = writeln!(
                s,
                "- [{}] {}: {}",
                rule.number,
                inline(&rule.heading),
                inline(&rule.text)
            );
            push_rule_items(&mut s, work, rule.number, 1, |_, stored| stored.to_string());
        }
        s.push('\n');
    }

    if !work.sorted_paths.is_empty() {
        s.push_str("## Paths\nThe paths that the phase names or needs. The Work may change only the first kind.\n");
        for (purpose, label) in [
            (PathUse::Change, "change"),
            (PathUse::Read, "read"),
            (PathUse::Example, "example"),
        ] {
            for sorted in work.sorted_paths.iter().filter(|p| p.purpose == purpose) {
                let added = work.added_files().any(|added| added.path == sorted.path);
                let newer = if added && purpose != PathUse::Change {
                    ". Added to its files later, so it may change now"
                } else {
                    ""
                };
                let _ = writeln!(s, "- {label}: {}{newer}", code(&sorted.path));
            }
        }
        s.push('\n');
    }

    if !work.unsorted_paths.is_empty() {
        s.push_str("## Paths that were not sorted\nThe phase names them, and the model did not say what for.\n");
        for path in &work.unsorted_paths {
            let _ = writeln!(s, "- {}", code(path));
        }
        s.push('\n');
    }

    if !work.file_requests.is_empty() {
        s.push_str("## Requests for files\nFiles that were not on the list of the phase, oldest first.\n");
        for request in &work.file_requests {
            let _ = writeln!(s, "{}", context::file_request(request, code, inline));
        }
        s.push('\n');
    }

    if !work.dependencies.is_empty() {
        s.push_str("## Dependencies\n");
        for dep in &work.dependencies {
            let _ = writeln!(s, "- [{dep}](../{dep}/summary.md)");
        }
        s.push('\n');
    }

    s.push_str("## Raw\n");
    let _ = writeln!(s, "- trace: `loopr logs trace --work {}`", work.id);
    s
}

/// The items of the phase that show why it owns the rule, as a list `depth` levels deep.
/// `words` gives the text that is shown for an item and its stored copy.
pub(super) fn push_rule_items(
    s: &mut String,
    work: &Work,
    rule: usize,
    depth: usize,
    words: impl Fn(usize, &str) -> String,
) {
    let indent = "  ".repeat(depth);
    match work.rule_items.iter().find(|known| known.rule == rule) {
        Some(known) => known.items.iter().for_each(|item| {
            let _ = writeln!(
                s,
                "{indent}- [{}] {}",
                item.number,
                inline(&words(item.number, &item.text))
            );
        }),
        None => {
            let _ = writeln!(s, "{indent}- no task or success criterion was named for it");
        }
    }
}

fn status_str(status: WorkStatus) -> &'static str {
    match status {
        WorkStatus::Draft => "Draft",
        WorkStatus::Pending => "Pending",
        WorkStatus::Ready => "Ready",
        WorkStatus::InProgress => "InProgress",
        WorkStatus::Blocked => "Blocked",
        WorkStatus::InReview => "InReview",
        WorkStatus::Integrated => "Integrated",
        WorkStatus::Done => "Done",
        WorkStatus::Superseded => "Superseded",
        WorkStatus::Abandoned => "Abandoned",
    }
}

/// Atomically write the rendered summary to disk under the target.
pub fn write_work(target: &Path, work: &Work) -> io::Result<()> {
    let path = records_root(target)
        .join("works")
        .join(work.id.as_ref())
        .join("summary.md");
    atomic_write(&path, &render_work(work))
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{AcceptanceCriteria, PlanId};
    use std::str::FromStr;

    fn sample_work() -> Work {
        let mut w = Work::new(PlanId::from_str("pl-abc").unwrap(), "ship feature X".to_string());
        w.id = domain::WorkId::from_str("wk-xyz").unwrap();
        w.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["X works".to_string(), "tests pass".to_string()]);
        w.attempt_count = 2;
        w.status = WorkStatus::Done;
        w
    }

    #[test]
    fn render_work_includes_required_sections() {
        let w = sample_work();
        let out = render_work(&w);
        assert!(out.contains("# Work wk-xyz"));
        assert!(out.contains("**Plan:** [pl-abc]"));
        assert!(out.contains("**Status:** Done"));
        assert!(out.contains("**Attempts:** 2"));
        assert!(out.contains("## Title\nship feature X"));
        assert!(out.contains("1. X works\n2. tests pass"));
    }

    #[test]
    fn render_work_fences_the_brief_longer_than_its_backticks() {
        let mut w = sample_work();
        w.brief = Some("## File\n```python\nimport database\n```".to_string());
        let out = render_work(&w);
        assert!(
            out.contains("## Brief\n````\n## File\n```python\nimport database\n```\n````\n\n## Acceptance Criteria\n")
        );
    }

    #[test]
    fn a_work_that_repairs_an_audit_names_it() {
        let mut w = sample_work();
        assert!(!render_work(&w).contains("**Repairs:**"));
        w.fixes_audit = Some(domain::AuditId::from_str("ad-one").unwrap());
        assert!(render_work(&w).contains(
            "**Repairs:** what the final audit `ad-one` found. The [summary of the Plan](../../plans/pl-abc/summary.md)"
        ));
    }

    #[test]
    fn render_work_without_brief_has_no_brief_section() {
        assert!(!render_work(&sample_work()).contains("## Brief"));
    }

    #[test]
    fn render_work_says_what_each_path_is_for() {
        let mut w = sample_work();
        assert!(!render_work(&w).contains("## Paths"));
        let sorted = |path: &str, purpose| domain::SortedPath {
            path: path.to_string(),
            purpose,
        };
        assert!(!render_work(&w).contains("not sorted"));
        w.unsorted_paths = vec!["c.rs".to_string()];
        w.sorted_paths = vec![
            sorted("~/x.yml", PathUse::Example),
            sorted("a.rs", PathUse::Read),
            sorted("b.rs", PathUse::Change),
        ];
        let out = render_work(&w);
        assert!(
            out.contains(
                "only the first kind.\n- change: `b.rs`\n- read: `a.rs`\n- example: `~/x.yml`\n\n\
                 ## Paths that were not sorted\nThe phase names them, and the model did not say what for.\n\
                 - `c.rs`\n\n## Raw"
            ),
            "{out}"
        );
    }

    #[test]
    fn render_work_says_what_the_phase_does_for_a_goal() {
        let mut w = sample_work();
        let rule = |number, heading: &str, text: &str| domain::PlanRule {
            number,
            text: text.to_string(),
            heading: heading.to_string(),
        };
        w.rules = vec![rule(3, "Goals", "it is fast"), rule(5, "Non-Goals", "no cache")];
        assert!(!render_work(&w).contains("## Goals"), "a Plan from a goal");
        w.rule_items = vec![domain::RuleItems {
            rule: 3,
            items: vec![domain::PhaseItem {
                number: 12,
                text: "Drop the `sleep`".to_string(),
            }],
        }];
        let out = render_work(&w);
        let section = "could break a non-goal.\n- [3] Goals: it is fast\n  - [12] Drop the \\`sleep\\`\n\
                       - [5] Non-Goals: no cache\n  - no task or success criterion was named for it\n\n## Raw";
        assert!(out.contains(section), "{out}");
    }

    #[test]
    fn write_work_creates_file() {
        let td = tempfile::TempDir::new().unwrap();
        let w = sample_work();
        write_work(td.path(), &w).unwrap();
        let path = td.path().join(".loopr/records/works/wk-xyz/summary.md");
        assert!(path.is_file());
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("# Work wk-xyz"));
    }
}
