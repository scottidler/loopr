//! `loopr init` body.
//!
//! Phase 9 of the Tier-1 cleanup expanded init from "seed prompts"
//! into the six-step orchestrator the design doc had always
//! described:
//!
//! 1. `verify_source_guard(target)` — re-confirm we are not pointing
//!    at a loopr source tree.
//! 2. `create_loopr_dir(target)` — mkdir `<target>/.loopr/`.
//! 3. `open_taskstore(target)` — `Store::open` materializes
//!    `<target>/.loopr/taskstore/` on first call.
//! 4. `install_taskstore_hooks(target)` — `Store::install_git_hooks`
//!    in-process. Idempotent; already-installed hooks preserved.
//! 5. `ensure_git_excludes(target)` — `worktree::ensure_loopr_excludes`.
//! 6. `seed_prompts(target, force)` — existing seeder, unchanged.
//!
//! Each step returns a `StepOutcome` and the final report prints one
//! human-readable line per step plus a totals line. Idempotent: a
//! re-run on a fully-initialized target prints `preserved` lines and
//! exits 0.

use std::path::{Path, PathBuf};

use include_dir::{Dir, DirEntry};

use crate::error::LooprError;

/// Per-step result. The detail string is rendered into the output
/// line; `Skipped { reason }` is reserved for steps that intentionally
/// did nothing (e.g. a non-git target where `install_git_hooks` has
/// nothing to attach to).
#[derive(Debug)]
pub enum StepOutcome {
    Created { detail: String },
    Preserved { detail: String },
    Skipped { reason: String },
}

/// Outcome summary printed at the end of `loopr init`. Carries one
/// `StepOutcome` per step plus a tally of seed-prompts results.
#[derive(Debug, Default)]
pub struct InitOutcome {
    pub written: usize,
    pub preserved: usize,
}

#[tracing::instrument(name = "client.init", level = "info", skip_all, fields(target = %target.display(), force), err)]
pub fn run(target: &Path, force: bool) -> Result<(), LooprError> {
    // The four new steps need an async runtime for the taskstore
    // calls; the existing seed_prompts is sync and runs after.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| LooprError::DaemonStartup(format!("init runtime build: {e}")))?;

    let report = rt.block_on(async {
        let guard = step_verify_source_guard(target)?;
        let loopr_dir = step_create_loopr_dir(target)?;
        let config = step_seed_config_template(target)?;
        let taskstore = step_open_taskstore(target).await?;
        let hooks = step_install_taskstore_hooks(target).await?;
        let excludes = step_ensure_git_excludes(target)?;
        let prompts = step_seed_prompts(target, force)?;
        Ok::<_, LooprError>([guard, loopr_dir, config, taskstore, hooks, excludes, prompts])
    })?;

    for (label, outcome) in [
        "source-guard",
        "loopr-dir",
        "config",
        "taskstore",
        "git-hooks",
        "git-excludes",
        "prompts",
    ]
    .iter()
    .zip(report.iter())
    {
        match outcome {
            StepOutcome::Created { detail } => println!("[created] {label}: {detail}"),
            StepOutcome::Preserved { detail } => println!("[preserved] {label}: {detail}"),
            StepOutcome::Skipped { reason } => println!("[skipped] {label}: {reason}"),
        }
    }
    let created = report
        .iter()
        .filter(|o| matches!(o, StepOutcome::Created { .. }))
        .count();
    let preserved = report
        .iter()
        .filter(|o| matches!(o, StepOutcome::Preserved { .. }))
        .count();
    println!(
        "init complete: {created} created, {preserved} preserved at {}",
        target.display()
    );
    Ok(())
}

fn step_verify_source_guard(target: &Path) -> Result<StepOutcome, LooprError> {
    crate::guard::check(target)?;
    // The guard checks; it creates nothing. Report Preserved so a re-run's
    // output doesn't claim a fresh creation that never happened.
    Ok(StepOutcome::Preserved {
        detail: "source-guard passed".to_string(),
    })
}

