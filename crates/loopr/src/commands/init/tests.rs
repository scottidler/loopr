#![allow(clippy::unwrap_used)]

use std::fs;

use super::seed_prompts;

#[test]
fn seed_into_empty_target_writes_all_files() {
    let dest = tempfile::tempdir().unwrap();
    let baked = ::context::baked_prompts();
    let outcome = seed_prompts(dest.path(), baked, false).unwrap();
    assert!(outcome.written > 0, "expected to write at least one file");
    assert_eq!(outcome.preserved, 0);
    // The implementer system prompt is the load-bearing file: assert it landed.
    let implementer = dest.path().join("agents/implementer/instructions.pmt");
    assert!(implementer.exists(), "expected {implementer:?}");
    let content = fs::read_to_string(&implementer).unwrap();
    assert!(content.contains("You are an Implementer agent"));
}

#[test]
fn seed_skips_gitkeep_files_but_creates_their_parents() {
    let dest = tempfile::tempdir().unwrap();
    let baked = ::context::baked_prompts();
    let _ = seed_prompts(dest.path(), baked, false).unwrap();
    let chat_dir = dest.path().join("chat");
    let plan_dir = dest.path().join("decompose/plan");
    assert!(chat_dir.is_dir(), "chat/ dir should exist");
    assert!(plan_dir.is_dir(), "decompose/plan/ dir should exist");
    assert!(!chat_dir.join(".gitkeep").exists(), ".gitkeep must NOT be written");
    assert!(!plan_dir.join(".gitkeep").exists(), ".gitkeep must NOT be written");
}

#[test]
fn seed_preserves_existing_edits_under_default_merge() {
    let dest = tempfile::tempdir().unwrap();
    let baked = ::context::baked_prompts();
    // First seed populates everything.
    seed_prompts(dest.path(), baked, false).unwrap();
    // User edits one file.
    let target_file = dest.path().join("agents/implementer/instructions.pmt");
    fs::write(&target_file, "USER EDITED CONTENT").unwrap();
    // Re-seed without force.
    let outcome = seed_prompts(dest.path(), baked, false).unwrap();
    assert_eq!(outcome.written, 0, "merge mode must not overwrite anything");
    assert!(outcome.preserved > 0);
    let content = fs::read_to_string(&target_file).unwrap();
    assert_eq!(content, "USER EDITED CONTENT");
}

#[test]
fn seed_force_overwrites_existing_edits() {
    let dest = tempfile::tempdir().unwrap();
    let baked = ::context::baked_prompts();
    seed_prompts(dest.path(), baked, false).unwrap();
    let target_file = dest.path().join("agents/implementer/instructions.pmt");
    fs::write(&target_file, "USER EDITED CONTENT").unwrap();
    let outcome = seed_prompts(dest.path(), baked, true).unwrap();
    assert!(
        outcome.written > 0,
        "force mode must overwrite at least the edited file"
    );
    let content = fs::read_to_string(&target_file).unwrap();
    assert!(content.contains("You are an Implementer agent"));
    assert!(!content.contains("USER EDITED CONTENT"));
}

// ---------------------------------------------------------------------------
// Phase 9 (Tier-1 cleanup): six-step init.
// `run` is sync; it spins up a small tokio runtime internally for the
// async steps. We exercise the full sequence end-to-end against a
// synthetic git repo.
// ---------------------------------------------------------------------------

fn init_git_repo(path: &std::path::Path) {
    use std::process::Command;
    let run = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "test"]);
    run(&["config", "commit.gpgsign", "false"]);
    run(&["commit", "--allow-empty", "-q", "-m", "initial"]);
}

#[test]
fn run_creates_loopr_dir_taskstore_excludes_and_prompts_on_fresh_target() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());

    super::run(td.path(), false).unwrap();

    assert!(td.path().join(".loopr").is_dir());
    assert!(td.path().join(".loopr/taskstore").is_dir());
    assert!(td.path().join(".loopr/prompts").is_dir());
    assert!(
        td.path()
            .join(".loopr/prompts/agents/implementer/instructions.pmt")
            .exists()
    );
    assert!(td.path().join(".git/info/exclude").exists());
}

