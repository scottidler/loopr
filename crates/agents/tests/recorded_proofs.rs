//! The proofs of recorded audits, run by loopr.
//!
//! `fixtures/proof/symlink-write.sh` is the script of the recorded audit
//! `audit-20261226/claude-opus-4-7-L38-2.json`. One line is changed: the script
//! gets the folder of the checkout now, and not the path of the program.
//! `old.rs.txt` and `new.rs.txt` are a small `whitespace` without dependencies,
//! with the defect of the recorded one: it looks only at the end of a path for a
//! link.
//!
//! The ignored tests run on the recorded code itself, which is not part of the
//! repo: `cargo test -p agents --test recorded_proofs -- --ignored --nocapture`.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use agents::proof::{Checkouts, ProofConfig};
use domain::{Audit, PlanId, Proof, ProofVerdict};
use tempfile::TempDir;

use repo::{commit, git, init};

#[path = "common/repo.rs"]
mod repo;

const SYMLINK_WRITE: &str = include_str!("fixtures/proof/symlink-write.sh");
const START: &str = "target/debug/whitespace --help";
const CARGO_TOML: (&str, &str) = ("Cargo.toml", include_str!("fixtures/proof/Cargo.toml.txt"));
const OLD: (&str, &str) = ("src/main.rs", include_str!("fixtures/proof/old.rs.txt"));
const NEW: (&str, &str) = ("src/main.rs", include_str!("fixtures/proof/new.rs.txt"));

async fn prove(target: &Path, base: &str, head: &str, start: &str, script: &str) -> Proof {
    let audit = Audit::new(PlanId::new(), 1, Some(base.to_string()), head.to_string());
    let checkouts = Checkouts::make(target, &audit, ProofConfig::default()).await.unwrap();
    checkouts.prove(start, script).await
}

fn verdicts(proof: &Proof) -> (ProofVerdict, ProofVerdict) {
    (proof.old.verdict(), proof.new.verdict())
}

#[tokio::test]
async fn the_symlink_write_holds_on_the_old_code_and_is_broken_on_the_new() {
    if !tools::detect_bwrap_functional() {
        eprintln!("skipped: bwrap is not functional on this host");
        return;
    }
    let target = TempDir::new().unwrap();
    init(target.path());
    let base = commit(target.path(), &[CARGO_TOML, OLD], "old");
    let head = commit(target.path(), &[NEW], "new");
    let proof = prove(target.path(), &base, &head, START, SYMLINK_WRITE).await;
    let wanted = (ProofVerdict::Holds, ProofVerdict::Broken);
    assert_eq!(verdicts(&proof), wanted, "{proof:#?}");
}

fn evidence(path: &str) -> PathBuf {
    std::env::home_dir()
        .unwrap()
        .join(".local/share/loopr/evidence")
        .join(path)
}

/// The recorded repositories are evidence, so a proof may not even touch a ref.
async fn prove_recorded(run: &str, base: &str, head: &str, start: &str, script: &str) -> Proof {
    let target = evidence(run);
    let state = || {
        [
            git(&target, &["--no-optional-locks", "status", "--porcelain"]),
            git(&target, &["show-ref", "--head"]),
        ]
    };
    let before = state();
    let copy = TempDir::new().unwrap();
    git(
        copy.path(),
        &["clone", "-q", "--no-checkout", target.to_str().unwrap(), "."],
    );
    let [base, head] = [base, head].map(|commit| git(&target, &["rev-parse", commit]));
    let proof = prove(copy.path(), &base, &head, start, script).await;
    assert_eq!(state(), before);
    println!("{}", serde_json::to_string_pretty(&proof).unwrap());
    proof
}

#[tokio::test]
#[ignore = "needs the evidence folder"]
async fn the_recorded_code_has_the_symlink_write() {
    let run = "whitespace-run-20261225-225637/target";
    let proof = prove_recorded(run, "c5aa1da", "de522d9", START, SYMLINK_WRITE).await;
    assert_eq!(verdicts(&proof), (ProofVerdict::Holds, ProofVerdict::Broken));
}

/// A Python target whose program is a server, and whose old code lacks the feature.
#[tokio::test]
#[ignore = "needs the evidence folder"]
async fn the_recorded_api_loses_its_bookmarks() {
    let tried = evidence("plan-to-trusted-branch/step5/results/codex/api-a/1.json");
    let tried: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(tried).unwrap()).unwrap();
    let finding = &tried["findings"][0];
    let text = |key: &str| finding[key].as_str().unwrap().to_string();
    let (script, run) = (text("proof_script"), "20261225-031738/run");
    let mut proofs = Vec::new();
    for start in [&text("start_command"), "uv run uvicorn main:app --port 8000"] {
        proofs.push(prove_recorded(run, "8cc0703", "40e63e1", start, &script).await);
    }
    for proof in proofs {
        assert_eq!(verdicts(&proof), (ProofVerdict::Broken, ProofVerdict::Broken));
    }
}
