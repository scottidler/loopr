//! Each old setup is made by `taskstore` itself, as `loopr init` did it.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::symlink;

use crate::tests::repo::Repo;

use super::*;

const LINE: &str = ".taskstore/*.jsonl merge=taskstore-merge";
const PRE_COMMIT: &str = ".git/hooks/pre-commit";

fn install(repo_path: &Path) {
    let store = taskstore::Store::open_at(repo_path.join(".loopr/taskstore")).unwrap();
    store.install_git_hooks().unwrap();
}

fn remove(repo: &Repo) -> SetupReport {
    remove_taskstore_setup(repo.path()).unwrap()
}

/// `user` as `file`, then the install and the removal. Returns the report.
fn round_trip(repo: &Repo, file: &str, user: &str) -> SetupReport {
    repo.write(file, user);
    install(repo.path());
    assert_ne!(repo.read(file).unwrap(), user, "the install changed nothing");
    let report = remove(repo);
    assert_eq!(repo.read(file).as_deref(), Some(user));
    report
}

/// How the report names what happened to `file`.
fn taken(report: &SetupReport, file: &str) -> Option<TakenAway> {
    report.removed.iter().find(|p| p.file == file).map(|p| p.taken)
}

fn kept(report: &SetupReport, file: &str) -> Option<KeptReason> {
    report.kept.iter().find(|p| p.file == file).map(|p| p.reason.clone())
}

#[test]
fn all_of_an_untouched_setup_goes() {
    let repo = Repo::new();
    let config = repo.read(CONFIG).unwrap();
    install(repo.path());
    for file in HOOKS.iter().chain([&ATTRIBUTES]) {
        assert!(repo.read(file).is_some(), "{file} was not installed");
    }
    assert!(repo.read(CONFIG).unwrap().contains("taskstore-merge"));

    let report = remove(&repo);

    for file in HOOKS.iter().chain([&ATTRIBUTES]) {
        assert_eq!(repo.read(file), None, "{file}");
        assert_eq!(taken(&report, file), Some(TakenAway::WholeFile));
    }
    assert_eq!(repo.read(CONFIG).unwrap(), config);
    assert_eq!(taken(&report, CONFIG), Some(TakenAway::MergeDriver));
    assert_eq!(report.kept, []);
}

#[test]
fn a_second_run_changes_nothing() {
    let repo = Repo::new();
    repo.write(PRE_COMMIT, "#!/bin/sh\nmake lint\n");
    install(repo.path());
    assert!(!remove(&repo).is_empty());
    let after = repo.read(CONFIG);
    assert!(remove(&repo).is_empty());
    assert_eq!(repo.read(PRE_COMMIT).unwrap(), "#!/bin/sh\nmake lint\n");
    assert_eq!(repo.read(CONFIG), after);
}

#[test]
fn a_repo_without_the_setup_keeps_its_hooks_without_a_word() {
    let repo = Repo::new();
    repo.write(PRE_COMMIT, "#!/bin/sh\nmake lint\n");
    repo.write(ATTRIBUTES, "*.png binary\n");
    assert!(remove(&repo).is_empty());
    assert_eq!(repo.read(PRE_COMMIT).unwrap(), "#!/bin/sh\nmake lint\n");
    assert_eq!(repo.read(ATTRIBUTES).unwrap(), "*.png binary\n");
}

#[test]
fn a_hook_of_the_user_gets_its_bytes_back() {
    for user in ["#!/bin/sh\nmake lint\n", "#!/bin/sh\nmake lint", ""] {
        let repo = Repo::new();
        let report = round_trip(&repo, PRE_COMMIT, user);
        assert_eq!(
            taken(&report, PRE_COMMIT),
            Some(TakenAway::EndOfHook { is_executable: true }),
            "{user:?}"
        );
        let mode = fs::metadata(repo.path().join(PRE_COMMIT)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "the mode that taskstore set stays");
    }
}

