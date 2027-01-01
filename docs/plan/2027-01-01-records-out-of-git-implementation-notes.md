# Implementation notes: Keep loopr's records out of git

Planning doc: [2027-01-01-records-out-of-git.md](2027-01-01-records-out-of-git.md)

## Phase 1: The three functions

### Design decisions
- `SetupReport { removed, kept }` with a `Display` of one line: `setup.rs`. `loopr init` prints it as it is, and the daemon logs it. `is_empty()` says that nothing of the setup was there, so a start in a clean repo has nothing to log. Each removal is also logged when it happens, so an error halfway does not hide what went before it.
- `RecordsPlace` is `Index`, `Revision(rev)` or `Change(rev)`: `records.rs`. The callers of Phase 2 choose the text of their message by it.
- `records_in_change(repo, branch, rev)` is a sibling of `records_in_git`: it answers for a Bundle, by its change and not by its tree. It asks each merge base, because a merge with two of them can bring records that differ from only one.
- `records_ignored(repo)` asks `git check-ignore`: `excludes.rs`. The plan wants the question after the excludes are written, and the two callers of Phase 2 need it as a value. Ask it only after `records_in_git`: git says "not ignored" for a file that it tracks.
- Our end is cut with `set_len`, so the user's bytes are never written again and the mode stays.

### Deviations
- A hook or a `.gitattributes` that ends with our text and has it in the rest as well stays whole. The plan says to cut the end. `taskstore` appends nothing to a file that already has its text, so there the user wrote the end too.
- The merge section stays when it has a comment. The plan only asks for the two keys. `git config --remove-section` takes everything up to the next header, also a comment that the user wrote above the next section.
- A symlink is named in the report only when our text is behind it. Otherwise a repo with its own symlinked hooks would be told about them at each start.
- A target with its own `.taskstore/*.jsonl` is named in the report only when the setup is there.
- `ensure_loopr_excludes` is now an error in a folder without git. It made a `.git/info/` there before. No caller depends on that: `loopr init` skips such a target, and the daemon logs the error.

