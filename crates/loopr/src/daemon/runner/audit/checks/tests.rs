#![allow(clippy::unwrap_used)]

use domain::PlanId;
use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::shutdown::{ctx_for_test, one_commit_repo};

struct Checked {
    _dir: TempDir,
    ctx: Arc<DaemonContext<llm::AnthropicClient>>,
    audit: Audit,
}

async fn checked(of_reviews: &[&str], after_merges: &[&str]) -> Checked {
    let dir = TempDir::new().unwrap();
    let head = one_commit_repo(dir.path());
    let mut ctx = ctx_for_test(dir.path().to_path_buf()).await;
    let owned = |commands: &[&str]| commands.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    let config = Arc::get_mut(&mut ctx).unwrap();
    config.reviewer_config.check_commands = owned(of_reviews);
    config.integrator_config.validation_commands = owned(after_merges);
    let audit = Audit::new(PlanId::new(), 1, None, head);
    Checked { _dir: dir, ctx, audit }
}

fn exits(checks: &[AuditCheck]) -> Vec<(CheckKind, i32)> {
    checks.iter().map(|check| (check.kind, check.exit_code)).collect()
}

use CheckKind::{Merge, Review};

/// Without a shell, `&&` and what follows are arguments of `true`.
#[tokio::test]
async fn the_same_command_runs_in_both_ways() {
    let both = ["true && false"];
    let Checked { ctx, audit, _dir } = checked(&both, &both).await;
    let checks = run(&ctx, &audit).await.unwrap();
    assert_eq!(exits(&checks), [(Review, 0), (Merge, 1)]);
}

#[tokio::test]
async fn no_command_sees_what_another_one_has_changed() {
    let Checked { ctx, audit, _dir } = checked(
        &["touch left-over"],
        &["test ! -e left-over", "touch left-over; exit 3"],
    )
    .await;
    let checks = run(&ctx, &audit).await.unwrap();
    assert_eq!(exits(&checks), [(Review, 0), (Merge, 0), (Merge, 3)]);
}

#[tokio::test]
async fn a_result_counts_for_the_commands_that_ran() {
    let Checked { ctx, mut audit, _dir } = checked(&["true"], &["true", "exit 3"]).await;
    assert!(!are_current(&ctx, &audit));
    let first = run(&ctx, &audit).await.unwrap();
    replace(&mut audit, first.clone());
    assert!(are_current(&ctx, &audit) && audit.earlier_checks.is_empty());
    let of_another_kind = checked(&["true", "true"], &["exit 3"]).await;
    assert!(!are_current(&of_another_kind.ctx, &audit));
    let without_the_red_one = checked(&["true"], &["true"]).await;
    assert!(!are_current(&without_the_red_one.ctx, &audit));
    assert!(audit.degraded.is_empty());

    let again = without_the_red_one;
    let checks = run(&again.ctx, &again.audit).await.unwrap();
    replace(&mut audit, checks);
    assert_eq!((audit.checks.len(), &audit.earlier_checks), (2, &first));
    let gone = "the configured check `exit 3` ended with exit 3, and it is not configured any more, so it did not \
                run again on the same commit";
    assert_eq!(audit.degraded, [gone], "nobody knows what it would say now");
    assert!(!audit.is_blocked(), "the config belongs to the user");
}

/// Only a red one is worth a word, and one that is still red blocks by itself.
#[tokio::test]
async fn a_check_that_was_green_or_is_red_again_does_not_degrade_the_audit() {
    let Checked { ctx, mut audit, _dir } = checked(&["true"], &["exit 3"]).await;
    let first = run(&ctx, &audit).await.unwrap();
    replace(&mut audit, first);
    let without_the_green_one = checked(&[], &["exit 3"]).await;
    let checks = run(&without_the_green_one.ctx, &without_the_green_one.audit)
        .await
        .unwrap();
    replace(&mut audit, checks);
    assert_eq!((audit.checks.len(), audit.earlier_checks.len()), (1, 2));
    assert!(audit.degraded.is_empty(), "{:?}", audit.degraded);
    assert!(audit.is_blocked());
}