#[test]
fn run_is_idempotent_on_already_initialized_target() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());
    super::run(td.path(), false).unwrap();
    // Second run must not error and must preserve everything.
    super::run(td.path(), false).unwrap();
    assert!(td.path().join(".loopr/taskstore").is_dir());
}

#[test]
fn run_seeds_config_template_documenting_the_validation_knob() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());

    super::run(td.path(), false).unwrap();

    let config_path = td.path().join(".loopr/config.yml");
    assert!(config_path.exists());
    let body = std::fs::read_to_string(&config_path).unwrap();
    assert!(body.contains("validation-commands"), "documents the knob: {body}");
    assert!(
        body.contains("require-validation"),
        "documents the escape hatch: {body}"
    );
    // Phase 12: the template is documentation-only (every line a
    // comment) so it changes zero effective config.
    assert!(
        body.lines()
            .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')),
        "every line must be a comment: {body}"
    );
}

#[test]
fn step_seed_config_template_preserves_an_existing_config_yml() {
    let td = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(td.path().join(".loopr")).unwrap();
    std::fs::write(
        td.path().join(".loopr/config.yml"),
        "integrator:\n  validation-commands:\n    - \"cargo test\"\n",
    )
    .unwrap();

    let outcome = super::step_seed_config_template(td.path()).unwrap();
    assert!(matches!(outcome, super::StepOutcome::Preserved { .. }));
    let body = std::fs::read_to_string(td.path().join(".loopr/config.yml")).unwrap();
    assert!(body.contains("cargo test"), "operator config not clobbered: {body}");
}

#[test]
fn step_create_loopr_dir_reports_preserved_when_dir_exists() {
    let td = tempfile::tempdir().unwrap();
    std::fs::create_dir(td.path().join(".loopr")).unwrap();
    let outcome = super::step_create_loopr_dir(td.path()).unwrap();
    assert!(matches!(outcome, super::StepOutcome::Preserved { .. }));
}

#[test]
fn step_create_loopr_dir_reports_created_when_fresh() {
    let td = tempfile::tempdir().unwrap();
    let outcome = super::step_create_loopr_dir(td.path()).unwrap();
    assert!(matches!(outcome, super::StepOutcome::Created { .. }));
}

// ---------------------------------------------------------------------------
// Phase 8: init + target correctness.
// ---------------------------------------------------------------------------

#[test]
fn excludes_step_skips_on_non_git_target() {
    // Finding 2: a non-git target must not fabricate `.git/info/exclude`
    // (which a later run would then mistake for a real repo).
    let td = tempfile::tempdir().unwrap();
    let outcome = super::step_ensure_git_excludes(td.path()).unwrap();
    assert!(matches!(outcome, super::StepOutcome::Skipped { .. }), "got {outcome:?}");
    assert!(!td.path().join(".git").exists(), ".git must not be fabricated");
}

#[test]
fn run_on_non_git_target_does_not_fabricate_git_dir() {
    let td = tempfile::tempdir().unwrap();
    super::run(td.path(), false).unwrap();
    assert!(td.path().join(".loopr").is_dir());
    assert!(
        !td.path().join(".git").exists(),
        ".git must not be fabricated on a non-git target"
    );
}

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The hooks that git would run, and the keys of the merge driver.
fn setup_of(repo: &std::path::Path) -> (Vec<String>, String) {
    let hooks = fs::read_dir(repo.join(".git/hooks")).into_iter().flatten();
    let mut hooks: Vec<_> = hooks
        .map(|hook| hook.unwrap().file_name().into_string().unwrap())
        .filter(|hook| !hook.ends_with(".sample"))
        .collect();
    hooks.sort();
    (hooks, git(repo, &["config", "--local", "--get-regexp", "^merge\\."]))
}