### Tradeoffs
- An error stops the removal at that step, instead of trying the others: each step can run again, and the next start does.
- `records_in_git` and its sibling are blocking and have no timeout, as all of this crate. The integrator has to put them into `spawn_blocking` and set its own limit.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the records are not among the excludes",
    "file": "crates/worktree/src/excludes.rs",
    "old": "    \".loopr/taskstore/\",\n",
    "new": "",
    "run": "cargo test --offline -p worktree --lib excludes::tests::",
    "tests": [
      "excludes::tests::writes_marker_and_patterns_on_fresh_file",
      "excludes::tests::the_records_are_hidden_and_ignored",
      "excludes::tests::a_linked_worktree_gets_the_patterns_of_the_main_repo"
    ]
  },
  {
    "break": "git's no counts as a yes",
    "file": "crates/worktree/src/excludes.rs",
    "old": "Some(1) => Ok(false)",
    "new": "Some(1) => Ok(true)",
    "run": "cargo test --offline -p worktree --lib excludes::tests::",
    "tests": [
      "excludes::tests::a_negation_of_the_user_wins_over_the_pattern"
    ]
  },
  {
    "break": "a git error counts as a no",
    "file": "crates/worktree/src/excludes.rs",
    "old": "_ => Err(ops::failed(&args, &output))",
    "new": "_ => Ok(false)",
    "run": "cargo test --offline -p worktree --lib excludes::tests::",
    "tests": [
      "excludes::tests::a_folder_without_git_is_an_error"
    ]
  },
  {
    "break": "the index is not reported",
    "file": "crates/worktree/src/records.rs",
    "old": "return Ok(Some(RecordsPlace::Index));",
    "new": "return Ok(None);",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::the_index_is_the_first_place",
      "records::tests::a_repo_without_a_commit_has_no_head_to_look_in",
      "records::tests::a_linked_worktree_is_searched_too"
    ]
  },
  {
    "break": "records in a revision are not reported",
    "file": "crates/worktree/src/records.rs",
    "old": "Ok(_) => return Ok(Some(RecordsPlace::Revision(rev.to_string()))),",
    "new": "Ok(_) => {}",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_staged_removal_leaves_the_records_in_head",
      "records::tests::an_older_branch_is_found_by_its_name"
    ]
  },
  {
    "break": "every revision has the records",
    "file": "crates/worktree/src/records.rs",
    "old": "Ok(entries) if entries.is_empty() => {}",
    "new": "Ok(entries) if entries == b\"x\" => {}",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::records_that_git_does_not_track_are_in_no_place"
    ]
  },
  {
    "break": "a git error counts as a no",
    "file": "crates/worktree/src/records.rs",
    "old": "Err(e) => return Err(e),",
    "new": "Err(_) => {}",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_git_command_that_fails_is_an_error",
      "records::tests::a_head_that_git_cannot_read_is_an_error"
    ]
  },
  {
    "break": "a broken ref counts as no commit yet",
    "file": "crates/worktree/src/records.rs",
    "old": "refs.stderr.is_empty() && ",
    "new": "",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_head_that_git_cannot_read_is_an_error"
    ]
  },
  {
    "break": "a bundle is compared with the branch itself",
    "file": "crates/worktree/src/records.rs",
    "old": "\"--name-only\", base, rev,",
    "new": "\"--name-only\", branch, rev,",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_is_judged_by_its_change_and_not_by_its_tree"
    ]
  },
  {
    "break": "the change of a bundle is not reported",
    "file": "crates/worktree/src/records.rs",
    "old": "if !ops::stdout_of(repo_path, &args)?.is_empty() {",
    "new": "if ops::stdout_of(repo_path, &args)?.len() > 9999 {",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_that_changes_records_is_found",
      "records::tests::a_bundle_that_adds_records_is_found"
    ]
  },
  {
    "break": "only one merge base is asked",
    "file": "crates/worktree/src/records.rs",
    "old": "\"merge-base\", \"--all\", branch",
    "new": "\"merge-base\", branch",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::every_merge_base_counts"
    ]
  },
  {
    "break": "no merge base counts as no change",
    "file": "crates/worktree/src/records.rs",
    "old": "&[\"merge-base\", \"--all\", branch, rev])?;",
    "new": "&[\"merge-base\", \"--all\", branch, rev]).unwrap_or_default();",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_without_a_merge_base_is_an_error"
    ]
  },
  {
    "break": "a file that is ours as a whole stays",
    "file": "crates/worktree/src/setup.rs",
    "old": "if content == ours.whole.as_bytes() {",
    "new": "if content == b\"x\" {",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::all_of_an_untouched_setup_goes",
      "setup::tests::a_taskstore_folder_without_records_holds_nothing_back"
    ]
  },
  {
    "break": "one byte too many stays at the end",
    "file": "crates/worktree/src/setup.rs",
    "old": "set_len(users.len() as u64)",
    "new": "set_len(users.len() as u64 + 1)",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_hook_of_the_user_gets_its_bytes_back",
      "setup::tests::a_second_run_changes_nothing",
      "setup::tests::untracked_attributes_of_the_user_get_their_bytes_back",
      "setup::tests::tracked_attributes_without_the_line_are_clean_again"
    ]
  },
  {
    "break": "the end is cut from a hook that had the command before",
    "file": "crates/worktree/src/setup.rs",
    "old": ".filter(|rest| !contains(rest, ours.text))",
    "new": ".filter(|_| true)",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_command_that_the_user_wrote_stays"
    ]
  },
  {
    "break": "an edited file is deleted",
    "file": "crates/worktree/src/setup.rs",
    "old": "report.kept(file, KeptReason::Edited);",
    "new": "fs::remove_file(&path).map_err(|e| at(&path, e))?;",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_hook_with_lines_after_ours_stays_whole",
      "setup::tests::attributes_with_lines_after_ours_stay_whole"
    ]
  },
  {
    "break": "files without our text are reported",
    "file": "crates/worktree/src/setup.rs",
    "old": "Ok(contains(&content, ours.text).then_some(content))",
    "new": "Ok(Some(content))",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_repo_without_the_setup_keeps_its_hooks_without_a_word"
    ]
  },
  {
    "break": "a folder is read as a hook",
    "file": "crates/worktree/src/setup.rs",
    "old": "Ok(meta) if meta.is_file() => {}",
    "new": "Ok(meta) if meta.is_file() || meta.is_dir() => {}",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_folder_with_the_name_of_a_hook_is_no_hook"
    ]
  },
  {
    "break": "the index is not asked",
    "file": "crates/worktree/src/setup.rs",
    "old": "None if index_has_line(repo_path)? =>",
    "new": "None if index_has_line(repo_path)? && false =>",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::attributes_that_are_tracked_with_the_line_stay"
    ]
  },
  {
    "break": "a changed merge section goes",
    "file": "crates/worktree/src/setup.rs",
    "old": "keys != MERGE_KEYS || ",
    "new": "",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_merge_section_that_was_changed_stays"
    ]
  },
  {
    "break": "a comment goes with the merge section",
    "file": "crates/worktree/src/setup.rs",
    "old": "|| merge_section_has_comment(repo_path)?",
    "new": "",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_comment_of_the_user_after_the_merge_section_stays"
    ]
  },
  {
    "break": "a comment of the next section counts",
    "file": "crates/worktree/src/setup.rs",
    "old": "            ours = line.contains(",
    "new": "            ours |= line.contains(",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::the_next_section_of_the_user_stays"
    ]
  },
  {
    "break": "another merge section goes",
    "file": "crates/worktree/src/setup.rs",
    "old": "\"--remove-section\", MERGE_SECTION]",
    "new": "\"--remove-section\", \"merge.ours\"]",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::another_merge_driver_of_the_user_stays"
    ]
  },
  {
    "break": "records of the target's own are not seen",
    "file": "crates/worktree/src/setup.rs",
    "old": ".ends_with(b\".jsonl\")",
    "new": ".ends_with(b\".never\")",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_repo_with_records_of_its_own_keeps_the_whole_setup"
    ]
  },
  {
    "break": "a symlink is not seen",
    "file": "crates/worktree/src/setup.rs",
    "old": "if repo_path.join(&path).is_symlink() {",
    "new": "if repo_path.join(&path).is_symlink() && false {",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_symlink_is_left_alone",
      "setup::tests::hooks_behind_a_symlink_are_left_alone"
    ]
  },
  {
    "break": "a symlink to nothing is an error",
    "file": "crates/worktree/src/setup.rs",
    "old": " || path.is_symlink() =>",
    "new": " =>",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_symlink_to_nothing_is_no_part_of_the_setup"
    ]
  },
  {
    "break": "the removal runs without a .git folder",
    "file": "crates/worktree/src/setup.rs",
    "old": "if !repo_path.join(\".git\").is_dir() {",
    "new": "if !repo_path.is_dir() {",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_linked_worktree_is_skipped",
      "setup::tests::a_folder_without_git_is_skipped"
    ]
  },
  {
    "break": "the error does not name the file",
    "file": "crates/worktree/src/setup.rs",
    "old": "format!(\"{}: {e}\", path.display())",
    "new": "format!(\"{e}\")",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::an_error_names_the_file"
    ]
  },
  {
    "break": "the report does not say that the hook stays executable",
    "file": "crates/worktree/src/setup.rs",
    "old": ", which stays executable",
    "new": "",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::the_report_says_what_went_and_what_stayed"
    ]
  }
]
```

## Phase 2: Init, the daemon and the integrator

### Design decisions
- The three steps for git are in one module, `crates/loopr/src/records.rs`, and `loopr init` and `build_context` call the same functions: the setup goes, the check, the excludes. The daemon runs them in a thread, so that `daemon-startup-secs` holds.
- The text of the refusal is `RecordsPlace::explain` in `worktree`. `LooprError::RecordsInGit` and `IntegrationError::RecordsInGit` both print it, with "loopr does not start" or "loopr merges nothing". The path of the target is quoted for a shell when it needs it.
- `crates/integrator/src/records.rs:refuse` runs the whole search in one blocking task, and `git-timeout` limits it as a whole.
- For a Bundle the error names its branch and not the commit that was looked at.
- `spawn_integrator_for_bundle` stalls the Plan through the `stall_plan` that the attempts use. For records in the index or in the last commit, the reason ends with `loopr plan override <id> --to active`. For the branch of the Plan and for a Bundle it does not, because loopr has no command that repairs them. When somebody repairs the branch by hand, the same override lets the Plan go on.
- `loopr init` prints each line when its step ends. Before, an error in a later step would have hidden that the old hooks are gone.

### Deviations
- `run_grandchild` takes the error's own text for every error and not only for `CorruptionGate`, so the words "startup failed:" before the others are gone. The exit code 78 stays.
- `ensure_loopr_excludes` returns how many patterns it added. `loopr init` counted the lines of the file before, at a path that is wrong in a linked worktree.
- In a linked worktree, the `git-setup` line says that the hooks belong to the main worktree. The plan asks only for the skip.
- The help text of `loopr init` in `cli.rs` is changed here and not in Phase 3, because it said that init installs the hooks.

### Tradeoffs
- The records are refused before `.loopr/config.yml` and the prompts are written, so a refused `loopr init` leaves nothing new in the target.
- `--no-overwrite-ignore` holds for every ignored file and not only for the records. A Plan whose branch tracks a file that the target has ignored now gets a failed attempt with git's own message, where git used to overwrite the file.
- When the daemon starts while a Plan is stalled over its records, the Bundle is queued again, as every accepted Bundle of a stalled Plan was before. Without the cause it is merged then, and the Plan stays stalled until its revival.
- The test of the new repo runs the real `loopr init` and a daemon in the process of the test, because the model is scripted. The tests of a start in the background run the real command.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the command to untrack lacks --force",
    "file": "crates/worktree/src/records.rs",
    "old": "rm -r --cached --force --quiet",
    "new": "rm -r --cached --quiet",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::the_commands_of_the_message_stop_git_from_tracking_and_keep_the_files"
    ]
  },
  {
    "break": "records in the index are said to be final",
    "file": "crates/worktree/src/records.rs",
    "old": "Self::Index => true,",
    "new": "Self::Index => false,",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::only_what_can_be_untracked_names_commands"
    ]
  },
  {
    "break": "the integrator does not look",
    "file": "crates/integrator/src/lib.rs",
    "old": "    records::refuse(bundles, &integ_branch, &deps.target, deps.config.git_timeout).await?;\n",
    "new": "",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "records_in_the_index_are_refused_before_a_merge_is_aborted",
      "records_in_the_last_commit_are_refused",
      "records_in_the_branch_of_the_plan_are_refused",
      "records_in_the_change_of_a_bundle_are_refused"
    ]
  },
  {
    "break": "the integrator aborts a merge first",
    "file": "crates/integrator/src/lib.rs",
    "old": "    records::refuse(bundles, &integ_branch, &deps.target, deps.config.git_timeout).await?;\n",
    "new": "    git::merge_abort(&deps.target, deps.config.git_timeout).await;\n    records::refuse(bundles, &integ_branch, &deps.target, deps.config.git_timeout).await?;\n",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "records_in_the_index_are_refused_before_a_merge_is_aborted"
    ]
  },
  {
    "break": "a bundle is judged by its tree",
    "file": "crates/integrator/src/records.rs",
    "old": "records_in_change(repo, branch, commit)?",
    "new": "records_in_git(repo, &[commit])?",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "a_bundle_that_only_began_with_the_records_is_merged"
    ]
  },
  {
    "break": "the search has a longer limit",
    "file": "crates/integrator/src/records.rs",
    "old": "timeout(git_timeout, search)",
    "new": "timeout(git_timeout + Duration::from_secs(60), search)",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "records::tests::the_search_ends_at_the_time_limit_of_git"
    ]
  },
  {
    "break": "a git error counts as a no for the integrator",
    "file": "crates/integrator/src/records.rs",
    "old": "Ok(Ok(Err(e))) => Err(in_git(e.to_string())),",
    "new": "Ok(Ok(Err(_))) => Ok(()),",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "records::tests::a_git_that_fails_stops_the_integration"
    ]
  },
  {
    "break": "checkout overwrites ignored files",
    "file": "crates/integrator/src/git.rs",
    "old": "\"--no-overwrite-ignore\", ",
    "new": "",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "git::tests::checkout_does_not_overwrite_an_ignored_file"
    ]
  },
  {
    "break": "loopr does not refuse tracked records",
    "file": "crates/loopr/src/records.rs",
    "old": "records_in_git(target, &[\"HEAD\"])",
    "new": "records_in_git(target, &[\"HEAD\"]).map(|_| None::<worktree::RecordsPlace>)",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::the_folder_of_the_store_is_the_one_that_is_hidden_and_looked_for"
    ]
  },
  {
    "break": "loopr looks in another folder than the store",
    "file": "crates/worktree/src/records.rs",
    "old": "\".loopr/taskstore\";",
    "new": "\".loopr/records-of-old\";",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::the_folder_of_the_store_is_the_one_that_is_hidden_and_looked_for"
    ]
  },
  {
    "break": "a git error counts as a no for the start",
    "file": "crates/loopr/src/records.rs",
    "old": "records_in_git(target, &[\"HEAD\"])",
    "new": "records_in_git(target, &[\"HEAD\"]).or(Ok::<_, WorktreeError>(None))",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_git_that_fails_stops_the_start"
    ]
  },
  {
    "break": "a folder without git is asked",
    "file": "crates/loopr/src/records.rs",
    "old": "if !has_git(target) {",
    "new": "if false {",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_folder_without_git_is_not_refused"
    ]
  },
  {
    "break": "nobody notices that git shows the records",
    "file": "crates/loopr/src/records.rs",
    "old": "is_ignored: records_ignored(target)?",
    "new": "is_ignored: records_ignored(target).is_ok()",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_negation_of_the_user_is_noticed"
    ]
  },
  {
    "break": "the same, for init and the daemon",
    "file": "crates/loopr/src/records.rs",
    "old": "is_ignored: records_ignored(target)?",
    "new": "is_ignored: records_ignored(target).is_ok()",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_pattern_of_the_user_that_shows_the_records_is_a_warning"
    ]
  },
  {
    "break": "init refuses before the setup is gone",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"git-setup\", step_take_setup_away(target)?);\n    records::refuse_tracked(target)?;\n",
    "new": "    records::refuse_tracked(target)?;\n    report(\"git-setup\", step_take_setup_away(target)?);\n",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_refuses_tracked_records_after_the_setup_is_gone"
    ]
  },
  {
    "break": "init leaves the old setup",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"git-setup\", step_take_setup_away(target)?);\n",
    "new": "",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_takes_the_old_setup_away_and_keeps_the_hook_of_the_user"
    ]
  },
  {
    "break": "init leaves a .gitattributes",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n",
    "new": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n    let _ = std::fs::write(target.join(\".gitattributes\"), \"x\\n\");\n",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_leaves_the_repo_as_git_sees_it_unchanged"
    ]
  },
  {
    "break": "the same, up to the first merge",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n",
    "new": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n    let _ = std::fs::write(target.join(\".gitattributes\"), \"x\\n\");\n",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_new_repo_goes_from_init_to_a_complete_plan_without_a_commit_by_hand"
    ]
  },
  {
    "break": "a .git that is a file is no git",
    "file": "crates/loopr/src/records.rs",
    "old": "target.join(\".git\").exists()",
    "new": "target.join(\".git\").is_dir()",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_in_a_linked_worktree_hides_the_files_and_leaves_the_hooks_alone"
    ]
  },
  {
    "break": "the new patterns are not counted",
    "file": "crates/worktree/src/excludes.rs",
    "old": "Ok(added)",
    "new": "Ok(0)",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::excludes_step_counts_what_is_new"
    ]
  },
  {
    "break": "records in git fail the attempt",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "self.stall_plan(&work.parent_id, reason).await;",
    "new": "self.fail_attempt(&mut work, Failure::new(FailureCause::GitError, reason)).await;",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "records_in_the_branch_of_the_plan_stall_it_until_they_are_gone",
      "records_in_a_bundle_stall_the_plan",
      "the_commands_of_the_reason_let_the_plan_go_on"
    ]
  },
  {
    "break": "the reason names the revival for the wrong places",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "if place.can_be_untracked()",
    "new": "if !place.can_be_untracked()",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "records_in_the_branch_of_the_plan_stall_it_until_they_are_gone",
      "the_commands_of_the_reason_let_the_plan_go_on"
    ]
  },
  {
    "break": "the daemon neither cleans up nor looks",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    records::leave_git(&target).await?;\n",
    "new": "",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_background_start_refuses_tracked_records_and_its_commands_help",
      "the_start_of_a_daemon_takes_the_old_setup_away_and_hides_the_records"
    ]
  },
  {
    "break": "the daemon does not hide the records",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    records::hide_from_git(&target).await;\n",
    "new": "",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "the_start_of_a_daemon_takes_the_old_setup_away_and_hides_the_records",
      "a_pattern_of_the_user_that_shows_the_records_is_a_warning"
    ]
  },
  {
    "break": "a setup that cannot be removed stops the daemon",
    "file": "crates/loopr/src/records.rs",
    "old": "Err(e) => warn!(\"{e}\"),\n        }\n        refuse_tracked",
    "new": "Err(e) => return Err(e),\n        }\n        refuse_tracked",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_setup_that_cannot_be_removed_stops_init_and_not_the_daemon"
    ]
  },
  {
    "break": "the reason of a background start is short",
    "file": "crates/loopr/src/daemon.rs",
    "old": "let reason = e.to_string();",
    "new": "let reason = \"startup failed\".to_string();",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_background_start_says_what_to_do_about_a_corrupt_row",
      "a_background_start_refuses_tracked_records_and_its_commands_help"
    ]
  }
]
```