fn step_create_loopr_dir(target: &Path) -> Result<StepOutcome, LooprError> {
    let dir = target.join(".loopr");
    let preexisting = dir.try_exists().unwrap_or(false);
    std::fs::create_dir_all(&dir).map_err(|e| LooprError::DaemonStartup(format!("mkdir {dir:?}: {e}")))?;
    if preexisting {
        Ok(StepOutcome::Preserved {
            detail: format!(".loopr/ already at {}", dir.display()),
        })
    } else {
        Ok(StepOutcome::Created {
            detail: format!(".loopr/ at {}", dir.display()),
        })
    }
}

/// Documentation-only `config.yml` seed (Phase 12 of
/// `docs/design/2026-07-11-verified-swarm.md`): "no autodetection magic —
/// `loopr init` documents the knob with commented examples." Every line
/// is a comment; `Config::load` treats an all-comment file as a no-op
/// overlay (see `deep_merge`'s `Null` guard), so a fresh `loopr init`
/// changes zero effective behavior. The `integrator.require-validation`
/// default (`true`) still applies and still refuses daemon startup on
/// an empty `validation-commands` list — this file's job is to make the
/// fix (uncomment + fill in a command) one line away, not to pick a
/// command on the operator's behalf.
pub(crate) const CONFIG_TEMPLATE: &str = "\
# loopr config -- local overrides for this target.
# NOT committed to git (.git/info/exclude carries the ignore pattern);
# edit freely.
#
# integrator:
#   Validation runs after every merge, before a Tick is produced.
#   `require-validation` defaults to `true`: an empty `validation-commands`
#   list refuses daemon startup rather than silently skipping validation,
#   so every Tick carries executed proof. Configure the command(s) this
#   repo actually uses, e.g.:
#
#     validation-commands:
#       - \"cargo test\"
#       - \"otto ci\"
#       - \"npm test\"
#
#   Escape hatch (NOT recommended -- Ticks will carry no executed proof):
#   explicitly opt out. The daemon logs a WARN on every boot when this is
#   set.
#
#     require-validation: false
#
# models:
#   The model behind each tier. Every role that does not name a model itself
#   takes the one of a tier, so a new model version is a change here and nowhere
#   else. The audit needs `primary` and `advisor` to differ, Haiku is refused as
#   `primary`, and a model without a known price is refused at startup for
#   every role, because no cost cap could limit it. The defaults:
#
#     primary: claude-sonnet-5-6
#     lightweight: claude-haiku-5-5
#     advisor: claude-opus-5-6
#
# llm:
#   `max-tokens` is the longest reply of the model, in output tokens, for
#   every role. A longer reply is cut off: the complete tool requests of the
#   implementer still run, and the other roles are asked again. Valid: 1 to
#   64000, because Haiku 4.5 cannot write a longer
#   reply. A higher value also means waiting longer for a reply that does not
#   come. The default:
#
#     max-tokens: 32000
#
# audit:
#   When every Work of a Plan has ended, its merged branch is audited before the
#   Plan is complete. What it finds is repaired, and the next audit looks at the
#   repair. `max-repairs` is the number of repairs per Plan, merged or given up. The
#   first one is ordered at once. After one that failed, the model of
#   `agents.director.model` says why, and orders another one, asks you a question
#   about the plan, or gives up. 0 repairs nothing. An audit that takes longer than
#   `time-limit-secs` begins again, at most twice per Plan. A limit of 0 seconds is
#   refused at startup:
#
#     max-repairs: 3
#     time-limit-secs: 7200
#
#   Two reviewers compare the branch with the plan. The first one of `reviewers`
#   is a model, a tier name or a model id, and Haiku is refused. It looks at one
#   goal or non-goal at a time, then at the decisions and the acceptance criteria
#   in groups, and has `sentence-rounds` replies each time. A diff of more than
#   `diff-byte-cap` bytes is replaced by the list of the changed files. With
#   `enabled: false` nobody looks at the branch, and the Plan completes with an
#   audit that says \"skipped\". After a change to the plan it stalls instead:
#
#     enabled: true
#     reviewers: [advisor]
#     sentence-rounds: 20
#     diff-byte-cap: 100000
#
#   The second one is the model `replacement`. It looks at the whole branch in one
#   go, and after a repair at the last change. Its look takes at most
#   `timeout-secs` and `replacement-rounds` replies, and costs at most
#   `replacement-cost-usd` per audit and never more than half of the money that the
#   audit has left. It also answers for a reviewer that cannot say whether the plan
#   demands what the other one has found, so it has to be another model than the
#   first of `reviewers`. `time-limit-secs` has to be at least 2 times as long as
#   `timeout-secs`:
#
#     replacement: primary
#     replacement-rounds: 60
#     replacement-cost-usd: 2.5
#     timeout-secs: 1200
#
#   After a repair that failed, the model of `agents.director.model` can find that
#   the plan itself is the cause, and write new text for some of its items. What
#   the plan promises is yours: no agent changes its Intent, a goal, a non-goal, a
#   decision, a criterion, or a promise under another name such as a constraint. Of
#   the other changes, loopr may apply `max-amendments` per Plan by itself, when
#   `replacement` has said that every promise still holds. So that one has to be another model than the Director's, and only
#   claude-sonnet-5-6 was measured at it. With 0, every change waits for you. What
#   `replacement` says about findings and about changes may cost
#   `answers-cost-usd` per audit, apart from its look:
#
#     max-amendments: 1
#     answers-cost-usd: 1
#
#   loopr needs no other vendor. Codex is an extra: with
#   `reviewers: [advisor, codex]` it looks at the whole branch in the place of
#   `replacement`, and says too whether a change to the plan keeps its promises. In
#   a trial it found one defect that neither Claude model found. Codex runs with your
#   login in a sandbox, without the part of the login that can renew it, and it
#   reaches only chatgpt.com. Its commands can read the rest of the login. It needs
#   the programs `codex` and `socat`. `codex-program` is a name in PATH or an
#   absolute path. `codex-home` is the folder with the login, as an absolute path;
#   without it, $CODEX_HOME or ~/.codex counts. Without `codex` in `reviewers`
#   neither key has an effect, and the daemon warns at its start. One try takes at most
#   `timeout-secs`, and a try that fails gets a second one. `time-limit-secs` has
#   to be at least 4 times as long then. When Codex is missing, fails twice or takes
#   too long, `replacement` looks in its place, and the audit is degraded:
#
#     codex-program: codex
#
#   All audits of a Plan together may cost `max-cost-usd`. That counts against
#   `budgets.per-run-cost-usd` too. Each change to the plan that is applied, by loopr
#   or by you, adds `change-cost-usd`: the round after it looks at everything again,
#   and a repair can follow. So with `max-amendments: 1` and no change of yours, the
#   audits of a Plan cost at most the sum of the two. The question to the Director is
#   in it. `next-round-cost-usd` has to be left for the audit after a repair: the
#   first audit leaves it, unless `max-repairs` is 0, and with less than that no
#   repair is ordered and the Plan stalls. Codex is not in it:
#   loopr does not know its price. Before each call loopr estimates what it can
#   cost, and does not make one that could pass a limit. A reply that is much longer
#   than usual can still pass it, by that one call. When the money ends before every
#   goal and non-goal was looked at, or before a question about a finding is
#   answered, the Plan stalls and goes on after a higher limit and a revival:
#
#     max-cost-usd: 10
#     change-cost-usd: 5
#     next-round-cost-usd: 3
#
#   Every audit also runs `reviewer.check-commands` and
#   `integrator.validation-commands` on the merged branch, each in a new checkout.
#   A red one blocks like a finding, and nobody can overrule it. When the Plan
#   has stalled, `loopr plan override <plan-id> --to active` runs all of them once more.
#   One that cannot run stalls the Plan.
#
#   A finding of an audit needs a proof: a script that loopr runs on the code
#   from before the Plan and on the merged branch. For that, loopr builds both in
#   a sandbox that has a network but no home folder. The proofs run without a
#   network. `build-commands` are bash commands, run in the root of a checkout.
#   Without them loopr runs `cargo build --workspace` for a Cargo.toml and
#   `uv sync` for a uv.lock or a pyproject.toml with a [project]. The limits are
#   for one command and for one run of a proof:
#
#     build-commands:
#       - \"npm ci\"
#     build-timeout-secs: 1800
#     proof-timeout-secs: 90
#
#   `loopr show <plan-id>` and the summary.md of the Plan show what an audit found,
#   what blocks, and the command that overrules a finding.
#
# agents:
#   Per-role model routing (Phase 13). Each of `implementer.model` and
#   `reviewer.model` accepts a tier name (`primary` / `lightweight` /
#   `advisor`, resolved against the `models:` block) or a literal model
#   id. Both default to `primary` -- the same model `llm.model` resolves
#   to today -- so a fresh target's behavior is unchanged until an
#   operator opts in. To split them, put the reviewer on the stronger
#   model. Haiku (the default `lightweight` tier) is refused at startup
#   for both roles. An unknown tier name fails daemon startup with a named
#   error instead of silently routing a role to a nonsense model.
#
#   One attempt of the implementer is one conversation with the model.
#   `max-iterations` is the number of its rounds: one reply and the results
#   of the tools that it asked for. After the last one, loopr proposes what
#   is in the worktree.
#
#   How much of the tool results the model sees, in characters. A longer
#   result loses its middle, and a marker says how to read it.
#   `max-result-chars` is the limit for one result, `max-round-chars` for all
#   results of one round together. Neither may be below 4000.
#
#   `compact-at-tokens`: when a call had more input tokens than this, cached
#   or not, the older messages are replaced by a summary, which one extra
#   call writes. Every round sends the whole conversation again, so a higher
#   value costs more per round.
#
#   `max-file-requests`: how often one phase of a planning doc may ask the
#   Director for files that are not on its list, over all its attempts. One
#   request can name up to 10 files. It has to be at least 1.
#
#   All of these also work in the user file, ~/.config/loopr/loopr.yml. The
#   numbers below are the defaults:
#
#     implementer:
#       model: primary
#       max-iterations: 100
#       max-result-chars: 50000
#       max-round-chars: 100000
#       compact-at-tokens: 150000
#       max-file-requests: 5
#
#   After an accept, the reviewer breaks each new test: one edit removes the
#   behaviour the test is about, `reviewer.check-commands` run again, and a
#   test that stays green sends the Work back. Without check commands no break
#   runs. `breaks-max` is the number of breaks of one review, and
#   `breaks-timeout-secs` the time the checks may run for all of them together.
#   What is over a limit is recorded as unclear and does not block. Both must
#   be at least 1: 0 is refused at startup, because a model call would ask for
#   breaks that never run.
#
#     reviewer:
#       model: advisor
#       breaks-max: 40
#       breaks-timeout-secs: 1800
#
#   `max-failure-chars`: how much the Director sees of one Blocked Work, in
#   characters: its files, criteria and Brief, and why each attempt failed.
#   The newest attempt is cut last. It may not be below 4000.
#   `max-log-chars`: how much it sees of the log of one attempt, when it asks
#   for one. The middle is left out. It may not be below 4000.
#   `max-log-opens`: how many logs it may open before it decides, at least 1.
#   Each one is another model call.
#   `max-request-chars`: how much it sees of each file that a phase asks for,
#   and of the changes so far. The middle is left out. It may not be below 4000.
#
#     director:
#       max-failure-chars: 16000
#       max-log-chars: 20000
#       max-log-opens: 2
#       max-request-chars: 16000
#
# budgets:
#   `max-concurrent-implementers` (Phase 15) bounds how many Works may run
#   their Implementer loop at once across every live Plan -- the brake on
#   the N-plans x M-works LLM fan-out. Defaults to 4. Raise it on a bigger
#   box, lower it to throttle spend:
#
#     max-concurrent-implementers: 4
#
#   `per-run-cost-usd` / `per-work-cost-usd` cap cumulative LLM spend
#   (unlimited by default). A tripped per-run cap soft-pauses new agent
#   spawns. Raise the cap and restart the daemon: the cap is read at its
#   start, so `loopr budget reset` alone does not help:
#
#     per-run-cost-usd: 25.0
#     per-work-cost-usd: 2.0
";

