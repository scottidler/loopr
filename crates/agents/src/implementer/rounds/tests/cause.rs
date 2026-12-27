//! Every way in which an attempt ends without a Bundle has its cause.

use domain::FailureCause;

use super::*;
use crate::implementer::AttemptStoreError;

type Prepare = fn(&Path);

fn nothing(_: &Path) {}

/// Two commits that cancel each other out.
fn back_and_forth(worktree: &Path) {
    std::fs::write(worktree.join("README.md"), "changed\n").unwrap();
    run(worktree, &["commit", "-q", "-am", "work"]);
    run(worktree, &["revert", "--no-edit", "HEAD"]);
}

fn stray_commit(worktree: &Path) {
    std::fs::write(worktree.join("stray.txt"), "x\n").unwrap();
    run(worktree, &["add", "stray.txt"]);
    run(worktree, &["commit", "-q", "-m", "own commit"]);
}

fn rounds(limit: u32) -> ImplementerConfig {
    ImplementerConfig {
        max_iterations: limit,
        ..ImplementerConfig::default()
    }
}

#[tokio::test]
async fn every_end_of_an_attempt_has_its_cause() {
    let name = |s: &str| s.to_string();
    let quiet = || says("All done!", StopReason::EndTurn);
    let idle = |n: u32| Model::of((0..n).map(|n| asks([bash(&format!("echo {n}"))])));
    let failing = || Model::of((0..5).map(|n| asks([read(&format!("absent-{n}"))])));
    let full = || Turn {
        stop_reason: StopReason::ContextFull,
        ..asks([bash("true"), bash("true")])
    };
    let refusal = Turn {
        stop_reason: StopReason::Refusal,
        ..quiet()
    };
    let paid = Usage {
        model: Some("claude-sonnet-4-6".to_string()),
        output_tokens: 20_000,
        ..Usage::default()
    };
    let capped = ImplementerConfig {
        per_work_cost_cap_usd: Some(0.01),
        ..ImplementerConfig::default()
    };
    let unusable_message = ("commit_changes", json!({ "message": "a\u{0}b" }));
    let cases: Vec<(FailureCause, Model, ImplementerConfig, Prepare)> = vec![
        (
            FailureCause::AskedForHelp,
            Model::of([asks([stop()])]),
            rounds(9),
            nothing,
        ),
        (FailureCause::RoundsUsedUp { limit: 3 }, idle(3), rounds(3), nothing),
        (
            FailureCause::NoToolUsed,
            Model::of([quiet(), quiet()]),
            rounds(9),
            nothing,
        ),
        (FailureCause::NothingToPropose, idle(1), rounds(1), back_and_forth),
        (
            FailureCause::OutOfScope,
            Model::of([asks([write("README.md")])]),
            rounds(1),
            stray_commit,
        ),
        (
            FailureCause::ActionRepeated { tool: name("bash") },
            Model::of([asks([bash("true"), bash("true"), bash("true")])]),
            rounds(9),
            nothing,
        ),
        (
            FailureCause::RepliesCutOff {
                limit: name("llm.max-tokens 20000"),
            },
            Model::of((0..4).map(|_| cut_off(asks([write("README.md")])))),
            rounds(9),
            nothing,
        ),
        (
            FailureCause::RepliesCutOff {
                limit: name("the context window"),
            },
            (0..4)
                .fold(Model::default(), |model, _| model.then(full()))
                .summary(Ok(("so far", Usage::default()))),
            ImplementerConfig {
                max_repeat_action: 100,
                ..rounds(9)
            },
            nothing,
        ),
        (
            FailureCause::ToolsFailed { tool: name("read") },
            failing(),
            rounds(9),
            nothing,
        ),
        // The commit did not run, so it is not what failed.
        (
            FailureCause::ToolsFailed { tool: name("read") },
            Model::of((0..5).map(|n| asks([read(&format!("absent-{n}")), commit()]))),
            rounds(9),
            nothing,
        ),
        (FailureCause::ModelRefused, Model::of([refusal]), rounds(9), nothing),
        (
            FailureCause::CostCap,
            Model::default().then_with(asks([bash("true")]), paid),
            capped,
            nothing,
        ),
        (
            FailureCause::LlmError,
            Model::default().fails(fatal("no")),
            rounds(9),
            nothing,
        ),
        (
            FailureCause::GitError,
            Model::of([asks([write("README.md"), unusable_message])]),
            rounds(9),
            nothing,
        ),
    ];
    for (cause, model, config, prepare) in cases {
        let played = play_with(model, config, &["README.md"], real_tools(), prepare).await;
        let error = played.result.as_ref().expect_err("no Bundle");
        assert_eq!(error.cause(), cause, "{error}");
    }
}

/// Code is there, and it is too much to propose. The attempt still ended at its
/// limit.
#[tokio::test]
async fn a_tripped_guard_keeps_the_limit_that_ended_the_attempt() {
    let config = ImplementerConfig {
        max_force_propose_file_size_bytes: 1,
        ..rounds(1)
    };
    let model = Model::of([asks([write("a.txt")])]);
    let played = play_with(model, config, &[], real_tools(), nothing).await;
    let error = played.result.as_ref().unwrap_err();
    assert_eq!(error.cause(), FailureCause::RoundsUsedUp { limit: 1 });
    assert!(error.to_string().contains("guard tripped"), "{error}");
}

#[test]
fn what_loopr_itself_cannot_do_is_the_environment() {
    let store: ImplementerError = AttemptStoreError::Persist("disk full".to_string()).into();
    assert_eq!(store.cause(), FailureCause::environment("the store"));
    let prompt: ImplementerError = ContextError::Assembly("no text".to_string()).into();
    assert_eq!(
        prompt.cause(),
        FailureCause::environment("the prompt of the implementer")
    );
}
