# Planning Doc: `sb borg harvest --force` updates notes in place

**Author:** Scott Idler (via agent)
**Date:** 2026-12-23
**Status:** In Review
**Review Passes Completed:** 5/5 (draft; correctness: copy saved before `distilled.yml`, missing criterion result recorded; clarity: which publishes keep the old lookup; edge cases: session missing from the harvest state, superseded notes, hand-renamed notes; excellence: release only after all phases) + panel round 1 folded in (6 must-fix, 12 cheap-win, 2 defer; 0 open, 0 disputed)

## Summary

`sb borg harvest --force` publishes a new note for a session, then deletes the old one. This doc makes it rewrite the session's existing note at its current path, and refuse to overwrite it with a degraded distillation. The merge code that keeps status, tags and extra keys already exists for replays; `--force` never reaches it.

## Problem Statement

### Background

- Scott, 2026-12-22, after two days of repairing the vault: asked whether a forced harvest would still damage notes, then ordered "write the plan to make --force update notes in place".
- `2026-08-15-harvest-note-identity-trace-keyed-replace.md` made a replay rewrite the note its trace produced. It kept `--force` as a fork: a second note.
- `2667c2e` (2026-10-15) changed that: `--force` still publishes under a new id, then removes every other note with the same `source:`. A month of forks had left 96 sessions with 2-5 notes each.
- Two symptoms are already fixed: `follows:` pointing at the deleted note (`9016dc9`) and `date:` reset to the harvest day (`5433d40`).
- House precedent: URL reingest had the same rename bug. `atomic::url_publish_path` (`borg/src/pipeline/atomic.rs`) fixed it by reusing the existing note's path.

### Problem

Measured on the forced harvest of 677 sessions, 2026-12-22:

- 572 notes got a new filename, because the model picks a new slug every time. 230 links in digests and entity pages broke.
- 421 notes lost at least one tag.
- 5 notes were replaced by a degraded one: a fallback body with few or no claims.
- `status:` was written as `unread` on every note. Nothing was lost only because every replaced note was already unread.

Cause:

- `classify_reappearance` (`borg/src/harvest/watermark.rs`) returns `FollowUp` for a forced session.
- `identity::resolve_prior_note` returns `None` for `ResolveIntent::FollowUp`, always.
- In `process_session_inner` (`borg/src/pipeline/session.rs`) no prior note means: new filename, no merge, then `retire_other_notes` deletes the old file.

### Goals

- A forced harvest leaves each session's note at the same path, so links to it keep working.
- `date:`, `status:`, existing tags and keys borg does not own survive.
- A forced harvest or a stage-2 replay never overwrites a note with a degraded distillation.
- Neither one touches a file that is not that session's own harvested note.
- The overwritten version stays recoverable.

### Non-Goals

- **Changing `harvest --force --fork`, nightly harvests or follow-up notes.** Excluded. They still create a second note.
- **Crash recovery of a nightly new note.** Excluded, it behaves as today: a retry may overwrite the note it wrote, degraded or not. Refusing there would leave the session out of the harvest state, and a second note would appear when the session grows.
- **Renaming notes that already have a poor filename.** Excluded. In place means the filename stays, even when the title changes.
- **Restoring tags the December harvests dropped.** Excluded. A data repair, not this behavior.
- **Exit codes.** Excluded. `harvest` and `replay` exit 0 when a thread fails today, and this doc keeps that.
- **Notes left behind when their session was folded into another thread's note.** Parked. Revisit when a harvest leaves a new one behind.
- **Keeping links to a session's extra notes.** Parked. When a session has several notes, the extras are still deleted. No session had more than one on 2026-12-23. Revisit when one appears with links to it.
- **Clearing the `degraded` flag on a receipt when a replay repairs the note.** Parked. Nothing here reads that flag. Revisit if the `sb doctor` count misleads again.
- **Crash recovery and `replay --fork` following `superseded-by:` to another session's note.** Parked. The vault had no superseded notes on 2026-12-23. Revisit when `dedupe-sessions` or association creates one.
- **Tag proposals counting old traces of one note as separate votes** (`cortex/src/proposals.rs`). Parked. It happens today, and a stable path reduces it.