fn step_seed_config_template(target: &Path) -> Result<StepOutcome, LooprError> {
    let config_path = target.join(".loopr").join("config.yml");
    if config_path.exists() {
        return Ok(StepOutcome::Preserved {
            detail: format!("config.yml already present at {}", config_path.display()),
        });
    }
    std::fs::write(&config_path, CONFIG_TEMPLATE)
        .map_err(|e| LooprError::DaemonStartup(format!("write {}: {e}", config_path.display())))?;
    Ok(StepOutcome::Created {
        detail: format!("config.yml template at {}", config_path.display()),
    })
}

async fn step_open_taskstore(target: &Path) -> Result<StepOutcome, LooprError> {
    let taskstore_dir = target.join(store::TASKSTORE_SUBPATH);
    let preexisting = taskstore_dir.try_exists().unwrap_or(false);
    let store = store::Store::open(target)
        .await
        .map_err(|e| LooprError::DaemonStartup(format!("Store::open: {e}")))?;
    // Best-effort close; init's purpose is to materialize the
    // directory, not to keep the Store open. Failure here is non-fatal.
    if let Err(e) = store.close().await {
        tracing::warn!(error = %e, "Store::close after init open failed (non-fatal)");
    }
    if preexisting {
        Ok(StepOutcome::Preserved {
            detail: format!(".loopr/taskstore/ already initialized at {}", taskstore_dir.display()),
        })
    } else {
        Ok(StepOutcome::Created {
            detail: format!(".loopr/taskstore/ initialized at {}", taskstore_dir.display()),
        })
    }
}

