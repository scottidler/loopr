//! The check of a change with Codex switched on. A stand-in takes the place of its program, in
//! the real jail, and the model that is asked before it is scripted.

#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicBool, Ordering};

use domain::ReviewerCheck;
use serde_json::json;

use super::*;
use crate::auditor::amendment::all_keep;
use crate::auditor::amendment::tests::{Model, ask_on, changes, keeps};
use crate::auditor::codex::tests::{Stage, say};
use crate::auditor::tests::{Desk, Room};
use crate::auditor::{AuditConfig, MEASURED_CHECKER};

/// A stand-in that answers this.
fn says(answer: &Value) -> String {
    format!("began; {}used 5", say(answer))
}

struct Asked {
    checks: Vec<ReviewerCheck>,
    goes_through: bool,
    /// Somebody needed the checkouts of the audit.
    made_checkouts: bool,
    audit: Audit,
}

/// The model gives `first`, and then Codex is asked, when it is.
async fn asked(first: Value, stand_in: &str, change: impl FnOnce(&mut AuditConfig)) -> Option<Asked> {
    let Stage { room, home, config } = Stage::new(stand_in).await?;
    let mut audit_config = AuditConfig {
        reviewers: vec!["claude-opus-5-6".to_string(), CODEX.to_string()],
        codex_program: Some(config.program),
        codex_home: Some(config.home),
        timeout_secs: 60,
        ..AuditConfig::default()
    };
    change(&mut audit_config);
    let model = Model::new([Ok(first)]);
    let Room {
        target,
        checkouts,
        mut audit,
        ..
    } = room;
    let made = AtomicBool::new(false);
    let making = async {
        made.store(true, Ordering::SeqCst);
        Ok(checkouts)
    };
    let checks = ask_on(&model, &audit_config, &mut audit, making, &Desk::new([]), 0).await;
    let checks = checks.unwrap();
    drop((target, home));
    Some(Asked {
        goes_through: all_keep(&checks, &audit_config),
        checks,
        made_checkouts: made.into_inner(),
        audit,
    })
}

/// What Codex said, and that the model before it said `keeps`.
fn of_codex(asked: &Asked) -> &AmendmentCheck {
    let [first, second] = &asked.checks[..] else {
        panic!("{:?}", asked.checks)
    };
    assert_eq!((first.model.as_str(), second.model.as_str()), (MEASURED_CHECKER, CODEX));
    assert_eq!(first.check, AmendmentCheck::Keeps);
    &second.check
}

#[tokio::test]
async fn two_keeps_let_a_change_through() {
    let stand_in = format!(
        r#"[[ $question == *"You check a change to a plan."*"JSON object with \`answer\` and \`items\`"*"promise: [1], [3]."*"other words"*"finding 8 shows it"* ]] || exit 8
        [[ $question != *{MEASURED_CHECKER}* ]] || exit 7
        grep -q '"keeps"' /work/codex-home/schema.json || exit 6
        {}"#,
        says(&keeps())
    );
    let Some(asked) = asked(keeps(), &stand_in, |_| {}).await else {
        return;
    };
    assert_eq!(of_codex(&asked), &AmendmentCheck::Keeps);
    assert!(asked.goes_through && asked.made_checkouts);
    let of_codex = asked.audit.reviewers.iter().find(|r| r.model == CODEX).unwrap();
    assert_eq!(
        (of_codex.job, of_codex.unpriced_tokens.unwrap().input),
        (ReviewerJob::Amendment, 5)
    );
}

#[tokio::test]
async fn one_changes_keeps_a_change_out_with_the_words_of_both() {
    let objects = changes(&[(3, "It is narrower.")]);
    let Some(second) = asked(keeps(), &says(&objects), |_| {}).await else {
        return;
    };
    let said = AmendmentCheck::Changes {
        items: vec![3],
        why: "[3] It is narrower.".to_string(),
    };
    assert_eq!(of_codex(&second), &said);
    assert!(!second.goes_through);

    // Codex is not asked when the first one objects.
    let first = asked(objects, &says(&keeps()), |_| {}).await.unwrap();
    assert_eq!(first.checks[0].check, said);
    assert!(
        matches!(&first.checks[1].check, AmendmentCheck::NotAsked { why } if why.contains(MEASURED_CHECKER)),
        "{:?}",
        first.checks
    );
    assert!(!first.goes_through && !first.made_checkouts);
    assert!(first.audit.reviewers.iter().all(|r| r.model != CODEX));
}

#[tokio::test]
async fn without_an_answer_of_codex_that_counts_a_change_stays_out() {
    let wrong_number = says(&changes(&[(10, "x")]));
    let missing: fn(&mut AuditConfig) = |config| config.codex_program = Some("no-such-codex".into());
    let installed: fn(&mut AuditConfig) = |_| {};
    for (stand_in, change, why) in [
        ("exit 3", installed, "Its second try: it ended with exit 3"),
        ("began; say 'no JSON'", installed, "`items` is not a list"),
        (&wrong_number, installed, "10 is not the number of an item of the plan"),
        ("true", missing, "codex is not installed"),
    ] {
        let Some(asked) = asked(keeps(), stand_in, change).await else {
            return;
        };
        let check = of_codex(&asked);
        assert!(
            matches!(check, AmendmentCheck::NoAnswer { why: said } if said.contains(why)),
            "{why}: {check:?}"
        );
        assert!(!asked.goes_through);
    }
}

/// The second try is in the same conversation.
#[tokio::test]
async fn a_wrong_number_goes_back_to_codex() {
    let stand_in = format!(
        r#"if [ -z "$thread" ]; then {}; exit; fi
        [[ $question == *"This answer does not count"*"10 is not the number"* ]] || exit 8
        {}"#,
        says(&changes(&[(10, "x")])),
        says(&json!({ "answer": "keeps", "items": [] }))
    );
    let Some(asked) = asked(keeps(), &stand_in, |_| {}).await else {
        return;
    };
    assert!(asked.goes_through, "{:?}", asked.checks);
}
