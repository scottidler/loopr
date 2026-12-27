#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicUsize, Ordering};

use domain::ProofRun;

use super::*;
use crate::proof::tests::{Target, quick};

/// One green check, or one that cannot run.
#[derive(Default)]
struct Configured {
    runs: AtomicUsize,
    cannot_run: bool,
}

impl CheckRunner for Configured {
    fn run<'a>(&'a self, _: &'a Path, _: &'a [String]) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let run = ProofRun {
            exit_code: 0,
            output: String::new(),
        };
        let holds = ProofRuns {
            not_run: None,
            runs: vec![run.clone(), run],
        };
        let mut green = outcome(&proof("make test", "", None), Some(&holds), 0);
        green.environment_error = self.cannot_run.then(|| "no make".to_string());
        Box::pin(async { vec![green] })
    }
}

fn proof(name: &str, script: &str, overruled: Option<&str>) -> FixProof {
    FixProof {
        name: name.to_string(),
        start_command: "true".to_string(),
        script: script.to_string(),
        overruled: overruled.map(str::to_string),
    }
}

fn with(target: &Target, commit: &str, proofs: Vec<FixProof>) -> WithProofs {
    WithProofs {
        configured: Arc::new(Configured::default()),
        target: target.path().to_path_buf(),
        commit: commit.to_string(),
        audit: target.audit.id.clone(),
        config: quick(&[]),
        proofs,
    }
}

async fn run(checks: &WithProofs) -> Vec<(String, i32, Option<String>)> {
    let outcomes = checks.run(Path::new("/"), &[]).await;
    let ended = outcomes
        .into_iter()
        .map(|o| (o.command, o.exit_code, o.environment_error));
    ended.collect()
}

#[tokio::test]
async fn a_proof_is_green_only_when_it_holds_on_the_commit_of_the_bundle() {
    let Some(target) = Target::new() else { return };
    let proofs = vec![
        proof("no feature", "test ! -e feature || exit 10", None),
        proof("no answer", "exit 7", None),
        proof("overruled", "exit 10", Some("the plan allows it")),
    ];
    let new = target.audit.head_commit.clone();
    let green = || ("make test".to_string(), 0, None);
    let checks = with(&target, &new, proofs.clone());
    let ended = |name: &str, code| (name.to_string(), code, None);
    assert_eq!(
        run(&checks).await,
        [
            green(),
            ended("no feature", 10),
            ended("no answer", 7),
            ended("overruled", -1)
        ]
    );
    let overruled = checks.run(Path::new("/"), &[]).await.pop().unwrap();
    assert_eq!(overruled.overruled.as_deref(), Some("the plan allows it"));
    assert!(!overruled.is_red(), "nobody has to repair it");
    // The commit of the repair, and not the one that the audit looked at.
    let old = target.audit.base_commit.clone().unwrap();
    assert_eq!(run(&with(&target, &old, proofs)).await[1], ended("no feature", 0));
}

#[tokio::test]
async fn code_that_does_not_build_is_red_and_a_missing_commit_is_no_result() {
    let Some(target) = Target::new() else { return };
    let mut checks = with(&target, &target.audit.head_commit, vec![proof("holds", "exit 0", None)]);
    checks.config = quick(&["echo no compiler; exit 1"]);
    let outcomes = checks.run(Path::new("/"), &[]).await;
    assert!(
        outcomes[1].is_red() && outcomes[1].combined_output.contains("no compiler"),
        "{outcomes:?}"
    );

    let checks = with(
        &target,
        "0123456789012345678901234567890123456789",
        vec![proof("holds", "exit 0", None)],
    );
    let ended = run(&checks).await;
    assert!(
        ended[1].2.as_ref().unwrap().contains("could not be checked out"),
        "{ended:?}"
    );
}

/// Nothing is built then: the review ends, or the run is about a broken test.
#[tokio::test]
async fn the_proofs_wait_for_the_configured_checks_and_stay_out_of_the_breaks() {
    let Some(target) = Target::new() else { return };
    let mut checks = with(&target, "no commit", vec![proof("holds", "exit 0", None)]);
    assert_eq!(checks.run_untraced(Path::new("/"), &[]).await.len(), 1);
    checks.configured = Arc::new(Configured {
        cannot_run: true,
        ..Configured::default()
    });
    let ended = run(&checks).await;
    assert_eq!((ended.len(), ended[0].2.as_deref()), (1, Some("no make")));
}