async fn step_install_taskstore_hooks(target: &Path) -> Result<StepOutcome, LooprError> {
    let git_dir = target.join(".git");
    if !git_dir.is_dir() {
        // Non-git target: hooks have nothing to attach to. The
        // source-guard already accepts non-git targets for testing
        // purposes, so we report Skipped rather than failing.
        return Ok(StepOutcome::Skipped {
            reason: "target is not a git repository; nothing to install hooks against".to_string(),
        });
    }

    // Detect installation by a taskstore CONTENT marker, not mere filename
    // existence: a husky/user `pre-commit` file would otherwise read as
    // "taskstore installed" and the merge driver — the cultural mitigation
    // for taskstore's documented JSONL-corruption mode — would silently
    // never get installed. The installer (`install_git_hooks`) is itself
    // idempotent and content-aware (taskstore's `install_hook` appends its
    // `taskstore sync` line only when absent), so we ALWAYS run it and use
    // the pre-existing marker only to decide the Created-vs-Preserved label.
    let hooks_dir = git_dir.join("hooks");
    let was_present = hook_has_taskstore_marker(&hooks_dir.join("pre-commit"));

    let store = store::Store::open(target)
        .await
        .map_err(|e| LooprError::DaemonStartup(format!("Store::open for hooks: {e}")))?;
    store
        .install_git_hooks()
        .await
        .map_err(|e| LooprError::DaemonStartup(format!("install_git_hooks: {e}")))?;
    if let Err(e) = store.close().await {
        tracing::warn!(error = %e, "Store::close after install_git_hooks failed (non-fatal)");
    }
    if was_present {
        Ok(StepOutcome::Preserved {
            detail: format!(
                "taskstore hooks + merge driver already installed at {}",
                hooks_dir.display()
            ),
        })
    } else {
        Ok(StepOutcome::Created {
            detail: format!("taskstore hooks + merge driver installed at {}", hooks_dir.display()),
        })
    }
}