## Proposed Solution

### Overview

Terms: a **replace** is `harvest --force` without `--fork`, or `replay --from-stage 2` without `--fork`. The **target** is the note a publish will overwrite. **Extras** are a session's other notes.

- A replace looks up the session's current note after the model call, and writes to that path.
- With a target in hand, the existing merge code runs unchanged.
- Before the write, two checks: the distillation is not degraded, and a copy of the target is saved.
- With no target, a replace publishes a new note, and never onto an occupied path.

### Architecture

Order of work in `process_session_inner` for a replace:

1. Distill the transcript and classify tags. No vault read yet.
2. Take `NOTE_WRITE_LOCK`.
3. `identity::session_notes(vault_root, source)` scans the vault once and returns the target and its extras.
4. If there is a target and `distilled.meta.validation.is_degraded()`: save the rejected distillation, return a refusal. Stop.
5. If there is a target: save a copy of it to staging, log the copy's path, then confirm the target still exists. Any failure stops here with nothing changed.
6. Write `distilled.yml` to staging.
7. Merge the target's frontmatter, render, write atomically.
8. Remove the extras that still exist through `rkvr`, then record the landed path. If the removal fails, log an error and still report the note as landed.

Which publish gets what:

- **Replace:** all steps.
- **`replay --fork`:** finds its own trace's note through `resolve_prior_note` as today, and gets steps 4 to 6.
- **Nightly new notes, follow-ups, `harvest --force --fork`:** `resolve_prior_note` before the model, and no steps 4 or 5, as today.

Why the lookup moves after the model call: the call takes seconds to minutes, and cortex moves notes from `inbox/` to `notes/` meanwhile. Today a replay resolves its note before the call and fails after paying for it if the note moved.

**Target selection** (`identity::session_notes`)

- Match `source: clyde://<primary-id>` **and** `type: session`. A hand-written note can cite a session: the vault has one (`type: note`, `origin: assisted`). It is neither target nor extra, and is logged. Today's `retire_other_notes` would delete it.
- Do not compare `harvest-body-hash`, as the existing resolver does. A cleaned transcript changes that hash.
- Skip notes that carry `superseded-by:`. They are never the target, and their chain is never followed: it can end at another session's note.
- Of the rest, take the newest `date:`, then the newest `ingested:`, then a note outside `inbox/`, then the first path. Cortex promotes by copy then delete, so a scan can see both copies, and the `inbox/` one is about to go.
- Everything else that matched, superseded notes included, is an extra.
- A note renamed by hand is found. So is one missing from the harvest state.
- If the harvest state has an entry for the session but no note is found, log a warning and publish new. The note was deleted, or its frontmatter does not parse.
- Replaces `latest_note_date` and `retire_other_notes`, and cuts two vault scans to one.

**No target**

- `harvest_publish_path` loses its `force` argument, which a replay sets to `true` today. That made a replay reuse the bare slug even when another session's note held it.
- A note with no target is created with `vault::note::write_atomic_new`, which refuses an occupied path.
- When `<slug>.md` and `<slug>--<id8>.md` are both taken, the name is `<slug>--<id8>--<trace>.md`. Today a session's third note under one slug overwrites its second; refusing instead would drop the third from a nightly run.

**`replace` is per thread.** `HarvestPlan.retire_prior` is one flag for the whole run, but force is computed per thread. A session that `--resume-from` skips and that has since grown is planned as a follow-up, and today still has its first note deleted. The flag moves to `ThreadDecision`, set from that thread's own force.

**Refusal**

- Covers replaces and every stage-2 replay.
- Uses the distiller's flag only. A failed tag classifier also marks a receipt degraded, but old tags are merged in, so nothing is lost and the write proceeds.
- One failed chunk counts as degraded, so a long session is refused more often than a short one.
- Does not ask whether the old note was degraded. Nothing records that reliably: a repaired note's receipt still says degraded, and two fallback kinds leave no mark in the note.
- Returns `IngestStatus::Failed` with `FailureStage::QualityBlocked`. For a harvest, the receipt is `failed`, the watermark entry stays as it was, and the note is untouched. The retry is `--force --resume-from <TIME>` with the same `--since`; a replay cannot retry it, because `members.yml` is staged only for a landed note.
- A replay reports the failure and changes nothing.

