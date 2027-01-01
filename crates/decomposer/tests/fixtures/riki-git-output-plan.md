# Planning Doc: Git output stays on the server, and hidden characters show

**Author:** Scott Idler (drafted with Claude)
**Date:** 2026-12-27
**Status:** In Review
**Review Passes Completed:** 5/5

## Summary

Four fixes in riki's two Rust crates. Links that could run a script get a test that keeps them harmless. A git call that times out no longer leaves its child processes behind. Error messages in the browser no longer show git's output or paths of the server. A page with invisible or direction-changing characters says so.

## Problem Statement

### Background

- `docs/design/2026-10-02-riki-learnings-fixes.md` on the branch `wiki-learnings-fixes` lists twelve phases, written against v0.1.2. None was built. This doc takes its Phases 2, 3, 4 and 10 and replaces them.
- Each point was checked again on `main` at `eeda3b0` (v0.1.3) on 2026-12-27. All of them are still open.
- Its Phases 9 (names that differ only in case) and 11 (page size limit) also need Rust only. They get their own doc after this one is merged, because they change the same files. The other six phases need the editor.

### Problem

- **Git's output reaches the browser.** A failed push answers 502 with git's whole stderr (`server/src/api.rs`, `server/src/api/ops.rs`). A failed fetch puts it into the 503 body and into `/status`. A 500 carries the text of the git2 error. All of them can name paths of the server and the URL of the remote. The one line that helps the reader, such as `GH006: Protected branch update failed`, is lost between git's hints.
- **A git timeout leaves processes behind.** `run_output` in `core/src/store.rs` kills only `git`, not the `ssh` that git has started. A dropped request does the same. Reproduced: the grandchild lives on after a timeout, after a drop, and when its parent exits first.
- **Git's output is read in the language of the host.** riki parses that output, and `run_output` sets no locale. Reproduced: the child sees `LC_ALL=de_DE.UTF-8`.
- **Hidden characters are invisible to the reader.** Characters that change the direction of text (U+202A to U+202E, U+2066 to U+2069) or that have no width (U+200B, U+2060, U+FEFF) render as nothing. Text or code can then read differently from what it is.
- **Nothing keeps script links harmless.** comrak blanks or encodes them today, and only one test covers one form of them.

### Goals

- A test fails when a link or an image in a page could run a script.
- A git call that times out or is dropped leaves none of the processes in its process group behind, and git answers in one language on every host.
- No error body and no `/status` text contains anything that riki's own git wrote, except the `!` line of a push. What the remote sends (`remote:` lines) passes unchanged, whatever it says. The link to the source on GitHub stays in the page.
- A page with hidden or direction-changing characters shows a notice with their count and the first line, and the log names the page.

### Non-Goals

- No change below `editor/` and no rebuild of `server/assets/`.
- No new crate in `Cargo.lock`.
- No page is refused or changed because of hidden characters. A refusal would also block the edit that removes them.
- No new field in a JSON body and no other status code.

## Proposed Solution

### Overview