#[test]
fn run_leaves_the_repo_as_git_sees_it_unchanged() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());
    super::run(td.path(), false).unwrap();
    assert_eq!(git(td.path(), &["status", "--porcelain"]), "");
    assert_eq!(setup_of(td.path()), (vec![], String::new()));
}

/// As `loopr init` up to v0.7.27 left a target.
fn install_the_old_setup(repo: &std::path::Path) {
    let store = taskstore::Store::open_at(repo.join(".loopr/taskstore")).unwrap();
    store.install_git_hooks().unwrap();
}

#[test]
fn run_takes_the_old_setup_away_and_keeps_the_hook_of_the_user() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());
    let hook = td.path().join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\necho husky\n").unwrap();
    install_the_old_setup(td.path());
    assert_eq!(setup_of(td.path()).0.len(), 5);

    let outcome = super::step_take_setup_away(td.path()).unwrap();
    assert!(
        matches!(&outcome, super::StepOutcome::Removed { detail } if detail.contains(".gitattributes")),
        "{outcome:?}"
    );
    install_the_old_setup(td.path());
    super::run(td.path(), false).unwrap();
    assert_eq!(setup_of(td.path()), (vec!["pre-commit".to_string()], String::new()));
    assert_eq!(fs::read_to_string(&hook).unwrap(), "#!/bin/sh\necho husky\n");
    assert_eq!(git(td.path(), &["status", "--porcelain"]), "");

    let outcome = super::step_take_setup_away(td.path()).unwrap();
    assert!(matches!(outcome, super::StepOutcome::Skipped { .. }), "{outcome:?}");
}

/// The setup goes first: its `pre-commit` fails without `taskstore` on the PATH, and
/// then the commit that the message asks for is not possible.
#[test]
fn run_refuses_tracked_records_after_the_setup_is_gone() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());
    fs::create_dir_all(td.path().join(".loopr/taskstore")).unwrap();
    fs::write(td.path().join(".loopr/taskstore/works.jsonl"), "a record\n").unwrap();
    git(td.path(), &["add", "--force", ".loopr/taskstore/works.jsonl"]);
    install_the_old_setup(td.path());

    let refused = super::run(td.path(), false).unwrap_err().to_string();
    let command = format!("git -C {} rm -r --cached", td.path().display());
    assert!(refused.contains(&command), "{refused}");
    assert!(refused.contains("loopr does not start"), "{refused}");
    assert_eq!(setup_of(td.path()).0, Vec::<String>::new());
    let exclude = fs::read_to_string(td.path().join(".git/info/exclude")).unwrap_or_default();
    assert!(!exclude.contains(".loopr/"), "hidden before git let go: {exclude}");
    assert!(!td.path().join(".loopr/config.yml").exists());
}

#[test]
fn run_in_a_linked_worktree_hides_the_files_and_leaves_the_hooks_alone() {
    let (main, linked) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    init_git_repo(main.path());
    install_the_old_setup(main.path());
    let before = setup_of(main.path());
    let folder = linked.path().to_str().unwrap();
    git(main.path(), &["worktree", "add", "--quiet", "--detach", folder]);

    super::run(linked.path(), false).unwrap();
    assert_eq!(git(linked.path(), &["status", "--porcelain"]), "");
    assert_eq!(setup_of(main.path()), before);
    let outcome = super::step_take_setup_away(linked.path()).unwrap();
    assert!(
        matches!(&outcome, super::StepOutcome::Skipped { reason } if reason.contains("main worktree")),
        "{outcome:?}"
    );
}

#[test]
fn excludes_step_counts_what_is_new() {
    let td = tempfile::tempdir().unwrap();
    init_git_repo(td.path());
    let first = super::step_ensure_git_excludes(td.path()).unwrap();
    assert!(matches!(first, super::StepOutcome::Created { .. }), "{first:?}");
    let second = super::step_ensure_git_excludes(td.path()).unwrap();
    assert!(matches!(second, super::StepOutcome::Preserved { .. }), "{second:?}");
}