**Replaying an old trace**

- A stage-2 replay without `--fork` first reads the session's current note. If that note carries a different trace, it refuses before the model call and names the current trace.
- In bulk (`replay --from-stage 2 --since`), such a trace is skipped and counted as skipped, not failed. Bulk runs in directory order, so today an older transcript can land last.
- So a replay only rewrites the note its trace produced, and the watermark, which replay never updates, stays right.

**Staging must be on.** `harvest --force` without `--fork` fails at startup when `staging.enabled` is false, as `replay` does today. Without staging there is no copy.

**Trace id:** a forced harvest writes its new trace into the note. Receipts, `--resume-from` and staging all key on a trace per run.

### Data Model

No schema change, no new frontmatter key. Two staged files under `stages/<trace>/attachments/`:

- `replaced-<unix-seconds>.md`: the target's bytes before the overwrite. The timestamp keeps a second replay from erasing the first copy. To restore one, take the trace from the note's frontmatter and copy the file back.
- `refused-distilled.yml`: the distillation a refusal rejected, raw model output included.

Both expire with their trace. `sb borg retention sweep`, which an operator runs by hand, removes trace directories untouched for `staging.retention-days` (14 on ripr). Writing `distilled.yml` after the copy restarts that clock.

### API Design

- `identity::session_notes(vault_root: &Path, source: &str) -> Result<SessionNotes>` where `SessionNotes { current: Option<PathBuf>, extras: Vec<PathBuf> }`.
- `stages::distill::distill_for_publish_session` stops writing `distilled.yml`. Its one caller writes it after the refusal check.
- `retire_prior` becomes `replace` on `ThreadDecision` (moved from `HarvestPlan`), `ContentKind::Session` and the functions that pass it. The old name described the delete.
- CLI: no new flags. Report changes:
  - Dry run labels a replace `[replace]`, not `[follow-up]`.
  - The live header counts failures separately: `Published 672 thread(s), 5 failed:`. The log line in `borg/src/harvest.rs` that counts every outcome as published gets the same split.

### Implementation Plan

One commit per phase. Release only after Phase 4: Phase 2 alone would let a degraded result overwrite a note in place.

#### Phase 1: A working distiller in the session tests
**Model:** sonnet
- Every session test points at a missing `fabric` binary, so every distillation in them is degraded. The refusal would fail the replace and replay tests.
- Add a stub `fabric` script helper that returns valid session YAML with a chosen slug and summary, and one that fails. Pattern: `slides_fabric` in `borg/src/youtube/engine/stub.rs`.
- Move the replace and replay tests onto it: `borg/src/pipeline/session/tests.rs`, `session/tests/replace.rs`, `borg/src/harvest/publish/tests.rs`, `borg/tests/common/mod.rs`.
- No production code changes.
- **Success criteria:**
  - `cargo test -p borg -p sb --lib` passes, with a new test `stub_fabric_distills_without_a_fallback` asserting `fallback-reason: null` in the staged `distilled.yml`.
  - `cargo test -p borg -p sb --test replay_lands_same_note` passes on the stub.

#### Phase 2: Update the note in place
**Model:** opus
- Add `identity::session_notes`; delete `latest_note_date` and `retire_other_notes`.
- Use it in `process_session_inner` for every replace, under the lock.
- Move the `distilled.yml` write out of `distill_for_publish_session` to after the copy.
- Save the copy, confirm the path, merge, write, remove extras. Require staging for a forced replace.
- Drop `force` from `harvest_publish_path`; create new notes with `write_atomic_new`.
- Rename `retire_prior` to `replace` and set it per thread.
- Rewrite `a_force_reharvest_without_fork_replaces_the_prior_note`, which asserts a new path today.
- **Success criteria** (new tests, in `session/tests/replace.rs` unless named):
  - `a_replace_keeps_the_path_and_everything_borg_does_not_own`: with a new slug and a new body hash, the path, `date`, `status: read`, a user key, a `cortex-` key and the old tags (below the cap) survive, for a forced harvest and a replay.
  - `a_replace_finds_a_note_that_moved_during_the_distill`: the note at its new path is updated, and one note exists. With copies in both `inbox/` and `notes/`, the `notes/` one wins.
  - `a_replace_saves_the_note_it_overwrites`: the staged copy equals the old bytes, and a failed copy leaves the note and `distilled.yml` byte-identical.
  - `a_replace_ignores_notes_that_are_not_the_sessions_own`: a `type: note` file with the same `source:`, and a superseded note, are never the target. The first is never deleted.
  - `a_replay_with_no_note_left_never_takes_an_occupied_filename`.
  - In `borg/src/harvest/tests.rs`: `a_forced_session_missing_from_the_state_is_a_replace`, `a_resumed_session_that_grew_is_a_follow_up_and_keeps_its_first_note`, and `a_forced_replace_requires_staging`.