- Four phases, one after the other. Phases 2 and 3 both change `core/src/store.rs`, and Phases 3 and 4 both change `core/src/wiki.rs`.
- Every phase leaves these commands green: `cargo test --workspace --all-features`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo fmt --all --check`.

### Architecture

- **The process group (`core/src/store.rs`).** `run_output` starts the command in a process group of its own. A guard holds the `Child`. Its `Drop` kills the whole group with SIGKILL while `child.id()` is `Some`. Tokio answers `None` once the child is reaped, so the guard can never hit a process id that was given to somebody else. For that, both pipes are read to their end before the child is waited for. `wait_with_output` reaps too early for this. When reading a pipe fails, `run_output` returns `StoreError::Io`, and the guard kills the group. `kill_on_drop(true)` stays.
- **What the browser sees of a push (`core/src/store.rs`).** `browser_message(stderr: &str) -> String` keeps the porcelain line that begins with `!` and the lines that begin with `remote:`, each without trailing blanks. A `remote:` line without a text goes, and so does everything else. When nothing is left, it is `push failed; see the server log`. The log keeps the full text, as today (`core/src/write.rs`).
- **The other bodies (`server/src/api.rs`, `core/src/wiki.rs`).** They become fixed sentences that end with `see the server log`. The log lines beside them stay.
- **Hidden characters (`core/src/page.rs`).** `hidden_controls(text: &str) -> Option<HiddenControls>` looks at the source text of the page. It is no `StaticRule`, so the page stays editable.

### Data Model

- `HiddenControls { count: usize, first_line: usize }` in `core/src/page.rs`. Lines count from 1 and from the top of the file, front matter included.
- `Unreachable` in `core/src/wiki.rs` loses its field `error`. After Phase 3 only the log needs that text, and `Wiki::fetch` writes it there already.

### API Design

No route and no status code changes. Only these texts do:

| Response | Today | After |
|---|---|---|
| 502, a push failed (save, move, delete, restore) | git's whole stderr | the `!` line and the `remote:` lines, or `push failed; see the server log` |
| 409, a push was refused too often | the `!` line of git | unchanged |
| 503, a fetch failed | `upstream unreachable: <stderr>` | `upstream unreachable; see the server log` |
| 500 | `<context>: <error>` | `<context>; see the server log` |
| `/status` without upstream | `upstream unreachable since <time>: <stderr>` | `upstream unreachable since <time>; see the server log` |

### Implementation Plan

#### Phase 1: Links that could run a script

**Model:** sonnet

- Add one test, `no_link_or_image_can_run_a_script`, to `core/src/render/tests.rs`. It renders each input with the helper `html` of that file and has a table of inputs and expected attributes. It compares the attribute and not the whole HTML, because an autolink keeps its address as visible text.
- Blanked, so the attribute is `href=""` or `src=""`: `javascript:` in lower, upper and mixed case, `javascript&colon;`, `javascript&#58;`, `vbscript:`, `data:text/html` and `file:`, as an inline link. For `javascript:` also as an autolink in angle brackets, as a reference definition and as an image. For `data:image/svg+xml` as an image.
- Made relative, so the address begins with the encoded text and has no scheme: `java&Tab;script:` gives `java%09script:`, `java&NewLine;script:` gives `java%0Ascript:`, `java&#13;script:` gives `java%0Dscript:`, a U+200B inside the word gives `java%E2%80%8Bscript:`, `&#1;javascript:` gives `%01javascript:`, and `&#32;javascript:` gives `%20javascript:`.
- Kept: `data:image/png` as an image.
- When comrak's output differs from this list for an input, the test states the output that is harmless, and a comment names the difference.

**Success criteria:**

- `cargo test -p riki-core --lib -- --exact render::tests::no_link_or_image_can_run_a_script` runs 1 test, and it passes.
- The same test fails when `core/src/render.rs` sets `options.render.r#unsafe = true`.

#### Phase 2: A stopped git call takes its processes with it

**Model:** opus

- Change `run_output` in `core/src/store.rs`: set `LC_ALL=C`, start the command with `process_group(0)`, and hold the child in a guard whose `Drop` kills the process group while `child.id()` is `Some`.
- Read stdout and stderr to their end at the same time with `tokio::try_join!`, then wait for the child. The timeout covers both steps. An error while reading is returned as `StoreError::Io`.
- Kill with `rustix::process::kill_process_group`. Add `rustix` 1.1.5 with the feature `process` to the dependencies in `core/Cargo.toml`. It is in `Cargo.lock` at that version already, so `Cargo.lock` gains one line in the list of `riki-core` and no package.
- Add the tokio features `io-util` and `macros` to the dependencies in `core/Cargo.toml`. Without them `cargo check -p riki-core` fails, and a build of the whole workspace hides that.
- Update the doc comment of `run` in `core/src/store.rs`, which describes `wait_with_output` and `kill_on_drop`. It says also that a process which starts its own session survives.
- Add these tests to `core/src/store/tests.rs`. They find out through `/proc/<pid>/stat` whether a process is alive, and state `Z` counts as dead. Each test first shows that this helper calls the process of the test itself alive. They wait, with a limit, until the file has a number in it.
  - `a_timeout_ends_the_whole_process_group`: `sh -c 'sleep 30 & echo $! > <file>; wait'` with a timeout of 3 seconds gives `StoreError::Timeout`, and the `sleep` is gone within 2 seconds.
  - `a_dropped_call_ends_the_whole_process_group`: the same command with a timeout of 30 seconds, and the future is dropped once the file is there. The `sleep` is gone within 2 seconds.
  - `a_parent_that_has_exited_still_loses_its_group`: `sh -c 'sleep 30 & echo $! > <file>'` with a timeout of 3 seconds gives `StoreError::Timeout`, and the `sleep` is gone within 2 seconds.
  - `git_answers_in_the_c_locale`: a command that has `LC_ALL=de_DE.UTF-8` set and prints `$LC_ALL` prints `C`.

