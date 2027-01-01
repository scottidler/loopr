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