/// Somebody has switched it off since then.
#[test]
fn a_hook_that_is_not_executable_is_not_called_that() {
    let repo = Repo::new();
    repo.write(PRE_COMMIT, "#!/bin/sh\nmake lint\n");
    install(repo.path());
    fs::set_permissions(repo.path().join(PRE_COMMIT), fs::Permissions::from_mode(0o644)).unwrap();
    let report = remove(&repo);
    assert_eq!(
        taken(&report, PRE_COMMIT),
        Some(TakenAway::EndOfHook { is_executable: false })
    );
    assert!(!report.to_string().contains("executable"), "{report}");
    let mode = fs::metadata(repo.path().join(PRE_COMMIT)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
}

#[test]
fn a_hook_with_lines_after_ours_stays_whole() {
    let repo = Repo::new();
    install(repo.path());
    let edited = format!("{}make lint\n", HOOK_TEXT.whole);
    repo.write(PRE_COMMIT, &edited);
    let report = remove(&repo);
    assert_eq!(repo.read(PRE_COMMIT).unwrap(), edited);
    assert_eq!(kept(&report, PRE_COMMIT), Some(KeptReason::Edited));
}

/// `taskstore` appends nothing to a hook that has the command, so all of it is
/// the user's, its last line too.
#[test]
fn a_command_that_the_user_wrote_stays() {
    let block = "#!/bin/sh\nif command -v taskstore; then\n  taskstore sync\nfi\n";
    for user in [block.to_string(), format!("{block}taskstore sync")] {
        let repo = Repo::new();
        repo.write(PRE_COMMIT, &user);
        install(repo.path());
        let report = remove(&repo);
        assert_eq!(repo.read(PRE_COMMIT).unwrap(), user);
        assert_eq!(kept(&report, PRE_COMMIT), Some(KeptReason::Edited));
    }
}

#[test]
fn a_folder_with_the_name_of_a_hook_is_no_hook() {
    let repo = Repo::new();
    repo.write(".git/hooks/pre-commit/notes", "taskstore sync");
    assert!(remove(&repo).is_empty());
}

#[test]
fn untracked_attributes_of_the_user_get_their_bytes_back() {
    for user in ["*.png binary\n", "*.png binary"] {
        let repo = Repo::new();
        let report = round_trip(&repo, ATTRIBUTES, user);
        assert_eq!(taken(&report, ATTRIBUTES), Some(TakenAway::EndOfFile));
    }
}

#[test]
fn tracked_attributes_without_the_line_are_clean_again() {
    let repo = Repo::new();
    repo.commit(ATTRIBUTES, "*.png binary\n");
    let report = round_trip(&repo, ATTRIBUTES, "*.png binary\n");
    assert_eq!(taken(&report, ATTRIBUTES), Some(TakenAway::EndOfFile));
    assert_eq!(repo.git(&["status", "--porcelain", "--", ATTRIBUTES]), "");
}

#[test]
fn attributes_that_are_tracked_with_the_line_stay() {
    let repo = Repo::new();
    install(repo.path());
    repo.git(&["add", ATTRIBUTES]);
    repo.git(&["commit", "--quiet", "-m", "attributes"]);
    let report = remove(&repo);
    assert_eq!(repo.read(ATTRIBUTES).unwrap(), format!("{LINE}\n"));
    assert_eq!(kept(&report, ATTRIBUTES), Some(KeptReason::Tracked));
    assert_eq!(repo.git(&["status", "--porcelain", "--", ATTRIBUTES]), "");
    // The rest of the setup is not held back by it.
    assert_eq!(repo.read(PRE_COMMIT), None);
}

/// The merge of a Plan refuses a tree with a staged change, so it does harm.
#[test]
fn attributes_that_are_only_staged_stay_and_are_called_staged() {
    let unborn = Repo::unborn();
    let (new, changed) = (Repo::new(), Repo::new());
    changed.commit(ATTRIBUTES, "*.png binary\n");
    for repo in [unborn, new, changed] {
        install(repo.path());
        let (content, before) = (repo.read(ATTRIBUTES), repo.git(&["ls-files", "--stage"]));
        repo.git(&["add", ATTRIBUTES]);
        let staged = repo.git(&["ls-files", "--stage"]);
        assert_ne!(staged, before);
        let report = remove(&repo);
        assert_eq!(kept(&report, ATTRIBUTES), Some(KeptReason::Staged));
        assert!(
            report.to_string().contains("staged and not committed"),
            "the user is told: {report}"
        );
        assert_eq!(repo.read(ATTRIBUTES), content);
        assert_eq!(repo.git(&["ls-files", "--stage"]), staged);

        // What the report says to do. Out of the index, ours goes at the next start.
        repo.git(&["reset", "--quiet", "--", ATTRIBUTES]);
        assert!(taken(&remove(&repo), ATTRIBUTES).is_some());
        assert_eq!(repo.git(&["status", "--porcelain", "--", ATTRIBUTES]), "");
    }
}

#[test]
fn attributes_with_lines_after_ours_stay_whole() {
    let repo = Repo::new();
    install(repo.path());
    let edited = format!("{LINE}\n*.png binary\n");
    repo.write(ATTRIBUTES, &edited);
    let report = remove(&repo);
    assert_eq!(repo.read(ATTRIBUTES).unwrap(), edited);
    assert_eq!(kept(&report, ATTRIBUTES), Some(KeptReason::Edited));
}

#[test]
fn a_merge_section_that_was_changed_stays() {
    for (key, value) in [("driver", "my-merge %O %A %B"), ("recursive", "binary")] {
        let repo = Repo::new();
        install(repo.path());
        repo.git(&["config", &format!("{MERGE_SECTION}.{key}"), value]);
        let config = repo.read(CONFIG);
        let report = remove(&repo);
        assert_eq!(repo.read(CONFIG), config, "{key}");
        assert_eq!(kept(&report, CONFIG), Some(KeptReason::Edited));
    }
}

/// It would go with the section, although it is about the next one.
#[test]
fn a_comment_of_the_user_after_the_merge_section_stays() {
    let repo = Repo::new();
    install(repo.path());
    let config = repo.read(CONFIG).unwrap() + "# my aliases\n[alias]\n\tst = status\n";
    repo.write(CONFIG, &config);
    let report = remove(&repo);
    assert_eq!(repo.read(CONFIG).unwrap(), config);
    assert_eq!(kept(&report, CONFIG), Some(KeptReason::Edited));
}

/// A section that follows, with a comment of its own, holds nothing back.
#[test]
fn the_next_section_of_the_user_stays() {
    let repo = Repo::new();
    let before = repo.read(CONFIG).unwrap();
    let next = "[alias]\n\t# short\n\tst = status\n";
    install(repo.path());
    repo.write(CONFIG, &(repo.read(CONFIG).unwrap() + next));
    assert_eq!(taken(&remove(&repo), CONFIG), Some(TakenAway::MergeDriver));
    assert_eq!(repo.read(CONFIG).unwrap(), before + next);
}

#[test]
fn another_merge_driver_of_the_user_stays() {
    let repo = Repo::new();
    repo.git(&["config", "merge.ours.driver", "true"]);
    let config = repo.read(CONFIG);
    install(repo.path());
    remove(&repo);
    assert_eq!(repo.read(CONFIG), config);
}

#[test]
fn a_repo_with_records_of_its_own_keeps_the_whole_setup() {
    let repo = Repo::new();
    install(repo.path());
    repo.write(".taskstore/tasks.jsonl", "{}\n");
    let config = repo.read(CONFIG);
    let report = remove(&repo);
    assert_eq!(report.removed, []);
    assert_eq!(report.kept.len(), HOOKS.len() + 2);
    assert!(report.kept.iter().all(|p| p.reason == KeptReason::OwnRecords));
    assert_eq!(repo.read(PRE_COMMIT).unwrap(), HOOK_TEXT.whole);
    assert_eq!(repo.read(ATTRIBUTES).unwrap(), format!("{LINE}\n"));
    assert_eq!(repo.read(CONFIG), config);
}

/// What `taskstore sync` leaves in `.taskstore/` is no record.
#[test]
fn a_taskstore_folder_without_records_holds_nothing_back() {
    let repo = Repo::new();
    install(repo.path());
    repo.write(".taskstore/.version", "1\n");
    assert_eq!(remove(&repo).kept, []);
    assert_eq!(repo.read(".taskstore/.version").unwrap(), "1\n");
}

#[test]
fn a_symlink_is_left_alone() {
    for file in [PRE_COMMIT, ATTRIBUTES, CONFIG] {
        let repo = Repo::new();
        let real = format!("real-{}", file.replace('/', "-"));
        let (link, real_path) = (repo.path().join(file), repo.path().join(&real));
        install(repo.path());
        fs::rename(&link, &real_path).unwrap();
        symlink(&real_path, &link).unwrap();
        let content = repo.read(&real);
        let report = remove(&repo);
        assert_eq!(repo.read(&real), content, "{file}");
        assert!(link.is_symlink(), "{file}");
        assert_eq!(kept(&report, file), Some(KeptReason::Symlink(file.into())));
    }
}

#[test]
fn a_symlink_to_nothing_is_no_part_of_the_setup() {
    for target in ["gone", ATTRIBUTES] {
        let repo = Repo::new();
        symlink(target, repo.path().join(ATTRIBUTES)).unwrap();
        assert!(remove(&repo).is_empty(), "{target}");
        assert!(repo.path().join(ATTRIBUTES).is_symlink());
    }
}

#[test]
fn hooks_behind_a_symlink_are_left_alone() {
    let repo = Repo::new();
    install(repo.path());
    let hooks = repo.path().join(".git/hooks");
    fs::rename(&hooks, repo.path().join("shared")).unwrap();
    symlink(repo.path().join("shared"), &hooks).unwrap();
    let report = remove(&repo);
    assert_eq!(repo.read("shared/pre-commit").unwrap(), HOOK_TEXT.whole);
    assert_eq!(
        kept(&report, PRE_COMMIT),
        Some(KeptReason::Symlink(".git/hooks".into()))
    );
    assert_eq!(taken(&report, ATTRIBUTES), Some(TakenAway::WholeFile));
}

#[test]
fn a_linked_worktree_is_skipped() {
    let repo = Repo::new();
    install(repo.path());
    let linked = repo.linked_worktree();
    fs::write(linked.path().join(ATTRIBUTES), format!("{LINE}\n")).unwrap();
    assert!(remove_taskstore_setup(linked.path()).unwrap().is_empty());
    assert!(linked.path().join(ATTRIBUTES).exists());
    assert_eq!(repo.read(PRE_COMMIT).unwrap(), HOOK_TEXT.whole);
    assert!(repo.read(CONFIG).unwrap().contains("taskstore-merge"));
}

#[test]
fn a_folder_without_git_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(ATTRIBUTES), format!("{LINE}\n")).unwrap();
    assert!(remove_taskstore_setup(tmp.path()).unwrap().is_empty());
    assert!(tmp.path().join(ATTRIBUTES).exists());
}

#[test]
fn an_error_names_the_file() {
    let repo = Repo::new();
    symlink(".taskstore", repo.path().join(".taskstore")).unwrap();
    let error = remove_taskstore_setup(repo.path()).unwrap_err().to_string();
    assert!(error.contains(".taskstore: "), "{error}");
}

#[test]
fn the_report_says_what_went_and_what_stayed() {
    let repo = Repo::new();
    assert_eq!(remove(&repo).to_string(), "no old taskstore setup");
    repo.write(PRE_COMMIT, "#!/bin/sh\n");
    install(repo.path());
    repo.write(ATTRIBUTES, &format!("{LINE}\n*.png binary\n"));
    for hook in &HOOKS[2..] {
        fs::remove_file(repo.path().join(hook)).unwrap();
    }
    assert_eq!(
        remove(&repo).to_string(),
        "removed `taskstore sync` from the end of .git/hooks/pre-commit, which stays executable; \
         removed .git/hooks/post-merge; \
         removed merge.taskstore-merge from .git/config; \
         left `.taskstore/*.jsonl merge=taskstore-merge` in .gitattributes (it is not as taskstore writes it)"
    );
}