**Success criteria:**

- `cargo test -p riki-core --lib -- --exact store::tests::a_timeout_ends_the_whole_process_group store::tests::a_dropped_call_ends_the_whole_process_group store::tests::a_parent_that_has_exited_still_loses_its_group store::tests::git_answers_in_the_c_locale` runs 4 tests, and all pass.
- The first three fail without the kill in the guard, and the last one fails without the line that sets `LC_ALL`.
- `cargo check -p riki-core` exits 0, and `cargo tree -p riki-core --depth 1 -e normal` lists `rustix v1.1.5`.

#### Phase 3: Error messages without git's output

**Model:** sonnet

- Add `pub fn browser_message(stderr: &str) -> String` to `core/src/store.rs`, beside `classify_push`, as described under Architecture.
- Use it for `SaveOutcome::PushFailed` in `server/src/api.rs` and for `WriteOutcome::PushFailed` in `server/src/api/ops.rs`.
- Change `fetch_failed` and `internal` in `server/src/api.rs` to the texts in the table under API Design. `internal` keeps its log line. `fetch_failed` no longer needs its parameter, and the fetch error is in the log already. The variants `SaveOutcome::FetchFailed(String)` and `WriteOutcome::FetchFailed(String)` stay as they are, and both handlers match them with `FetchFailed(_)`.
- Change `status_error` in `core/src/wiki.rs` to the text in that table, and remove the field `error` from `Unreachable`. Adapt `server/src/render/tests.rs`, which builds one.
- Update two statements in `docs/design/2026-10-01-riki.md` that promise git's stderr with a 502: the step `any other rejection (auth, protected branch)` and the risk `Push credential or branch protection blocks writes`. Each names this doc.
- Add tests to `core/src/store/tests.rs` and `core/src/wiki/tests.rs`:
  - `browser_message_keeps_only_what_the_remote_says`: a `!` line, a `remote: error: GH006: Protected branch update failed for refs/heads/main.` line with eight trailing blanks, an `error: failed to push some refs to 'file:///srv/x.git'` line and a `hint:` line. The first two stay, without the blanks. Without such lines the result is `push failed; see the server log`.
  - `the_status_of_an_unreachable_upstream_names_no_path`: the text ends with `; see the server log` and does not contain the folder of the upstream.
- Add tests to `server/src/api/save_tests.rs` and `server/src/api/ops_tests.rs`:
  - Rename `any_other_push_failure_is_502_with_gits_stderr` to `any_other_push_failure_is_502_without_gits_stderr`. It expects exactly `push failed; see the server log`.
  - `a_push_that_a_hook_refuses_shows_the_lines_of_the_remote`: the upstream has a `pre-receive` hook that prints the GH006 text and exits 1. The test sets `core.hooksPath` in the config of the upstream to its own hooks folder, because a global setting of the host would hide the hook. The body is a 502 with that line, without `file://`, without `hint:` and without the folder of the upstream.
  - `a_failed_fetch_names_no_path`: with the upstream moved away, a save answers 503 with exactly `upstream unreachable; see the server log`.
  - `an_internal_error_shows_only_its_context`: the body of `internal("saving", "/srv/secret")` has `saving; see the server log` as its error.
  - `a_move_that_cannot_be_pushed_shows_no_git_stderr` in `server/src/api/ops_tests.rs`: the same refusal as in the renamed test, for a move.

**Success criteria:**

- `cargo test -p riki-core --lib -- --exact store::tests::browser_message_keeps_only_what_the_remote_says wiki::tests::the_status_of_an_unreachable_upstream_names_no_path` runs 2 tests, and both pass.
- `cargo test -p riki-server --lib -- --exact api::save_tests::any_other_push_failure_is_502_without_gits_stderr api::save_tests::a_push_that_a_hook_refuses_shows_the_lines_of_the_remote api::save_tests::a_failed_fetch_names_no_path api::save_tests::an_internal_error_shows_only_its_context api::ops_tests::a_move_that_cannot_be_pushed_shows_no_git_stderr` runs 5 tests, and all pass.
- `grep -rn 'BAD_GATEWAY, stderr' server/src` finds nothing.

#### Phase 4: A notice for hidden characters