#### Phase 3: Refuse degraded results and outdated replays
**Model:** opus
- Return the refusal and write `refused-distilled.yml`.
- Check a replay's trace against the session's current note before the model call; refuse one trace, skip in bulk.
- Count failures in the harvest report header and log line.
- **Success criteria:**
  - `a_degraded_distill_never_overwrites_a_note`: for a forced harvest, a replay and `replay --fork`, the note and `distilled.yml` are byte-identical. The harvest receipt is `failed` / `quality-blocked`, and its watermark entry is unchanged.
  - `a_degraded_distill_still_publishes_a_new_session`, `a_failed_tag_classifier_does_not_block_a_replace`, and `crash_recovery_still_completes_when_degraded`.
  - `replaying_an_outdated_trace_changes_nothing`: refused alone, skipped in bulk, and the stub distiller is never called.

#### Phase 4: End-to-end test, help text and docs
**Model:** sonnet
- `borg/tests/force_updates_in_place.rs`: through `plan_harvest` and `publish_plan`, publish several sessions, add notes that link to them, then force all of them with a stub that returns different slugs and summaries. One session's distill fails.
- Update the `--force` and `--fork` help text, the dry-run label, `borg/AGENTS.md` contract 11, the amendment block in the 2026-08-15 design doc, and the comments that say a forced harvest forks.
- **Success criteria:**
  - `cargo test -p borg -p sb --test force_updates_in_place` passes. Same set of note paths before and after, and every link resolves. Exactly one session fails, and its note is byte-identical. Every other note has the new summary, trace and body hash.
  - `otto ci` exits 0.

## Acceptance Criteria

- [ ] `cargo test -p borg -p sb --test force_updates_in_place` exits 0.
  - Observed on main: `cargo test -p borg -p sb --test force_updates_in_place` exits 101, no test target of that name. Phase 4 creates it.
- [ ] `rg -c 'assert_ne!\(first_path, forced_path, "the fresh note lands under its new id"\)' borg/src/pipeline/session/tests.rs` finds nothing (exit 1).
  - Observed on main: prints `1`. The test asserts today's rename and passes.
- [ ] `rg -n 'write_distilled_yml' borg/src/pipeline/session.rs` finds at least one line: the write happens after the refusal check.
  - Observed on main: no output, exit 1.
- [ ] `rg -n 'latest_note_date|retire_other_notes|retire_prior' borg/src sb/src` finds nothing (exit 1).
  - Observed on main: 34 matching lines.
- [ ] `sb borg harvest --help` describes `--force` as updating each session's note in place.
  - Observed on main: "Re-distill and re-publish in-scope already-published sessions."

## Resolved Decisions

All 2026-12-23. Panel round 1: Architect approved as written; Staff Engineer asked for changes, and the code supported it.

