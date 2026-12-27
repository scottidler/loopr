#![allow(clippy::unwrap_used)]

use std::time::Duration;

use domain::ProofVerdict;

use super::*;
use crate::proof::tests::{Target, quick, soon};

const LONG: Duration = Duration::from_secs(60);

async fn output(workshop: &mut Workshop<'_>, version: Version, command: &str) -> String {
    let run = workshop.run(version, command, LONG).await.unwrap();
    assert_eq!(run.exit_code, 0, "{}", run.output);
    run.output
}

#[tokio::test]
async fn what_a_reviewer_changes_stays_with_it() {
    let Some(target) = Target::new() else { return };
    let checkouts = target.checkouts(quick(&["touch built"])).await;
    let mut workshop = checkouts.workshop().unwrap();
    let see = "ls . ../other";
    assert_eq!(
        output(&mut workshop, Version::New, see).await,
        ".:\nbuilt\nfeature\nprogram\n\n../other:\nbuilt\nprogram\n"
    );
    let change = "rm feature; touch mine; echo note > ../scratch/note";
    output(&mut workshop, Version::New, change).await;
    assert_eq!(
        output(&mut workshop, Version::Old, "ls . ../other; cat ../scratch/note").await,
        ".:\nbuilt\nprogram\n\n../other:\nbuilt\nmine\nprogram\nnote\n"
    );

    let mut other = checkouts.workshop().unwrap();
    let untouched = "test -e feature && ! test -e mine && ! test -e ../scratch/note";
    output(&mut other, Version::New, untouched).await;
    let proof = checkouts
        .prove("true", "test -e feature && ! test -e mine || exit 10")
        .await;
    assert_eq!(proof.new.verdict(), ProofVerdict::Holds);
    assert_eq!(proof.old.verdict(), ProofVerdict::Broken);

    let folder = workshop.folder.path().to_path_buf();
    drop(workshop);
    assert!(soon(|| !folder.exists()).await, "the changes are still there");
}

#[tokio::test]
async fn code_that_does_not_build_can_be_read() {
    let Some(mut target) = Target::new() else { return };
    let checkouts = target.checkouts(quick(&["test -e feature"])).await;
    let mut workshop = checkouts.workshop().unwrap();
    assert_eq!(output(&mut workshop, Version::Old, "ls").await, "program\n");
    assert_eq!(checkouts.build_commands(), ["test -e feature"]);

    target.audit.base_commit = None;
    let checkouts = target.checkouts(quick(&[])).await;
    let mut workshop = checkouts.workshop().unwrap();
    output(&mut workshop, Version::New, "! test -e ../other").await;
    let old = workshop.run(Version::Old, "ls", LONG).await;
    assert!(old.unwrap_err().to_string().contains("not recorded"));
}