#[test]
fn implementer_numbers_are_in_the_template_with_their_defaults() {
    let defaults = agents::AgentsConfig::default().implementer;
    for line in [
        format!("#       max-iterations: {}\n", defaults.max_iterations),
        format!("#       max-result-chars: {}\n", defaults.max_result_chars),
        format!("#       max-round-chars: {}\n", defaults.max_round_chars),
        format!("#       compact-at-tokens: {}\n", defaults.compact_at_tokens),
        format!("#       max-file-requests: {}\n", defaults.max_file_requests),
    ] {
        assert!(super::CONFIG_TEMPLATE.contains(&line), "missing: {line}");
    }
}

#[test]
fn the_limits_of_the_director_are_in_the_template_with_their_defaults() {
    let defaults = agents::AgentsConfig::default().director;
    let line = format!(
        "#     director:\n#       max-failure-chars: {}\n#       max-log-chars: {}\n#       max-log-opens: {}\n\
         #       max-request-chars: {}\n",
        defaults.max_failure_chars, defaults.max_log_chars, defaults.max_log_opens, defaults.max_request_chars
    );
    assert!(super::CONFIG_TEMPLATE.contains(&line), "missing: {line}");
}

#[test]
fn reviewer_break_limits_are_in_the_template_with_their_defaults() {
    let defaults = agents::AgentsConfig::default().reviewer;
    for line in [
        format!("#       breaks-max: {}\n", defaults.breaks_max),
        format!("#       breaks-timeout-secs: {}\n", defaults.breaks_timeout_secs),
    ] {
        assert!(super::CONFIG_TEMPLATE.contains(&line), "missing: {line}");
    }
    assert!(super::CONFIG_TEMPLATE.contains("0 is refused at startup"));
}

#[test]
fn the_audit_is_in_the_template_with_its_defaults() {
    let defaults = agents::auditor::AuditConfig::default();
    let lines = format!(
        "#     max-repairs: {}\n#     time-limit-secs: {}\n",
        defaults.max_repairs, defaults.time_limit_secs
    );
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    let lines = format!(
        "#     build-timeout-secs: {}\n#     proof-timeout-secs: {}\n",
        defaults.build_timeout_secs, defaults.proof_timeout_secs
    );
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    // The template names tiers, and each tier stands for the default of its role.
    let tiers = llm::ModelTiers::default();
    assert_eq!(defaults.reviewers, [tiers.resolve("advisor")]);
    assert_eq!(defaults.replacement, tiers.resolve("primary"));
    let lines = format!(
        "#     enabled: {}\n#     reviewers: [advisor]\n#     sentence-rounds: {}\n#     diff-byte-cap: {}\n",
        defaults.enabled, defaults.sentence_rounds, defaults.diff_byte_cap
    );
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    let lines = format!(
        "#     max-amendments: {}\n#     answers-cost-usd: {}\n",
        agents::auditor::DEFAULT_MAX_AMENDMENTS,
        defaults.answers_cost_usd
    );
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    assert!(super::CONFIG_TEMPLATE.contains(&format!("#   {} was measured", agents::auditor::MEASURED_CHECKER)));
    let lines = format!("#     codex-program: {}\n", defaults.codex_program().display());
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    assert!(super::CONFIG_TEMPLATE.contains("`codex-home`") && defaults.codex_home.is_none());
    let lines = format!(
        "#     replacement: primary\n#     replacement-rounds: {}\n#     replacement-cost-usd: {}\n#     \
         timeout-secs: {}\n",
        defaults.replacement_rounds, defaults.replacement_cost_usd, defaults.timeout_secs
    );
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    let lines = format!(
        "#     max-cost-usd: {}\n#     change-cost-usd: {}\n#     next-round-cost-usd: {}\n",
        defaults.max_cost_usd, defaults.change_cost_usd, defaults.next_round_cost_usd
    );
    assert!(super::CONFIG_TEMPLATE.contains(&lines), "missing: {lines}");
    assert!(super::CONFIG_TEMPLATE.contains("\n# audit:\n"));
}