**Model:** sonnet

- Add `HiddenControls` and `hidden_controls` to `core/src/page.rs`. The characters are U+202A to U+202E, U+2066 to U+2069, U+200B, U+2060, and U+FEFF anywhere but at the start of the file.
- Not among them, because correct text uses them: U+200C and U+200D (Persian, Indic scripts, emoji), U+200E, U+200F and U+061C (Arabic, Hebrew).
- Add a function to `server/src/render.rs` that turns `HiddenControls` into `<div class="banner" role="status">3 hidden or bidirectional control characters, first at line 12.</div>`, with `character` for one. The class has to be `banner`, because the editor replaces everything with that class after a save.
- Show it in `page_at` in `server/src/pages.rs`, after the banners that are there. The source of the page is read after those banners are built, so the notice is added once the source is there. The signature of `render::banners` stays.
- Write one WARN per page with such characters when the search index is built, in `Wiki::search` in `core/src/wiki.rs`. It names the file, the count and the first line. It covers the pages that the index takes in, so not those that break a static rule. It is written in `Wiki::search` itself and not inside `spawn_blocking`, because the log of a test belongs to its thread.
- Add tests:
  - `hidden_controls_are_counted_with_their_first_line` in `core/src/page/tests.rs`: one case per range and single character of the list, one with front matter above, and one with U+FEFF at the start of the file, which does not count.
  - `text_in_other_scripts_has_no_hidden_controls` in `core/src/page/tests.rs`: Arabic with U+061C, Hebrew with U+200F, a Latin word with U+200E, Persian with U+200C, and a family emoji with U+200D. Each gives `None`. The same text with one U+202E added gives a count of 1, so the test also fails when nothing is found at all.
  - `a_page_with_hidden_controls_is_named_in_the_log` in `core/src/wiki/tests.rs`, with the `LogBuffer` of that file.
  - `a_page_with_hidden_controls_says_so` in `server/src/pages/tests.rs`: a page with U+202E on a known line has the notice with that line. A page without such a character has none.

**Success criteria:**

- `cargo test -p riki-core --lib -- --exact page::tests::hidden_controls_are_counted_with_their_first_line page::tests::text_in_other_scripts_has_no_hidden_controls wiki::tests::a_page_with_hidden_controls_is_named_in_the_log` runs 3 tests, and all pass.
- `cargo test -p riki-server --lib -- --exact pages::tests::a_page_with_hidden_controls_says_so` runs 1 test, and it passes.
- All four tests of this phase fail when `hidden_controls` returns `None`. `text_in_other_scripts_has_no_hidden_controls` also fails when U+200C, U+200D, U+200E, U+200F or U+061C is added to the list.

## Acceptance Criteria

- [ ] `cargo test --workspace --all-features` exits 0, and so do `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo fmt --all --check`.
  - Observed on main: `cargo test --workspace --all-features` ends with exit 0 and 350 tests passed (184, 163, 1 and 2). `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo fmt --all --check` end with exit 0. 2026-12-27 at `eeda3b0`.
- [ ] `cargo test -p riki-core --lib -- --exact render::tests::no_link_or_image_can_run_a_script` runs 1 test, and it passes.
  - Observed on main: `running 0 tests`, 2026-12-27. Phase 1 adds it.
- [ ] `cargo test -p riki-core --lib -- --exact store::tests::a_timeout_ends_the_whole_process_group store::tests::a_dropped_call_ends_the_whole_process_group store::tests::a_parent_that_has_exited_still_loses_its_group store::tests::git_answers_in_the_c_locale` runs 4 tests, and all pass.
  - Observed on main: `running 0 tests`, 2026-12-27. Phase 2 adds them.
- [ ] `grep -rn 'BAD_GATEWAY, stderr' server/src` finds nothing, and `cargo test -p riki-server --lib -- --exact api::save_tests::a_push_that_a_hook_refuses_shows_the_lines_of_the_remote` runs 1 test that passes.
  - Observed on main: the search finds `server/src/api.rs:389` and `server/src/api/ops.rs:186`, and the test command says `running 0 tests`, 2026-12-27. Phase 3 changes both.
- [ ] `cargo test -p riki-server --lib -- --exact pages::tests::a_page_with_hidden_controls_says_so` runs 1 test, and it passes.
  - Observed on main: `running 0 tests`, 2026-12-27. Phase 4 adds it.