- **A degraded result never overwrites, even a degraded note.** Whether the old note is degraded is not recorded reliably, and swapping one fallback for another gains nothing. Both reviewers agreed.
- **The refusal leaves nightly crash recovery alone.** The panel suggested refusing there too and recording the watermark from the existing note. Leaving that path unchanged closes the same gap with less code.
- **The note takes the new trace id.** Keeping the old one makes the rerun invisible to receipts, breaks `--resume-from`, and overwrites the old staged files before the refusal can protect them.
- **The recovery copy goes to staging, not `rkvr`.** `borg::rkvr` can only archive and delete. `rkvr bkup` never expires its copies. Staging expires, needs no external binary and works in tests.
- **14 days of recovery is accepted**, against 21 for today's deletes. The sweep is run by hand, so 14 days is the earliest a copy can go.
- **A session's extra notes are still deleted.** `2667c2e` ordered one note per session.
- **An outdated trace is refused, not replayed.** The panel suggested updating the watermark for a named trace. Refusing covers both cases with one rule. `--fork` still replays an old trace into a second note, and the staged copy restores an old version.
- **A session in the harvest state with no readable note publishes new, with a warning.** The panel suggested failing it. 326 recorded sessions have no live note, so that would block a forced harvest of any of them.
- **Two copies saved in the same second are not handled.** It takes two replays of one trace, each after its own model call, under an exclusive lock.

## Alternatives Considered

### Alternative 1: Keep the new filename and repoint links
- **Description:** publish as today, then rewrite every link to the old name.
- **Pros:** the filename follows the title.
- **Cons:** borg edits daily notes, digests and entity pages it does not own. Status, tags and extra keys still need the merge.
- **Why not chosen:** it writes hundreds of other notes to avoid keeping one filename.

### Alternative 2: Leave a redirect note at the old path
- **Description:** publish new, leave a `superseded-by:` note behind.
- **Pros:** links resolve to something.
- **Cons:** every forced harvest adds one dead note per session, and chains grow.
- **Why not chosen:** `2667c2e` exists because of leftover notes.

### Alternative 3: Resolve through the existing trace lookup
- **Description:** pass the previous trace from the watermark to `resolve_prior_note`.
- **Pros:** no new lookup.
- **Cons:** its hash check rejects a changed transcript, its index is stale once cortex moves a file, and a session missing from the watermark has no trace.
- **Why not chosen:** the December harvest existed because the transcripts changed.

## Technical Considerations

### Dependencies
None added.

### Blast Radius
- This repo only: `borg` and the `sb` report and help text. No config key, database or schema change.
- The nightly timer never passes `--force`, and crash recovery is left alone, so nightly behavior does not change.
- `replay --from-stage 2` changes: it refuses outdated traces and degraded results.
- cortex: a rewritten note keeps `cortex-classified*`, so it stays in `notes/` and is not classified again. Quality, links and embeddings refresh on the next cycle, as after a replay.

### Performance
One vault scan per replace under the lock, down from two.

### Security
None. No new input, network call or credential.

### Testing Strategy
- Each new test must fail when its change is removed. The implementer proves this and records it.
- No test may call the installed `rkvr`: `cfg!(test)` guards unit tests only, so the integration test must not create extras.
- The tag cap is not exercised in the session tests: their fixtures load no tag vocabulary. The cap code is unchanged and has its own tests.

### Rollout Plan
- Ship through `/plan:release`.
- After the deploy, run the installed `sb borg harvest --force --live` once against a temporary vault: a config with `vault.root-path`, `vault.inbox-path` and `staging.root` in a temporary directory, `XDG_DATA_HOME` there too, and stub scripts for `fabric` and `harvest.clyde-binary`. Expect the seeded note rewritten at the same path. No model call, no live note.
- A forced harvest on the live vault costs model calls and rewrites notes, so it happens when Scott orders one, not as part of this plan.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| cortex moves or edits the note between the lookup and the write (it does not take borg's lock) | Low | Med | Path check just before the write; the staged copy holds the old bytes |
| Hand edits to a note's body are lost | Med | Med | True today; the staged copy keeps them until the retention sweep |
| A note at the tag cap gains no ordinary new tags, and a new protected tag displaces an old ordinary one | High | Low | Same rule as replays: 238 session notes hold 8 tags |
| A refused session is not retried by a plain harvest | Med | Low | It shows as `FAIL` with its reason; `--resume-from` retries it |

## Open Questions

None.

## References

- `docs/design/2026-08-15-harvest-note-identity-trace-keyed-replace.md`
- `borg/AGENTS.md` contract 11; `borg/src/pipeline/AGENTS.md` contracts 10 and 11
- Commits `2667c2e`, `9016dc9`, `5433d40`
