#![allow(clippy::unwrap_used)]

use super::*;
use crate::proof::tests::Target;

#[tokio::test]
async fn the_diff_is_shown_whole_or_as_the_list_of_its_files() {
    let Some(target) = Target::new() else { return };
    let (base, head) = (target.audit.base_commit.clone().unwrap(), &target.audit.head_commit);
    // A program that the target names for its diffs.
    target.git(&["config", "diff.external", "false"]);
    let of = async |cap: usize| changes(target.path(), Some(&base), head, cap).await.unwrap();
    let AuditChanges::Diff(diff) = of(10_000).await else {
        panic!("no diff")
    };
    assert!(
        diff.starts_with("diff --git a/feature b/feature\n") && diff.ends_with("+text\n"),
        "{diff}"
    );
    assert_eq!(of(diff.len()).await, AuditChanges::Diff(diff.clone()));
    assert_eq!(
        of(diff.len() - 1).await,
        AuditChanges::Files("+1 -0 feature".to_string())
    );
}

#[tokio::test]
async fn the_records_of_loopr_are_left_out() {
    let Some(target) = Target::new() else { return };
    let before = target.audit.head_commit.clone();
    std::fs::create_dir(target.path().join(".loopr")).unwrap();
    std::fs::write(target.path().join(".git/info/exclude"), "").unwrap();
    let after = target.commit(".loopr/reviews.jsonl");
    let of = async |base: Option<&str>| changes(target.path(), base, &after, 10_000).await;
    assert_eq!(of(Some(&before)).await, Ok(AuditChanges::None));
    assert_eq!(of(None).await, Ok(AuditChanges::None));
    let unknown = of(Some("0123456789")).await.unwrap_err();
    assert!(
        unknown.contains("the diff of the branch could not be made"),
        "{unknown}"
    );
}
