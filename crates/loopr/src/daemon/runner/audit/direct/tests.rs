#![allow(clippy::unwrap_used)]

use domain::{Bundle, PlanId, Severity, Verdict};
use tempfile::TempDir;

use super::*;
use crate::daemon::context::tests::shutdown::{ctx_for_test, git, one_commit_repo};

/// Write `content` to `file` on the branch that is checked out, and return the commit.
fn commit(repo: &Path, file: &str, content: &str) -> String {
    std::fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "-q", "-m", "a change"]);
    git(repo, &["rev-parse", "HEAD"])
}

fn audit(plan: &PlanId, round: u32, head: &str) -> Audit {
    Audit::new(plan.clone(), round, None, head.to_string())
}

fn repair(audit: &Audit, direction: Option<usize>, status: WorkStatus) -> Work {
    let mut work = Work::new(audit.plan_id.clone(), "repair".to_string());
    work.fixes_audit = Some(audit.id.clone());
    work.direction = direction;
    work.status = status;
    work.files = vec!["tool.sh".to_string()];
    work
}

fn bundle(work: &Work, attempt: u32, base: &str, head: &str) -> Bundle {
    let mut bundle = Bundle::new(work.id.clone(), format!("loopr/{}-{attempt}", work.id), Vec::new());
    bundle.base_commit = Some(base.to_string());
    bundle.head_commit = Some(head.to_string());
    bundle
}

fn review(bundle: &Bundle, round: u32, message: &str) -> Review {
    let issue = domain::ReviewIssue {
        severity: Severity::Error,
        file: "tool.sh".to_string(),
        line: None,
        message: message.to_string(),
        suggestion: None,
    };
    let verdict = Verdict::Reject {
        reason: message.to_string(),
    };
    let (id, model) = (bundle.id.clone(), "a model".to_string());
    Review::new(id, round, verdict, String::new(), vec![issue], Vec::new(), model)
}

#[tokio::test]
async fn it_collects_the_changes_and_how_the_given_up_repairs_ended() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path();
    let base = one_commit_repo(repo);
    let first = commit(repo, "tool.sh", "one\n");
    let second = commit(repo, "tool.sh", "by hand\n");
    let ctx = ctx_for_test(repo.to_path_buf()).await;
    let plan = PlanId::new();
    let audits = [audit(&plan, 1, &first), audit(&plan, 2, &second)];
    // The store lists the newest change first, and one repair was merged.
    let works = [
        repair(&audits[1], Some(0), WorkStatus::Superseded),
        repair(&audits[0], None, WorkStatus::Done),
        repair(&audits[1], None, WorkStatus::Abandoned),
    ];
    let [directed, _, undirected] = &works;
    let shown = [
        bundle(undirected, 1, &base, &first),
        bundle(undirected, 2, &first, &second),
    ];
    let gone = bundle(directed, 1, &first, &"0".repeat(40));
    for bundle in shown.iter().chain([&gone]) {
        ctx.store.bundles().create(bundle.clone()).await.unwrap();
    }
    for review in [
        review(&shown[0], 1, "of the first attempt"),
        review(&shown[1], 1, "of an older round"),
        review(&shown[1], 2, "of the last round"),
    ] {
        ctx.store.reviews().create(review).await.unwrap();
    }

    let past = Past::collect(&ctx.store, &ctx.target, 100_000, &works, &audits)
        .await
        .unwrap();
    let history = past.shown(&works, &audits, 5);
    let [earlier] = &history.earlier[..] else {
        panic!("{:?}", history.earlier)
    };
    let AuditChanges::Diff(diff) = &earlier.changes else {
        panic!("{:?}", earlier.changes)
    };
    assert_eq!(earlier.audit.id, audits[0].id);
    assert!(diff.contains("-one\n+by hand"), "{diff}");

    let ids: Vec<_> = history.given_up.iter().map(|g| &g.work.id).collect();
    assert_eq!(ids, [&undirected.id, &directed.id], "the oldest first");
    let mut messages: Vec<_> = history.given_up[0]
        .reviews
        .iter()
        .map(|r| r.reasons[0].message.as_str())
        .collect();
    messages.sort();
    assert_eq!(messages, ["of the first attempt", "of the last round"]);
    let LastBundle::Changes(AuditChanges::Diff(diff)) = &history.given_up[0].last_bundle else {
        panic!("{:?}", history.given_up[0].last_bundle)
    };
    assert!(diff.contains("+by hand"), "the last attempt: {diff}");
    assert_eq!(history.given_up[1].last_bundle, LastBundle::Gone);
    assert_eq!((history.repairs_left, history.max_repairs), (2, 5));
}

#[tokio::test]
async fn a_repair_without_a_bundle_has_no_code() {
    let dir = TempDir::new().unwrap();
    let head = one_commit_repo(dir.path());
    let ctx = ctx_for_test(dir.path().to_path_buf()).await;
    let audits = [audit(&PlanId::new(), 1, &head)];
    let works = [repair(&audits[0], None, WorkStatus::Abandoned)];
    let past = Past::collect(&ctx.store, &ctx.target, 100_000, &works, &audits)
        .await
        .unwrap();
    let history = past.shown(&works, &audits, 3);
    assert_eq!(history.given_up[0].last_bundle, LastBundle::None);
    assert!(history.earlier.is_empty());
}

#[test]
fn a_repair_may_change_the_files_of_every_work() {
    let audit = audit(&PlanId::new(), 1, "c1");
    let with = |files: &[&str]| {
        let mut work = repair(&audit, None, WorkStatus::Done);
        work.files = files.iter().map(|f| f.to_string()).collect();
        work
    };
    let works = [with(&["b.rs", "a.rs"]), with(&["a.rs", "docs/"])];
    assert_eq!(allowed_files(&works), ["a.rs", "b.rs", "docs/"]);
    let one_without = [works.as_slice(), &[with(&[])]].concat();
    assert_eq!(allowed_files(&one_without), [""; 0], "that one may change every file");
}