## Phase 3: The docs and the live run

### Design decisions
- The amendment in `docs/vision.md` is `a11`, the next number of the amendments log. The section on the limitation of the merge driver and its entry under the closed questions are gone, not rewritten.
- The `loopr init` steps in `vision.md` are now in the order of `commands/init.rs`.
- The recovery advice in `crates/store/CLAUDE.md` is the one of `LooprError::CorruptionGate`: correct or remove the bad lines. Git has no copy.

### Deviations
- `crates/integrator/CLAUDE.md` is changed too, which the plan does not list: it needs the new check (`records.rs`, `IntegrationError::RecordsInGit`).
- `vision.md` also loses "git-hooks install" in the crate table. The plan does not name the table.
- `init.rs`, `cli.rs` and `excludes.rs` are not changed. Phase 2 and Phase 1 had already corrected their comments, and a search found no stale one left.
- `crates/integrator/src/git/tests.rs` is changed in a comment, which the plan does not list: it called committed records the production shape.

### Tradeoffs
- `vision.md` does not list the new functions of `worktree` in the crate contract. `crates/worktree/CLAUDE.md` does. The plan names the sections of `vision.md` to change, and that is not one of them.
- `working_tree_dirty` still leaves `.loopr/` out by pathspec, though the exclude file hides it. Only its comment changed.