/// The content marker taskstore writes into every hook it manages
/// (`# Auto-generated by taskstore\ntaskstore sync\n`). Filename existence
/// alone is insufficient — only this marker distinguishes a taskstore hook
/// from a husky/user hook of the same name.
const TASKSTORE_HOOK_MARKER: &str = "taskstore sync";

fn hook_has_taskstore_marker(hook_path: &Path) -> bool {
    std::fs::read_to_string(hook_path)
        .map(|s| s.contains(TASKSTORE_HOOK_MARKER))
        .unwrap_or(false)
}

fn step_ensure_git_excludes(target: &Path) -> Result<StepOutcome, LooprError> {
    // Mirror the hooks step's git check: on a non-git target, fabricating
    // `.git/info/exclude` would create a phantom `.git/` directory that a
    // SUBSEQUENT init run then mistakes for a real repo and tries to attach
    // hooks against. There is nothing to exclude without a real `.git/`.
    let git_dir = target.join(".git");
    if !git_dir.is_dir() {
        return Ok(StepOutcome::Skipped {
            reason: "target is not a git repository; no .git/info/exclude to manage".to_string(),
        });
    }
    let exclude_path = git_dir.join("info").join("exclude");
    let before_lines = read_line_count(&exclude_path);
    worktree::ensure_loopr_excludes(target)
        .map_err(|e| LooprError::DaemonStartup(format!("ensure_loopr_excludes: {e}")))?;
    let after_lines = read_line_count(&exclude_path);
    if after_lines > before_lines {
        Ok(StepOutcome::Created {
            detail: format!("{} new lines in {}", after_lines - before_lines, exclude_path.display()),
        })
    } else {
        Ok(StepOutcome::Preserved {
            detail: ".git/info/exclude already up to date".to_string(),
        })
    }
}

