//! What a record says about the files of an attempt.

use domain::{ChangedFile, ChangedFiles, FailedAttempt, FailureCause, FileState};

use super::*;

fn files(changed: &ChangedFiles) -> &[ChangedFile] {
    match changed {
        ChangedFiles::Known { files, more: 0 } => files,
        other => panic!("{other:?}"),
    }
}

/// Path, added, removed, own edit.
fn lines(changed: &ChangedFiles) -> Vec<(&str, Option<u32>, Option<u32>, bool)> {
    files(changed)
        .iter()
        .map(|f| (f.path.as_str(), f.added, f.removed, f.own_edit))
        .collect()
}

#[tokio::test]
async fn the_changed_files_tell_an_edit_from_carried_code() {
    let rig = Rig::new(&["src/", "link"]);
    // Carried into the attempt.
    std::fs::write(rig.file("src/b.txt"), "carried\n").unwrap();
    std::fs::write(rig.file("src/carried.txt"), "1\n2\n").unwrap();
    std::fs::write(rig.file("src/undone.txt"), "carried\n").unwrap();
    let edits = "printf 'needle one\\nmore\\n' > src/a.txt; rm src/undone.txt; \
        printf '\\0\\1' > src/bin; echo x > stray.txt; ln -s src/a.txt link; echo '1' > 'src/ä b.txt'";
    let turns = vec![Does::Ask(vec![bash(edits)]), Does::Fail];
    let (kept, _) = rig.attempt(turns, ImplementerConfig::default()).await;
    let changed = kept.unwrap().changed_files;
    let expected = [
        ("link", Some(1), Some(0), true),
        ("src/a.txt", Some(1), Some(0), true),
        ("src/bin", None, None, true),
        ("src/undone.txt", Some(0), Some(0), true),
        ("src/ä b.txt", Some(1), Some(0), true),
        ("src/b.txt", Some(1), Some(1), false),
        ("src/carried.txt", Some(2), Some(0), false),
    ];
    assert_eq!(lines(&changed), expected);
    assert_eq!(files(&changed)[3].state, FileState::AsInBase);
    assert_eq!(changed.own_edit(), Some(true));
}

/// Two attempts with the same code. The second one gets it carried and makes no
/// edit.
#[tokio::test]
async fn an_attempt_without_an_edit_says_so_and_does_not_differ() {
    let rig = Rig::new(&["src/"]);
    let edit = "echo x > src/a.txt; rm src/b.txt; chmod +x src/a.txt; echo x > stray.txt";
    let (first, _) = rig
        .attempt(
            vec![Does::Ask(vec![bash(edit)]), Does::Fail],
            ImplementerConfig::default(),
        )
        .await;
    let first = first.unwrap().changed_files;
    let (second, _) = rig
        .attempt(
            vec![Does::Ask(vec![bash("echo y > stray.txt")]), Does::Panic],
            ImplementerConfig::default(),
        )
        .await;
    let second = second.unwrap().changed_files;
    assert_eq!((first.own_edit(), second.own_edit()), (Some(true), Some(false)));
    assert_eq!(files(&second)[1].state, FileState::Gone);
    let entry = |changed_files| FailedAttempt {
        attempt: 1,
        bundle_id: None,
        implementer_run: None,
        cause: FailureCause::LlmError,
        reason: String::new(),
        changed_files,
        guidance: None,
    };
    let (first, second) = (entry(first), entry(second));
    assert_eq!(second.differs_from(&first).unwrap(), Vec::<&str>::new());

    std::fs::set_permissions(
        rig.file("src/a.txt"),
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .unwrap();
    let (third, _) = rig.attempt(vec![Does::Fail], ImplementerConfig::default()).await;
    let third = entry(third.unwrap().changed_files);
    assert_eq!(third.differs_from(&second).unwrap(), ["src/a.txt"]);
}

#[tokio::test]
async fn what_git_cannot_tell_is_unknown() {
    let rig = Rig::new(&["src/"]);
    let turns = vec![Does::Ask(vec![bash("mv .git gone")]), Does::Fail];
    let (kept, _) = rig.attempt(turns, ImplementerConfig::default()).await;
    assert_eq!(kept.unwrap().changed_files, ChangedFiles::Unknown);
    std::fs::rename(rig.file("gone"), rig.file(".git")).unwrap();

    // A nested repository is not read, so its content can be anything.
    let turns = vec![
        Does::Ask(vec![bash("git init -q src/nested; echo x > src/nested/f")]),
        Does::Fail,
    ];
    let (kept, _) = rig.attempt(turns, ImplementerConfig::default()).await;
    assert_eq!(kept.unwrap().changed_files, ChangedFiles::Unknown);
}

/// The cap cuts carried files before own edits.
#[tokio::test]
async fn a_long_list_is_cut_and_keeps_the_edits() {
    let rig = Rig::new(&["src/"]);
    for n in 0..205 {
        std::fs::write(rig.file(&format!("src/f{n:03}.txt")), "x\n").unwrap();
    }
    let turns = vec![Does::Ask(vec![bash("echo y > src/z.txt")]), Does::Fail];
    let (kept, _) = rig.attempt(turns, ImplementerConfig::default()).await;
    let ChangedFiles::Known { files, more } = kept.unwrap().changed_files else {
        panic!("unknown");
    };
    assert_eq!((files.len(), more), (200, 6));
    assert_eq!((files[0].path.as_str(), files[0].own_edit), ("src/z.txt", true));
}

/// The review of a Bundle can end in a later daemon, so the Bundle has them too.
#[tokio::test]
async fn every_bundle_has_the_files_and_the_run_of_its_implementer() {
    let config = ImplementerConfig {
        max_iterations: 1,
        ..ImplementerConfig::default()
    };
    for (last, forced) in [(Some(propose()), false), (None, true)] {
        let rig = Rig::new(&["src/"]);
        let turn = Does::Ask([write("src/a.txt", "x\n")].into_iter().chain(last).collect());
        let (_, lines_of_trace) = rig.attempt(vec![turn], config.clone()).await;
        let ended = of_kind(&lines_of_trace, "attempt")[0];
        assert_eq!(ended["data"]["outcome"], "bundle");
        let saved = rig.saved.0.lock().unwrap().remove(0);
        assert_eq!(saved.force_proposed, forced);
        assert_eq!(lines(&saved.changed_files), [("src/a.txt", Some(1), Some(1), true)]);
        assert_eq!(saved.implementer_run.as_deref(), Some("pc-tests"));
    }
}