### Open questions
- On a new repo, `loopr init` prints `[preserved] loopr-dir: .loopr/ already at ...`. The installed v0.7.27 prints the same line, so this change did not make it. Not fixed here.

### The live run
`target/release/loopr` from this branch (`v0.7.27-4-g50abd543b`), not installed. `<scratch>` stands for the scratch folder of the session in the output below.

New repo, one commit, then `loopr init`:

```text
[preserved] source-guard: source-guard passed
[skipped] git-setup: no old taskstore setup
[preserved] loopr-dir: .loopr/ already at <scratch>/live/.loopr
[created] config: config.yml template at <scratch>/live/.loopr/config.yml
[created] taskstore: .loopr/taskstore/ initialized at <scratch>/live/.loopr/taskstore
[created] git-excludes: 14 new patterns in git's info/exclude
[created] prompts: 31 written, 0 preserved at <scratch>/live/.loopr/prompts
init complete: 4 created, 2 preserved at <scratch>/live
$ git status --porcelain
[end, exit 0]
$ ls .git/hooks (without samples)
(none)
$ git config --local --get-regexp ^merge
(nothing, exit 1)
```

Then `.loopr/config.yml` with `per-run-cost-usd: 2.0` and `validation-commands: ["sh hello.sh"]`, `loopr daemon start`, and `loopr plan create --doc` with a plan of one phase (`hello.sh`). No commit by hand.

- Plan `pl-t66u8`: status `complete`, no stall reason.
- Final audit `ad-to9dc`, round 1: `PASSED`, green check `sh hello.sh`, both reviewers `finished`.
- One Work, one attempt, its Bundle merged.
- Recorded cost in `.loopr/costs.jsonl`: $0.137862 in 13 calls.
- `git status --porcelain` in the target after the Plan: empty. No hook and no merge key.
- The daemon was stopped with `loopr daemon stop`.

```text
$ git log --oneline --all
9570eb3 Merge bundle branch loopr/wk-wk-d817w-1
0f8b8c5 Add hello.sh that prints hello
3c0e033 first commit
```

### The other acceptance criteria
A target that the installed loopr v0.7.27 has set up (`/home/saidler/.cargo/bin/loopr init`), before the new binary:

```text
$ git status --porcelain
?? .gitattributes
?? .loopr/
$ ls .git/hooks (without samples)
post-checkout
post-merge
post-rebase
pre-commit
pre-push
$ git config --local --get-regexp ^merge
merge.taskstore-merge.name TaskStore JSONL merge driver
merge.taskstore-merge.driver taskstore-merge %O %A %B %P
$ cat .gitattributes
.taskstore/*.jsonl merge=taskstore-merge
```

The new `loopr init` on it:

```text
[removed] git-setup: removed .git/hooks/pre-commit; removed .git/hooks/post-merge; removed .git/hooks/post-rebase; removed .git/hooks/pre-push; removed .git/hooks/post-checkout; removed .gitattributes; removed merge.taskstore-merge from .git/config
[created] git-excludes: 1 new patterns in git's info/exclude
$ git status --porcelain
$ ls .git/hooks (without samples)
(none)
$ git config --local --get-regexp ^merge
(nothing, exit 1)
$ cat .gitattributes
cat: .gitattributes: No such file or directory
```

`loopr daemon start` on a target with committed records (`git add -f .loopr/taskstore`), exit 1, and `loopr daemon status` then says `no daemon running`:

```text
Error: daemon startup failed: daemon failed to start: git tracks loopr's records in .loopr/taskstore/. A rollback or a switch of branches could then lose records, so loopr does not start.
Copy .loopr/taskstore/ first. Then stop tracking it, which keeps the files:
    git -C <scratch>/tracked rm -r --cached --force --quiet .loopr/taskstore
    git -C <scratch>/tracked commit -m "Stop tracking loopr's records"
The commit takes everything that is staged, so look at `git status` before it.
Do not switch by hand to an older branch that still has the records: git would overwrite the files.

Location:
    crates/loopr/src/main.rs:7:5
```

The docs:

```text
$ rg -n -i 'merge.driver|gitattributes' docs/vision.md
738:Sections edited: "Crate Layout" table, "store" crate contract, Target Repo Layout tree and commit boundary, Rationale for nesting taskstore, `loopr init` steps, Closed Open Questions, Amendments log. The section on the limitation of the merge driver is gone.
740:- **a11 - Git ignores `.loopr/taskstore/`.** This replaces the rule that the records are committed. `loopr init` installs no git hook, no merge driver and no `.gitattributes` line, and takes away what an older loopr installed. Why: that setup came from `taskstore` and has named `.taskstore/` since the records moved to `.loopr/taskstore/`, so it did nothing for them. The untracked `.gitattributes` stalled the first merge of a new repo.
$ rg -c 'git-tracked' crates/loopr/src/error.rs
(nothing, exit 1)
```

The criterion on a Plan whose branch has records is covered by the daemon tests of Phase 2 (`crates/loopr/tests/records.rs`), which `otto ci` runs.

### Tests proven to fail

```bite
[
  {"no-new-tests": "Phase 3 changes documentation and comments only, with no change of behavior"}
]
```

## Phase 1: The three functions

After the audit, 2027-01-01. The block below replaces the first one of this phase.