fn step_seed_prompts(target: &Path, force: bool) -> Result<StepOutcome, LooprError> {
    let prompts_dir = target.join(".loopr").join("prompts");
    let baked = ::context::baked_prompts();
    let outcome = seed_prompts(&prompts_dir, baked, force)?;
    if outcome.written == 0 && outcome.preserved > 0 {
        Ok(StepOutcome::Preserved {
            detail: format!(
                "{} prompt files preserved at {}",
                outcome.preserved,
                prompts_dir.display()
            ),
        })
    } else {
        Ok(StepOutcome::Created {
            detail: format!(
                "{} written, {} preserved at {}",
                outcome.written,
                outcome.preserved,
                prompts_dir.display()
            ),
        })
    }
}

fn read_line_count(path: &Path) -> usize {
    std::fs::read_to_string(path).map(|s| s.lines().count()).unwrap_or(0)
}

/// Walk the baked tree and write each `.pmt` file under `<dest>`.
/// Skips `.gitkeep` placeholders but still ensures their parent
/// directory exists. Default mode preserves any pre-existing file at
/// the destination; `force` overwrites.
pub fn seed_prompts(dest: &Path, baked: &Dir<'_>, force: bool) -> Result<InitOutcome, LooprError> {
    let mut outcome = InitOutcome::default();
    seed_dir(dest, dest, baked, force, &mut outcome)?;
    Ok(outcome)
}

fn seed_dir(
    seed_root: &Path,
    dest: &Path,
    dir: &Dir<'_>,
    force: bool,
    outcome: &mut InitOutcome,
) -> Result<(), LooprError> {
    for entry in dir.entries() {
        match entry {
            DirEntry::Dir(d) => {
                let sub_dest = dest_for(seed_root, dest, d.path())?;
                std::fs::create_dir_all(&sub_dest)
                    .map_err(|e| LooprError::DaemonStartup(format!("mkdir {sub_dest:?}: {e}")))?;
                seed_dir(seed_root, dest, d, force, outcome)?;
            }
            DirEntry::File(f) => {
                let path = f.path();
                let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let sub_dest = dest_for(seed_root, dest, path)?;
                if let Some(parent) = sub_dest.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| LooprError::DaemonStartup(format!("mkdir {parent:?}: {e}")))?;
                }
                if file_name == ".gitkeep" {
                    continue;
                }
                if sub_dest.exists() && !force {
                    outcome.preserved += 1;
                    continue;
                }
                std::fs::write(&sub_dest, f.contents())
                    .map_err(|e| LooprError::DaemonStartup(format!("write {sub_dest:?}: {e}")))?;
                outcome.written += 1;
            }
        }
    }
    Ok(())
}

fn dest_for(seed_root: &Path, dest: &Path, baked_rel: &Path) -> Result<PathBuf, LooprError> {
    let candidate = dest.join(baked_rel);
    if !candidate.starts_with(seed_root) {
        return Err(LooprError::DaemonStartup(format!(
            "init refused to write outside seed root: candidate={candidate:?}, seed_root={seed_root:?}"
        )));
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests;
