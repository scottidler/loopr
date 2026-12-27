//! Canary test for the baked `.pmt` tree: enumerates every template
//! the production code paths depend on by name, asserting each is
//! registered under the baked-only loader. Fails fast if a `.pmt`
//! file is renamed, deleted, or its parent directory restructured
//! without updating the corresponding Rust call sites.
//!
//! This is the lightweight Phase 5 CI guard described in the design
//! doc `docs/design/2026-04-24-prompts-on-disk.md`. A full v4-style
//! placeholder cross-checker (parse `{{var}}` from `.pmt` against
//! Rust render-context struct fields) is not implemented; handlebars
//! strict mode catches missing-variable mismatches at render time
//! (Phase 2 loader test) and the per-template render tests in
//! `implementer/tests.rs`, `reviewer/tests.rs`, and the decomposer
//! prompt tests exercise the production contexts against their
//! templates end-to-end. That coverage subsumes a static checker.

#![allow(clippy::unwrap_used, clippy::type_complexity)]

use context::PromptLoader;
use serde_json::json;

type RequiredTemplate = (&'static str, fn() -> serde_json::Value);

/// Every template name a production caller renders by string. Adding
/// a new caller in any crate REQUIRES adding the corresponding name
/// here so this canary catches a missing baked file at CI time
/// rather than at first runtime invocation.
const REQUIRED_TEMPLATES: &[RequiredTemplate] = &[
    ("agents/implementer/instructions.pmt", || json!({})),
    ("agents/implementer/assignment.pmt", || {
        json!({
            "work_id": "wk-test",
            "work_title": "test",
            "worktree_path": "/tmp/wt",
            "brief": "```\nbuild it\n```\n",
            "acceptance_criteria": [],
            "rejected_bundle_reason": null,
        })
    }),
    ("agents/reviewer/rules.pmt", || json!({})),
    ("agents/reviewer/bundle.pmt", || {
        json!({
            "work_title": "test",
            "work_id": "wk-test",
            "brief": "```\nbuild it\n```\n",
            "acceptance_criteria": [],
            "bundle": {
                "id": "bd-test",
                "branch_name": "loopr/test",
                "head_commit_display": "(none)",
                "paths_display": "(none)",
                "loc_changed_display": "0",
                "force_proposed": false,
                "claims": []
            },
            "recorded_runs_section": "(none recorded)",
            "evidence_section": "### Diff\n(empty)\n",
        })
    }),
    ("agents/reviewer/breaks.pmt", || json!({"other_sources": false})),
    ("agents/reviewer/targets.pmt", || {
        json!({
            "tests": "```\nsrc/lib.rs: tests::a\n```\n",
            "unlisted": null,
            "sources": [],
            "own_sources": [],
            "left_out": null,
            "new_tests": true,
            "misfits": [],
            "lost": [],
            "green": [],
            "others_settled": false,
            "rules": "[13] (Goals) walk",
            "only_rules": false,
        })
    }),
    ("agents/director/orders.pmt", || json!({})),
    ("agents/director/state.pmt", || {
        json!({
            "plan_id": "pl-test",
            "mode": "Normal",
            "max_work_attempts": 3,
            "works": [],
            "bundles": [],
            "blocked": [],
            "note_count": 0,
            "operator_notes": [],
            "omitted_notes": 0,
            "shown_notes": 0,
        })
    }),
    ("agents/director/files.pmt", || json!({})),
    ("agents/director/request.pmt", || {
        json!({
            "doc": "```\n[1] build it\n```\n",
            "title": "Phase 1",
            "allowed_files": [],
            "tasks": [],
            "criteria": [],
            "brief": null,
            "others": [],
            "earlier": [],
            "changes": null,
            "changes_note": "",
            "files": [],
        })
    }),
    ("decompose/work/rules.pmt", || json!({"tree": "(empty)"})),
    (
        "decompose/work/plan.pmt",
        || json!({"goal": "test", "prev_error": null, "prev_reply": null}),
    ),
    (
        "decompose/doc/owners.pmt",
        || json!({"doc": "# A", "final_audit": true}),
    ),
    ("decompose/doc/goals.pmt", || {
        json!({
            "goals": [{"number": 1, "place": "Goals", "text": "it is there"}],
            "prev_error": null,
        })
    }),
];

#[test]
fn every_required_baked_template_renders() {
    let loader = PromptLoader::new(None, None).expect("baked tree must compile");
    for (name, ctx_fn) in REQUIRED_TEMPLATES {
        let ctx = ctx_fn();
        let rendered = loader
            .render(name, &ctx)
            .unwrap_or_else(|e| panic!("baked template {name} failed to render with stub ctx: {e}"));
        assert!(
            !rendered.trim().is_empty(),
            "baked template {name} rendered to empty string"
        );
    }
}