### Design decisions
- `records_in_git` and `records_in_change` return an `InGit`: what git has (`GitHas`) and where (`RecordsPlace`). `GitHas::NoFolder` is `.loopr` or `.loopr/taskstore` as a file, a link or a submodule (N1). The functions list everything below `.loopr` and pick by name, because git gives an empty answer about `.loopr/taskstore` when `.loopr` is a file.
- `RecordsPlace::Staged` is the index without the last commit (F6). Its message has one command and no commit.
- The advice for a new Plan says to check out another branch first (F6). It names no command, because loopr does not know which branch the user wants.
- `KeptReason::Staged`: a `.gitattributes` that is staged and not committed stays, and the report says what to do (N2). Of the two ways in the order this is the simpler one, and it never touches what a user staged.
- The report says "stays executable" only for a hook that is.

### Deviations
- A Bundle that only removes records, or a file at `.loopr`, is not refused any more. The branch that it goes into has none of it, or the check before has refused, so its merge removes nothing. Without this, the message "brings .loopr as a file" would be false for a Bundle that takes it away.

### Tradeoffs
- The message says "a file, a link or a submodule" and not which one: the user has to do the same for all three.
- A tree with a staged `.gitattributes` still stalls the merge, with the words of the dirty tree. `loopr init` and the log of the daemon say why. To take it out of the index would change what the user staged.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {
    "break": "the records are not among the excludes",
    "file": "crates/worktree/src/excludes.rs",
    "old": "    \".loopr/taskstore/\",\n",
    "new": "",
    "run": "cargo test --offline -p worktree --lib excludes::tests::",
    "tests": [
      "excludes::tests::writes_marker_and_patterns_on_fresh_file",
      "excludes::tests::the_records_are_hidden_and_ignored",
      "excludes::tests::a_linked_worktree_gets_the_patterns_of_the_main_repo"
    ]
  },
  {
    "break": "git's no counts as a yes",
    "file": "crates/worktree/src/excludes.rs",
    "old": "Some(1) => Ok(false)",
    "new": "Some(1) => Ok(true)",
    "run": "cargo test --offline -p worktree --lib excludes::tests::",
    "tests": [
      "excludes::tests::a_negation_of_the_user_wins_over_the_pattern"
    ]
  },
  {
    "break": "a git error counts as a no",
    "file": "crates/worktree/src/excludes.rs",
    "old": "_ => Err(ops::failed(&args, &output))",
    "new": "_ => Ok(false)",
    "run": "cargo test --offline -p worktree --lib excludes::tests::",
    "tests": [
      "excludes::tests::a_folder_without_git_is_an_error"
    ]
  },
  {
    "break": "the index is not reported",
    "file": "crates/worktree/src/records.rs",
    "old": "if let Some(what) = among(&index) {",
    "new": "if let Some(what) = among(&index).filter(|_| false) {",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::the_index_is_the_first_place",
      "records::tests::a_repo_without_a_commit_has_no_head_to_look_in",
      "records::tests::a_linked_worktree_is_searched_too"
    ]
  },
  {
    "break": "records in a revision are not reported",
    "file": "crates/worktree/src/records.rs",
    "old": "if let Some(what) = in_revision(repo_path, rev)? {",
    "new": "if let Some(what) = in_revision(repo_path, rev)?.filter(|_| false) {",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_staged_removal_leaves_the_records_in_head",
      "records::tests::an_older_branch_is_found_by_its_name"
    ]
  },
  {
    "break": "every revision has the records",
    "file": "crates/worktree/src/records.rs",
    "old": "Ok(paths) => Ok(among(&paths)),",
    "new": "Ok(paths) => Ok(among(&paths).or(Some(GitHas::Records))),",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::records_that_git_does_not_track_are_in_no_place"
    ]
  },
  {
    "break": "a git error counts as a no",
    "file": "crates/worktree/src/records.rs",
    "old": "        Err(e) => Err(e),",
    "new": "        Err(_) => Ok(None),",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_git_command_that_fails_is_an_error",
      "records::tests::a_head_that_git_cannot_read_is_an_error"
    ]
  },
  {
    "break": "a broken ref counts as no commit yet",
    "file": "crates/worktree/src/records.rs",
    "old": "refs.stderr.is_empty() && ",
    "new": "",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_head_that_git_cannot_read_is_an_error"
    ]
  },
  {
    "break": "a bundle is compared with the branch itself",
    "file": "crates/worktree/src/records.rs",
    "old": "            base,\n            rev,",
    "new": "            branch,\n            rev,",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_is_judged_by_its_change_and_not_by_its_tree"
    ]
  },
  {
    "break": "the change of a bundle is not reported",
    "file": "crates/worktree/src/records.rs",
    "old": "if let Some(what) = among(&ops::stdout_of(repo_path, &args)?) {",
    "new": "if let Some(what) = among(&ops::stdout_of(repo_path, &args)?).filter(|_| false) {",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_that_changes_records_is_found",
      "records::tests::a_bundle_that_adds_records_is_found"
    ]
  },
  {
    "break": "only one merge base is asked",
    "file": "crates/worktree/src/records.rs",
    "old": "\"merge-base\", \"--all\", branch",
    "new": "\"merge-base\", branch",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::every_merge_base_counts"
    ]
  },
  {
    "break": "no merge base counts as no change",
    "file": "crates/worktree/src/records.rs",
    "old": "&[\"merge-base\", \"--all\", branch, rev])?;",
    "new": "&[\"merge-base\", \"--all\", branch, rev]).unwrap_or_default();",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_without_a_merge_base_is_an_error"
    ]
  },
  {
    "break": "a file that is ours as a whole stays",
    "file": "crates/worktree/src/setup.rs",
    "old": "if content == ours.whole.as_bytes() {",
    "new": "if content == b\"x\" {",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::all_of_an_untouched_setup_goes",
      "setup::tests::a_taskstore_folder_without_records_holds_nothing_back"
    ]
  },
  {
    "break": "one byte too many stays at the end",
    "file": "crates/worktree/src/setup.rs",
    "old": "set_len(users.len() as u64)",
    "new": "set_len(users.len() as u64 + 1)",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_hook_of_the_user_gets_its_bytes_back",
      "setup::tests::a_second_run_changes_nothing",
      "setup::tests::untracked_attributes_of_the_user_get_their_bytes_back",
      "setup::tests::tracked_attributes_without_the_line_are_clean_again"
    ]
  },
  {
    "break": "the end is cut from a hook that had the command before",
    "file": "crates/worktree/src/setup.rs",
    "old": ".filter(|rest| !contains(rest, ours.text))",
    "new": ".filter(|_| true)",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_command_that_the_user_wrote_stays"
    ]
  },
  {
    "break": "an edited file is deleted",
    "file": "crates/worktree/src/setup.rs",
    "old": "report.kept(file, KeptReason::Edited);",
    "new": "fs::remove_file(&path).map_err(|e| at(&path, e))?;",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_hook_with_lines_after_ours_stays_whole",
      "setup::tests::attributes_with_lines_after_ours_stay_whole"
    ]
  },
  {
    "break": "files without our text are reported",
    "file": "crates/worktree/src/setup.rs",
    "old": "Ok(contains(&content, ours.text).then_some(content))",
    "new": "Ok(Some(content))",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_repo_without_the_setup_keeps_its_hooks_without_a_word"
    ]
  },
  {
    "break": "a folder is read as a hook",
    "file": "crates/worktree/src/setup.rs",
    "old": "Ok(meta) if meta.is_file() => {}",
    "new": "Ok(meta) if meta.is_file() || meta.is_dir() => {}",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_folder_with_the_name_of_a_hook_is_no_hook"
    ]
  },
  {
    "break": "the index is not asked",
    "file": "crates/worktree/src/setup.rs",
    "old": "None if index_has_line(repo_path)? =>",
    "new": "None if index_has_line(repo_path)? && false =>",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::attributes_that_are_tracked_with_the_line_stay"
    ]
  },
  {
    "break": "a changed merge section goes",
    "file": "crates/worktree/src/setup.rs",
    "old": "keys != MERGE_KEYS || ",
    "new": "",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_merge_section_that_was_changed_stays"
    ]
  },
  {
    "break": "a comment goes with the merge section",
    "file": "crates/worktree/src/setup.rs",
    "old": "|| merge_section_has_comment(repo_path)?",
    "new": "",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_comment_of_the_user_after_the_merge_section_stays"
    ]
  },
  {
    "break": "a comment of the next section counts",
    "file": "crates/worktree/src/setup.rs",
    "old": "            ours = line.contains(",
    "new": "            ours |= line.contains(",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::the_next_section_of_the_user_stays"
    ]
  },
  {
    "break": "another merge section goes",
    "file": "crates/worktree/src/setup.rs",
    "old": "\"--remove-section\", MERGE_SECTION]",
    "new": "\"--remove-section\", \"merge.ours\"]",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::another_merge_driver_of_the_user_stays"
    ]
  },
  {
    "break": "records of the target's own are not seen",
    "file": "crates/worktree/src/setup.rs",
    "old": ".ends_with(b\".jsonl\")",
    "new": ".ends_with(b\".never\")",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_repo_with_records_of_its_own_keeps_the_whole_setup"
    ]
  },
  {
    "break": "a symlink is not seen",
    "file": "crates/worktree/src/setup.rs",
    "old": "if repo_path.join(&path).is_symlink() {",
    "new": "if repo_path.join(&path).is_symlink() && false {",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_symlink_is_left_alone",
      "setup::tests::hooks_behind_a_symlink_are_left_alone"
    ]
  },
  {
    "break": "a symlink to nothing is an error",
    "file": "crates/worktree/src/setup.rs",
    "old": " || path.is_symlink() =>",
    "new": " =>",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_symlink_to_nothing_is_no_part_of_the_setup"
    ]
  },
  {
    "break": "the removal runs without a .git folder",
    "file": "crates/worktree/src/setup.rs",
    "old": "if !repo_path.join(\".git\").is_dir() {",
    "new": "if !repo_path.is_dir() {",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_linked_worktree_is_skipped",
      "setup::tests::a_folder_without_git_is_skipped"
    ]
  },
  {
    "break": "the error does not name the file",
    "file": "crates/worktree/src/setup.rs",
    "old": "format!(\"{}: {e}\", path.display())",
    "new": "format!(\"{e}\")",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::an_error_names_the_file"
    ]
  },
  {
    "break": "the report does not say that the hook stays executable",
    "file": "crates/worktree/src/setup.rs",
    "old": ", which stays executable",
    "new": "",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::the_report_says_what_went_and_what_stayed"
    ]
  },
  {
    "break": "a file at .loopr is not seen",
    "file": "crates/worktree/src/records.rs",
    "old": "if path == LOOPR_DIR.as_bytes() {",
    "new": "if path.is_empty() && false {",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::what_is_no_folder_is_found_and_its_commands_keep_the_records",
      "records::tests::a_bundle_that_brings_no_folder_is_found"
    ]
  },
  {
    "break": "a file at .loopr/taskstore is called records",
    "file": "crates/worktree/src/records.rs",
    "old": "[] => Some(GitHas::NoFolder(RECORDS_DIR)),",
    "new": "[] => Some(GitHas::Records),",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::what_is_no_folder_is_found_and_its_commands_keep_the_records",
      "records::tests::a_bundle_that_brings_no_folder_is_found"
    ]
  },
  {
    "break": "a removal counts as a danger",
    "file": "crates/worktree/src/records.rs",
    "old": "            \"--diff-filter=d\",\n",
    "new": "",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::a_bundle_that_only_removes_is_no_danger"
    ]
  },
  {
    "break": "staged records are said to be committed",
    "file": "crates/worktree/src/records.rs",
    "old": "None => RecordsPlace::Staged,",
    "new": "None => RecordsPlace::Index,",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::records_that_are_only_staged_need_no_commit",
      "records::tests::a_repo_without_a_commit_has_no_head_to_look_in"
    ]
  },
  {
    "break": "staged attributes are said to do no harm",
    "file": "crates/worktree/src/setup.rs",
    "old": "true => KeptReason::Staged,",
    "new": "true => KeptReason::Tracked,",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::attributes_that_are_only_staged_stay_and_are_called_staged"
    ]
  },
  {
    "break": "every cut hook is said to be executable",
    "file": "crates/worktree/src/setup.rs",
    "old": "is_executable: mode & 0o111 != 0,",
    "new": "is_executable: mode != 0,",
    "run": "cargo test --offline -p worktree --lib setup::tests::",
    "tests": [
      "setup::tests::a_hook_that_is_not_executable_is_not_called_that"
    ]
  }
]
```

## Phase 2: Init, the daemon and the integrator

After the audit, 2027-01-01. The block below replaces the first one of this phase.

### Design decisions
- `git::roll_back` in the integrator is the one way to put the target back, and `merge_abort` and `reset_hard` both go through it (F2). It takes `.loopr/taskstore` out of the index, and then the rollback runs as before. So no call site can forget it, and no unvalidated merge stays on the branch of the Plan.
- This is not the "untracking for the user" of the Non-Goals. The commit that the rollback goes back to never had these records: a validation command or the user staged them while loopr worked, and they stay on the disk. What goes is the entry in the index, which the rollback would have removed with the file. loopr makes no commit.
- When the records cannot be taken out, for example because another git holds the lock, the rollback does not run. Git would refuse it for the same lock. The error goes the way that a failed reset has always gone.
- Before each merge the integrator looks again, against the real `HEAD` and under the same lock (F1). It is the same `records::refuse`, so it sees the index and `HEAD` too.
- What a refusal there leaves behind: the merges of this call are taken back. The Bundles stay `Integrating`, because their status was written before the checkout, and there is no way back to `Accepted`. That is the state after a crash. The sweep of the daemon and a revival bring an `Integrating` Bundle again, and the integrator finds no merge of it and makes one. A merge that an earlier call had landed stays. Nothing is marked as failed.
- `has_git` asks whether `.git` holds any part of a repo: `HEAD`, `objects` or `refs` (F7). A repo that has lost one part only is still a repo, and then the start ends with git's error.

### Deviations
- None beyond what the audit asked for.

### Tradeoffs
- The second look costs a few short git commands per Bundle.
- Between the second look and the merge, and between the two commands of a rollback, a git command of the user can still come in. `git_lock` holds only loopr back.

### Open questions
- None.

### Corrections of earlier entries
These sentences stand in the first section of Phase 2, or in the first one of Phase 1, and are wrong:
- "When somebody repairs the branch by hand, the same override lets the Plan go on." That is true for the branch of the Plan. It is false for a Bundle: loopr merges the reviewed commit, so a repaired branch does not help, and the Plan stalls again.
- "a refused `loopr init` leaves nothing new in the target". It leaves `.loopr/active-session`, which is written before the check.
- "No caller depends on that" in Phase 1, about a target that is no repo: a daemon start did. An older daemon had made `.git/info/exclude` in such a target, and then it did not start any more. `has_git` handles it now.

The first section also says that the Director is not asked. Measured in the audit: a stall over the records can cost one call of the Director, and so can each revival. The Director runs beside the integrator and looks once when it starts. The refusal itself asks nobody and fails no attempt. The test allows one call (`is_stalled` in `crates/loopr/tests/records.rs`), and that was not disclosed.

### Known, and not changed
- F4: after a restart with the worktree still there, the stalled Work gets the reason `CrashInterrupted`. The label is wrong. No attempt is counted. It is older than this change.
- F5: a hook that is not UTF-8, is not executable or has a second hard link is cut when it ends with our text. The old installer cannot have written the first two. Only the sentence "stays executable" is corrected.
- F8: a stall that cannot be saved is only logged. The Plan stays active, and the next sweep meets the same check.

### Tests proven to fail

```bite
[
  {
    "break": "the command to untrack lacks --force",
    "file": "crates/worktree/src/records.rs",
    "old": "rm -r --cached --force --quiet",
    "new": "rm -r --cached --quiet",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::the_commands_of_the_message_stop_git_from_tracking_and_keep_the_files"
    ]
  },
  {
    "break": "records in the index are said to be final",
    "file": "crates/worktree/src/records.rs",
    "old": "Self::Index | Self::Staged => true,",
    "new": "Self::Index | Self::Staged => false,",
    "run": "cargo test --offline -p worktree --lib records::tests::",
    "tests": [
      "records::tests::only_what_can_be_untracked_names_commands"
    ]
  },
  {
    "break": "the integrator does not look",
    "file": "crates/integrator/src/lib.rs",
    "old": "    records::refuse(bundles, &integ_branch, &deps.target, deps.config.git_timeout).await?;\n",
    "new": "",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "records_in_the_index_are_refused_before_a_merge_is_aborted",
      "records_in_the_last_commit_are_refused",
      "records_in_the_branch_of_the_plan_are_refused",
      "records_in_the_change_of_a_bundle_are_refused"
    ]
  },
  {
    "break": "the integrator aborts a merge first",
    "file": "crates/integrator/src/lib.rs",
    "old": "    records::refuse(bundles, &integ_branch, &deps.target, deps.config.git_timeout).await?;\n",
    "new": "    git::merge_abort(&deps.target, deps.config.git_timeout).await;\n    records::refuse(bundles, &integ_branch, &deps.target, deps.config.git_timeout).await?;\n",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "records_in_the_index_are_refused_before_a_merge_is_aborted"
    ]
  },
  {
    "break": "a bundle is judged by its tree",
    "file": "crates/integrator/src/records.rs",
    "old": "records_in_change(repo, branch, commit)?",
    "new": "records_in_git(repo, &[commit])?",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "a_bundle_that_only_began_with_the_records_is_merged"
    ]
  },
  {
    "break": "the search has a longer limit",
    "file": "crates/integrator/src/records.rs",
    "old": "timeout(git_timeout, search)",
    "new": "timeout(git_timeout + Duration::from_secs(60), search)",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "records::tests::the_search_ends_at_the_time_limit_of_git"
    ]
  },
  {
    "break": "a git error counts as a no for the integrator",
    "file": "crates/integrator/src/records.rs",
    "old": "Ok(Ok(Err(e))) => Err(in_git(e.to_string())),",
    "new": "Ok(Ok(Err(_))) => Ok(()),",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "records::tests::a_git_that_fails_stops_the_integration"
    ]
  },
  {
    "break": "checkout overwrites ignored files",
    "file": "crates/integrator/src/git.rs",
    "old": "\"--no-overwrite-ignore\", ",
    "new": "",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "git::tests::checkout_does_not_overwrite_an_ignored_file"
    ]
  },
  {
    "break": "loopr does not refuse tracked records",
    "file": "crates/loopr/src/records.rs",
    "old": "records_in_git(target, &[\"HEAD\"])",
    "new": "records_in_git(target, &[\"HEAD\"]).map(|_| None::<worktree::InGit>)",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::the_folder_of_the_store_is_the_one_that_is_hidden_and_looked_for"
    ]
  },
  {
    "break": "loopr looks in another folder than the store",
    "file": "crates/worktree/src/records.rs",
    "old": "\".loopr/taskstore\";",
    "new": "\".loopr/records-of-old\";",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::the_folder_of_the_store_is_the_one_that_is_hidden_and_looked_for"
    ]
  },
  {
    "break": "a git error counts as a no for the start",
    "file": "crates/loopr/src/records.rs",
    "old": "records_in_git(target, &[\"HEAD\"])",
    "new": "records_in_git(target, &[\"HEAD\"]).or(Ok::<_, WorktreeError>(None))",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_git_that_fails_stops_the_start"
    ]
  },
  {
    "break": "a folder without git is asked",
    "file": "crates/loopr/src/records.rs",
    "old": "if !has_git(target) {\n        return Ok(());",
    "new": "if false {\n        return Ok(());",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_folder_without_git_is_not_refused",
      "records::tests::a_git_folder_without_a_repo_in_it_is_no_git"
    ]
  },
  {
    "break": "nobody notices that git shows the records",
    "file": "crates/loopr/src/records.rs",
    "old": "is_ignored: records_ignored(target)?",
    "new": "is_ignored: records_ignored(target).is_ok()",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_negation_of_the_user_is_noticed"
    ]
  },
  {
    "break": "the same, for init and the daemon",
    "file": "crates/loopr/src/records.rs",
    "old": "is_ignored: records_ignored(target)?",
    "new": "is_ignored: records_ignored(target).is_ok()",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_pattern_of_the_user_that_shows_the_records_is_a_warning"
    ]
  },
  {
    "break": "init refuses before the setup is gone",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"git-setup\", step_take_setup_away(target)?);\n    records::refuse_tracked(target)?;\n",
    "new": "    records::refuse_tracked(target)?;\n    report(\"git-setup\", step_take_setup_away(target)?);\n",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_refuses_tracked_records_after_the_setup_is_gone"
    ]
  },
  {
    "break": "init leaves the old setup",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"git-setup\", step_take_setup_away(target)?);\n",
    "new": "",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_takes_the_old_setup_away_and_keeps_the_hook_of_the_user"
    ]
  },
  {
    "break": "init leaves a .gitattributes",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n",
    "new": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n    let _ = std::fs::write(target.join(\".gitattributes\"), \"x\\n\");\n",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_leaves_the_repo_as_git_sees_it_unchanged"
    ]
  },
  {
    "break": "the same, up to the first merge",
    "file": "crates/loopr/src/commands/init.rs",
    "old": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n",
    "new": "    report(\"taskstore\", rt.block_on(step_open_taskstore(target))?);\n    let _ = std::fs::write(target.join(\".gitattributes\"), \"x\\n\");\n",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_new_repo_goes_from_init_to_a_complete_plan_without_a_commit_by_hand"
    ]
  },
  {
    "break": "a .git that is a file is no git",
    "file": "crates/loopr/src/records.rs",
    "old": "git.exists() && (!git.is_dir() || has_repo())",
    "new": "git.is_dir() && has_repo()",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::run_in_a_linked_worktree_hides_the_files_and_leaves_the_hooks_alone"
    ]
  },
  {
    "break": "the new patterns are not counted",
    "file": "crates/worktree/src/excludes.rs",
    "old": "Ok(added)",
    "new": "Ok(0)",
    "run": "cargo test --offline -p loopr --lib commands::init::tests::",
    "tests": [
      "commands::init::tests::excludes_step_counts_what_is_new"
    ]
  },
  {
    "break": "records in git fail the attempt",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "self.stall_plan(&work.parent_id, reason).await;",
    "new": "self.fail_attempt(&mut work, Failure::new(FailureCause::GitError, reason)).await;",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "records_in_the_branch_of_the_plan_stall_it_until_they_are_gone",
      "records_in_a_bundle_stall_the_plan",
      "the_commands_of_the_reason_let_the_plan_go_on"
    ]
  },
  {
    "break": "the reason names the revival for the wrong places",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "if found.place.can_be_untracked()",
    "new": "if !found.place.can_be_untracked()",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "records_in_the_branch_of_the_plan_stall_it_until_they_are_gone",
      "the_commands_of_the_reason_let_the_plan_go_on"
    ]
  },
  {
    "break": "the daemon neither cleans up nor looks",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    records::leave_git(&target).await?;\n",
    "new": "",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_background_start_refuses_tracked_records_and_its_commands_help",
      "the_start_of_a_daemon_takes_the_old_setup_away_and_hides_the_records"
    ]
  },
  {
    "break": "the daemon does not hide the records",
    "file": "crates/loopr/src/daemon.rs",
    "old": "    records::hide_from_git(&target).await;\n",
    "new": "",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "the_start_of_a_daemon_takes_the_old_setup_away_and_hides_the_records",
      "a_pattern_of_the_user_that_shows_the_records_is_a_warning"
    ]
  },
  {
    "break": "a setup that cannot be removed stops the daemon",
    "file": "crates/loopr/src/records.rs",
    "old": "Err(e) => warn!(\"{e}\"),\n        }\n        refuse_tracked",
    "new": "Err(e) => return Err(e),\n        }\n        refuse_tracked",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_setup_that_cannot_be_removed_stops_init_and_not_the_daemon"
    ]
  },
  {
    "break": "the reason of a background start is short",
    "file": "crates/loopr/src/daemon.rs",
    "old": "let reason = e.to_string();",
    "new": "let reason = \"startup failed\".to_string();",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_background_start_says_what_to_do_about_a_corrupt_row",
      "a_background_start_refuses_tracked_records_and_its_commands_help"
    ]
  },
  {
    "break": "the integrator does not see a file at .loopr",
    "file": "crates/worktree/src/records.rs",
    "old": "if path == LOOPR_DIR.as_bytes() {",
    "new": "if path.is_empty() && false {",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "a_bundle_that_brings_no_folder_is_refused_and_the_records_stay",
      "a_branch_of_the_plan_without_the_folder_is_refused"
    ]
  },
  {
    "break": "nobody looks again before a merge",
    "file": "crates/integrator/src/lib.rs",
    "old": "        let again = records::refuse(std::slice::from_ref(b), \"HEAD\", &deps.target, deps.config.git_timeout).await;\n",
    "new": "        let again: Result<(), IntegrationError> = Ok(());\n",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "a_branch_that_moves_after_the_first_look_is_looked_at_again",
      "a_refusal_before_the_second_merge_takes_the_first_one_back"
    ]
  },
  {
    "break": "the same, for the daemon",
    "file": "crates/integrator/src/lib.rs",
    "old": "        let again = records::refuse(std::slice::from_ref(b), \"HEAD\", &deps.target, deps.config.git_timeout).await;\n",
    "new": "        let again: Result<(), IntegrationError> = Ok(());\n",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_bundle_that_is_refused_right_before_its_merge_is_merged_after_the_revival"
    ]
  },
  {
    "break": "a refusal leaves the merge that came before it",
    "file": "crates/integrator/src/lib.rs",
    "old": "if outcomes.iter().any(|(_, o)| matches!(o, MergeOutcome::NewMerge { .. })) {",
    "new": "if false {",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "a_refusal_before_the_second_merge_takes_the_first_one_back"
    ]
  },
  {
    "break": "a rollback leaves the records in the index",
    "file": "crates/integrator/src/git.rs",
    "old": "        store::TASKSTORE_SUBPATH,\n",
    "new": "        \"no-such-folder\",\n",
    "run": "cargo test --offline -p integrator --test records",
    "tests": [
      "records_that_a_validation_stages_survive_the_rollback"
    ]
  },
  {
    "break": "the same, for the two rollbacks alone",
    "file": "crates/integrator/src/git.rs",
    "old": "        store::TASKSTORE_SUBPATH,\n",
    "new": "        \"no-such-folder\",\n",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "git::tests::no_rollback_deletes_a_staged_record"
    ]
  },
  {
    "break": "a rollback runs although the records are in the index",
    "file": "crates/integrator/src/git.rs",
    "old": "    if !out.status.success() {\n        return Err(IntegrationError::Git(format!(\n            \"git {}: loopr's",
    "new": "    if false {\n        return Err(IntegrationError::Git(format!(\n            \"git {}: loopr's",
    "run": "cargo test --offline -p integrator --lib",
    "tests": [
      "git::tests::a_rollback_does_not_run_while_the_record_is_in_the_index"
    ]
  },
  {
    "break": "a git folder without a repo is a repo",
    "file": "crates/loopr/src/records.rs",
    "old": "(!git.is_dir() || has_repo())",
    "new": "true",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_git_folder_without_a_repo_in_it_is_no_git"
    ]
  },
  {
    "break": "the same, for init and the daemon",
    "file": "crates/loopr/src/records.rs",
    "old": "(!git.is_dir() || has_repo())",
    "new": "true",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "a_target_without_a_repo_starts_also_after_an_older_daemon"
    ]
  },
  {
    "break": "a repo that lost its HEAD is no repo",
    "file": "crates/loopr/src/records.rs",
    "old": "[\"HEAD\", \"objects\", \"refs\"]",
    "new": "[\"HEAD\"]",
    "run": "cargo test --offline -p loopr --lib records::tests::",
    "tests": [
      "records::tests::a_git_folder_without_a_repo_in_it_is_no_git"
    ]
  },
  {
    "break": "the revival does not name the target",
    "file": "crates/loopr/src/daemon/context/integration.rs",
    "old": "loopr -C {target} plan override",
    "new": "loopr plan override",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "the_commands_of_the_reason_let_the_plan_go_on"
    ]
  },
  {
    "break": "nothing is said about the branch that a new Plan needs",
    "file": "crates/worktree/src/records.rs",
    "old": "first check out the branch that it shall start from",
    "new": "it starts from the current commit",
    "run": "cargo test --offline -p loopr --test records",
    "tests": [
      "the_advice_to_make_a_new_plan_holds"
    ]
  }
]
```