## Resolved Decisions

- **Two docs instead of one (2026-12-27).** The case of names and the page size limit follow in a second doc. Both change `core/src/wiki.rs`, `server/src/pages.rs` and `server/src/api.rs` after this one, so their line numbers and tests are only known then.
- **`rustix` and not `libc`.** It has a safe function for the kill, and riki has no `unsafe` code today. Both are locked already.
- **No `conflict` field in 409 bodies.** Its only reader would be the editor, and that work is not in this doc.
- **U+200E, U+200F and U+061C are allowed.** The old doc listed them as hidden and also demanded no notice for correct Arabic and Hebrew. Both cannot hold.
- **The list of hidden characters is closed.** U+200B stays on it, although Thai and Khmer use it between words: a notice there is a small price. Not on it are U+00AD, U+2061 to U+2064 and the tag characters U+E0020 to U+E007F, which flags such as Scotland's use.
- **Only the source is searched for hidden characters.** `&#x202E;` in the source becomes such a character in the page, without a notice. The source shows it as text to whoever edits the page. A search in the HTML would lose the line number.
- **A process that starts its own session survives the kill.** The background maintenance that git starts after a fetch does that, and it should finish. The `ssh` of a fetch or push stays in the group. An `ssh` with `ControlPersist` in the host's config leaves its shared connection open, and that is what the setting asks for.
- **A call that ends by itself kills nothing.** Both pipes are closed then, and the child is reaped.
- **`docs/design/2026-10-02-riki-wiki-operations.md` stays.** The old doc wanted it changed, but it does not promise git's stderr.

- **The review of this doc (2026-12-27): 2 must-fix and 8 smaller findings, all in the text. Nothing open, nothing disputed.** Three were refuted with a test: reading the pipes before the wait does not kill a process with its own session, the tokio features are needed, and the test of Phase 1 does fail in comrak's unsafe mode.

## Alternatives Considered

### Alternative 1: Kill the group only in the timeout branch
- **Description:** no guard, one kill when the timeout fires.
- **Pros:** fewer lines.
- **Cons:** a browser that disconnects drops the request, and then nothing kills the group.
- **Why not chosen:** the drop leaves the same processes behind. It was reproduced.

### Alternative 2: Remove only paths and URLs from git's stderr
- **Description:** patterns that cut out what must not be shown.
- **Pros:** more of git's text stays.
- **Cons:** every form that no pattern knows gets through.
- **Why not chosen:** a short list of what may be shown fails closed.

### Alternative 3: Refuse to save a page with hidden characters
- **Description:** a `StaticRule`, as for a leading byte-order mark.
- **Pros:** they could not get in through the browser.
- **Cons:** a page that has them already could not be repaired in the browser.
- **Why not chosen:** the notice is enough for a reader, and the edit stays possible.

## Technical Considerations

### Dependencies

- `rustix` 1.1.5 becomes a direct dependency of `riki-core`. No other change.

### Blast Radius

- Only `scottidler/riki`. No config key changes, so `dotfiles` needs nothing.
- Nothing that was found in my other repos reads the error texts or the text in `/status`. Gatus asks for `/`.

### Performance

- One more pass over the text of a page when it is shown and when the search index is built.

### Security

- Less of the server is visible in the browser. The readers are logged in at the edge already, so this is about readable messages first.

### Testing Strategy

- Each test is named in its phase, and each has to fail without the change that it is about.
- None needs Node, a browser or a network.

### Rollout Plan

- After the merge: a release and a restart of the `riki` user unit. That is no part of the build.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| The kill hits a foreign process group | Low | High | Only while `child.id()` is `Some`, so the leader is not reaped and its id is not free |
| A test about processes fails on a busy machine | Med | Low | It waits for the file with the process id, and the limits are seconds |
| A `remote:` line names something private | Low | Low | It is what the remote tells the person who pushes |

## Open Questions

None.

## References

- `docs/design/2026-10-02-riki-learnings-fixes.md` on the branch `wiki-learnings-fixes`
- `docs/design/2026-10-01-riki.md`

## Intent

- Whoever edits a page in the browser understands why a save was refused, and knows what to do next. What the remote says about it is the best help there is.
- What happens inside the server stays in its log. The readers are logged in already, so this matters for readable messages first and for secrecy second.
- An edit that is lost, or refused without a reason, is worse than a message that nobody understands.
- How a message is worded does not matter.
