# Design Document: lokr ease of use

**Author:** Scott Idler
**Date:** 2026-11-28
**Status:** Approved
**Review Passes Completed:** 5/5

## Summary

lokr keeps data correct but is awkward to use: entry names carry whole paths, there is no way to see or pull out one file, the lock file sits beside every archive, errors print a developer trace, and `status` misreports a watcher with no key. This doc fixes the nine items from the 2026-11-28 hands-on run, adopts the house CLI/daemon patterns from Scott's other tools, and replaces engine-level assertions with user-journey tests as the bar for done.

## Problem Statement

### Background

- lokr (design `docs/plan/2026-11-27-lokr.md`, rm in `docs/plan/2026-11-27-lokr-rm.md`, both Implemented) has `add`, `checkout`, `checkin`, `merge`, `rm`, `unlock`, `status` and a watch. Branch `lokr`, HEAD 89f467f, no tags: nothing is released, so the wire protocol and on-disk names can change freely (`PROTOCOL_VERSION` stays 1, same call as `lokr-rm.md:137`).
- 2026-11-28: Scott ran the installed build: "it doesnt seem to work", then "I dont think the human centered ease of use and utility is there yet". A sandbox run of nine everyday tasks (lock a folder, add later, see contents, take one out, edit, remove, wrong password, watch a download, restart) passed on data and failed on usability.

### Problem

Observed on the installed build (sandbox `/tmp/lokr-ux-u1JY`, re-checked on `/tmp/lokr-ac-BJUA`):

1. Entry names keep the typed path. `lokr add box.7z $HOME/src/sub/x.jpg` stores `tmp/lokr-ac-BJUA/home/src/sub/x.jpg` (`add/plan.rs:146-157` `given_name`, `entry.rs:19-36`). A later `lokr rm box.7z x.jpg` fails `matches no entry`. The watch already names by file name (`watch/worker.rs:256-282`), so `add` and the watch disagree.
2. No `ls`: the only way to see names is a full checkout.
3. No way to take one file out: checkout decrypts every block (`engine/extract.rs:32-125`) to tmpfs.
4. `status` prints `(active)` for a watcher with no key and files waiting. `active` means only "the inotify watch registered" (`watch.rs:245-250`); the worker's pending and held sets (`watch/worker.rs:29-40`) are never shared.
5. `checkin` takes only the 8-hex id, scraped from stderr. A second `checkout` of the same archive makes a second plaintext copy (`checkout.rs:208-260`).
6. Errors print `Location: crates/lokr/src/client.rs:123:44`: both bins use `fn main() -> Result<()>`, so std prints eyre's Debug form. With no tty, a missing password reads `cannot read the password: No such device or address (os error 6)` (`password.rs:80-82`). `matches no entry` gives no hint (`remove.rs:42-48`).
7. Expiry prints in UTC (`2026-11-29T01:07:53Z`, which is 5:07 PM PST on Nov 28) from `manifest.rs:94-105`. Paths print unnormalized (`Documents/../docs.7z`) because every `cmd_*` uses `std::path::absolute` (`lokr.rs:143,164,216,252,293`).
8. The tests prove bytes, not use: no test walks a user's day.
9. Every archive gets a permanent `<archive>.lokr-lock` beside it (`names.rs:19,37-42`), which also forces the 245-byte archive name limit (`ArchiveNameTooLong`) and a writable archive dir for checkout.

Also hit: `otto install` installs binaries only; the unit is a manual `cp` (README steps 3-4), and Scott's `systemctl --user --now lokr-daemon` failed because no unit existed.

### Goals

Each item is traceable to Scott, 2026-11-28 ("lets create the plan with all nine items"):

- G1 names: "we should store relative to the files only not any path".
- G2 `lokr ls`.
- G3 `lokr get` one file out.
- G4 honest watch status.
- G5 checkin by archive; one checkout per archive.
- G6 errors a user can act on.
- G7 local time, clean paths.
- G8 journey tests as the bar for done.
- G9 locks out of the archive dir: "I dont love the name of a lockfile ... amateur hour".
- G10 house patterns: "my other tools should give you maybe relevant best practies to steal" (survey of aka, second-brain, loopr, slack-cli, eratosthenes, okta-cli and others, 2026-11-28).

Derived scope (a goal depends on it):

- D1 keep-both on a cross-add name clash (G1). With file-name entries, `add box.7z ~/a/notes.txt` then `add box.7z ~/b/notes.txt` would silently replace the first file, whose source is already deleted (`engine/add.rs:122-131`). Today that needs identical paths; under G1 it is routine.
- D2 change detection before publish and before any source delete (G9). A per-user runtime lock no longer serializes a second user's daemon on a shared archive. D2 detects an archive that changed since it was opened and refuses to publish or delete sources; it does not serialize writers (panel round 1, both seats).
- D3 `lokr daemon install|uninstall|status` (G10, plus the unit friction above), and `otto install` that restarts an active daemon.

### Non-Goals

- Excluded: a version handshake between client and daemon (aka, loopr do one). `otto install` restarts an active daemon (D3), which closes the stale-daemon case on this machine. Parked: revisit if a mismatch is ever observed.
- Excluded: renaming entries in existing archives to the new form. Nothing is released; Scott's own archives keep old names and `rm`/`get` still match them literally, with the hint (G6) finding them by file name.
- Excluded: a cleanup verb for old `.lokr-lock` sidecars. README says to delete them; `is_lokr_internal` keeps skipping them.
- Excluded: `ls` pagination. Capped by bytes with a `... and M more` line, like rm's preview. taste.md: "make it be a problem first".
- Excluded: keeping the watch from archiving a file the user copied into the watched dir by hand. That is the watch working: same name and bytes is Unchanged and the source is deleted (`add.rs:251`). `get` refuses a watched output dir instead (G3).
- Excluded: shell completions, `doctor`. Not asked for.
- Excluded: secure erase (parent doc).

## Proposed Solution

### Overview

- Names: a file is stored as its file name; a directory argument as `<dirname>/<path under it>`.
- Locks: `$XDG_RUNTIME_DIR/lokr/locks/<sha256 hex of the archive identity>`, passed into the engine; nothing beside the archive but the archive.
- New verbs: `lokr ls`, `lokr get`, `lokr daemon install|uninstall|status`.
- Checkout: one per archive, reused; `checkin` takes an id or an archive path.
- Status: watcher state from the worker, not a startup snapshot.
- Output: house error display, local time, canonical paths, `--format yaml|json` on `ls` and `status`.
- Tests: `tests/journeys.rs`, user stories on small files, in `otto ci`.

### Data Model

**Entry names (G1).**

| Argument | Entry name |
|---|---|
| file `~/Downloads/IMG_0006.jpg` | `IMG_0006.jpg` |
| directory `~/Pictures/trip` | `trip/IMG_0001.jpg`, `trip/sub/x.jpg` |
| `.` in `~/Pictures/trip` | `trip/...` (the canonical directory's own name) |
| `docs/` (trailing slash) | same as `docs` |
| `../notes.txt` | `notes.txt` (the name comes from the canonical path, so `..` no longer needs refusing) |
| `/` | refused: no name |

- Still refused, unchanged: symlinks, FIFOs, sockets, devices, the archive itself, lokr temp files, anything under the runtime dir.

- One add, two sources with the same entry name: `NameClash`, naming both sources, nothing written, sources untouched (exists: `plan.rs:48-53, 256-282`).
- A file given both directly and through its directory (`docs/a.txt docs`): two names for one source, refused (`TwoNames`, exists).
- `AddPath.given` and `Rejection::GivenMismatch` are deleted; the name is derived from the canonical path.

**Cross-add clash (D1).**

- Same name, same bytes: Unchanged, source deleted (as today).
- Same name, different bytes: keep both. The incoming file is stored as `<stem>.lokr-<first 8 hex of sha256><.ext>` by the existing `collision.rs` rule (merge and checkin use it), and the output names it.
- `lokr add --replace` restores today's behavior: the incoming file replaces the entry. The watch never replaces: a re-downloaded `statement.pdf` with new bytes is kept as `statement.lokr-<8 hex>.pdf`, and the daemon log names it.
- A keep-both name that is itself taken by other bytes falls back to the full 64-hex hash (the existing `collision.rs` rule).
- Length: if `<stem>.lokr-<hex><.ext>` would exceed 255 bytes, the stem is cut at a UTF-8 boundary so the whole name is 255 bytes or fewer. The hex carries the identity, so cut names stay distinct. This is decided before publish; no unextractable entry is written.
- Plumbing (panel round 1): the engine add report carries, per source, the requested name, the stored name and the stored digest. Daemon source cleanup (`add.rs:83`, today matching `item.name` to the planned name) keys on the requested name and verifies the source against the stored digest. IPC and the watch report print the stored name.

**Lock path (G9).**

- `runtime_dir().join("locks").join(<64 hex>)` (`runtime_dir()` already ends in `lokr`, `runtime.rs:29`): sha256 of the archive identity (`identity.rs:9-25`, canonical parent + file name). Fixed length, so `ArchiveNameTooLong`, `lock_name_fits`, `lock_name_len` and `archive_of_lock` are deleted.
- Legacy sidecars in checkout settlement: `remove_if_settled` (`checkout/tree.rs:144-147`) treats any leftover file as unsettled. A checkout recovered from before the upgrade can hold `inner.7z.lokr-lock` from a nested checkout. `remove_orphan_lock` becomes `remove_legacy_sidecar`: an empty file ending `.lokr-lock` is unlinked during settlement. The nested-checkout regression test (`checkout/tests.rs:337-376`) keeps running against a hand-made legacy sidecar.
- The engine takes the lock dir as a parameter. lokr-core never reads `XDG_RUNTIME_DIR` (engine unit tests would write to the developer's real runtime dir).
- Temp `.lokr-tmp-<pid>` and delete-staging names stay beside the archive: rename is atomic only within one filesystem.

**Change detection (D2).**
- At open, record `(dev, ino, size, mtime)` from `fstat` on the opened fd.
- Before the rename, `stat` the archive path again. Any difference is `EngineError::ArchiveChanged`: the temp file is removed, nothing is published, no source is deleted.
- The unchanged-add path never publishes (`engine/add.rs:145-152`, `confirm_unchanged_durable`) yet still deletes sources. It runs the same check before returning, so sources are kept if the archive changed.
- A new archive publishes with `renameat2(RENAME_NOREPLACE)` (precedent `add/delete.rs:88`): if another writer created it first, the publish fails with `ArchiveChanged`.
- Boundary, stated in README: D2 catches a change it observes. Two writers in different lock domains (two users, two hosts on a share) can both pass the check before either renames; the later rename still wins. Shared archives are not a supported use case.

**Watch state (G4).** A shared `Arc<Mutex<WatchState>>` per watcher, written by the worker each tick. `pending` counts every candidate file not yet archived (`held` is a subset, `worker.rs:29`):
- `Watching { pending }`: key cached, nothing blocked.
- `WaitingForKey { pending }`: no key cached for the archive.
- `KeyError { pending, message }`: key resolution failed for another reason (`worker.rs:189,215`).
- `Inactive { reason }`: the watch never registered.
`WatcherInfo` carries it.

**Live checkout (G5).** A checkout is live when its manifest exists, it has not expired, it is not `WaitingForKey`, and it is not being settled. One lock order everywhere: the checkout's op lock, then the archive lock (settlement's existing order). Reuse: find a candidate without locks -> take its op lock -> take the archive lock -> re-check live -> extend expiry. If it is no longer live, create a new checkout while still holding the archive lock.

### API Design

```
lokr add [--replace] <ARCHIVE> <PATH|GLOB>...
lokr ls [--format yaml|json] <ARCHIVE>
lokr get [-o <DIR>] <ARCHIVE> <NAME>...
lokr checkout <ARCHIVE> [--for <DURATION>]
lokr checkin <ID|ARCHIVE>
lokr rm [--glob] <ARCHIVE> <NAME|PATTERN>...
lokr status [--format yaml|json]
lokr daemon install|uninstall|status
```

- `add`: after the counts line, one `  <entry name>` line per added or renamed entry (a renamed one as `  <name>  (kept both: <original> already held different bytes)`), capped at 64 KiB with `... and M more`, so the user always sees the names to use with `ls`, `get` and `rm`.
- `ls`: house format rule exactly: YAML on a tty, JSON when piped, `--format yaml|json` overrides, `ignore_case` (`second-brain/sb/src/cli/output.rs:17-24`; taste.md "yaml for humans, json when piped"). YAML: a list of `{name, kind, size}` with `size` humanized (1024 steps, `human_bytes` from second-brain `vault/src/rss.rs:34-48`) and dirs as `kind: dir`; an empty archive prints `entries: []`. JSON: the same fields with `size` in bytes. Reply capped at 64 KiB of names, with `more: M` when cut.
- `get`: operands are literal names with rm's selection (`remove.rs:81-143`: normalization, subtrees). Writes `<DIR>/<entry name>` (default DIR: cwd), files 0600, dirs 0700. The client resolves `-o` (or the cwd) to a canonical path. Every target is checked first: an existing target (file or a non-directory in the way of a parent), or a target whose parent directory equals a watch `path` (`get -o /out inbox/x.jpg` with `/out/inbox` watched is refused), is an error before anything is written. Writes keep `O_EXCL|O_NOFOLLOW` anchored to the output dir fd, as extract does, so a race after the check still cannot overwrite. A selected dir entry is created as an empty dir. Decodes only blocks holding a selected entry. No lock: it reads through an open fd, as checkout extract does.
- `checkout`: if a live checkout of the archive exists (not expired, not waiting for a key), returns it and extends its expiry to `max(current, now + for)`. The check runs under the archive lock.
- `checkin`: an argument that names an existing file is an archive; otherwise it is an id. An archive with zero or more than one live checkout is a named error.
- `status`: same format rule as `ls`. Each watcher has `state` (`watching` | `waiting for key` | `key error` | `inactive`), `pending: N`, and a `fix` line when one applies (`lokr unlock <archive>` for waiting, the message for key error, the reason for inactive). Expiry in local time.
- `daemon install`: renders the unit in code with `ExecStart` = the `lokr-daemon` beside the running `lokr` (`current_exe`), refuses a binary under `target/`, writes `$XDG_CONFIG_HOME/systemd/user/lokr-daemon.service`, `daemon-reload`, `enable --now`. Precedent: `second-brain/borg/src/service.rs:297-322`, `tatari-tv/slack-cli/src/command/scheduled/timer.rs:106-142`. `uninstall` disables, stops and removes it. `status` prints unit state and whether the socket answers. An unreachable user bus (ssh without a session, a sandbox) is its own named error, not a systemctl dump (`slack-cli/src/command/doctor.rs:125-137`). Re-running `install` is idempotent and overwrites a unit copied by hand from the old README. The static `systemd/lokr-daemon.service` is deleted.
- Errors (house): `fn main() -> ExitCode`, stderr `Error: {err:#}`, the full `{err:?}` to the log file (`tatari-tv/slack-cli/src/main.rs:170-181`). No daemon: `no lokr daemon at <socket>; run lokr daemon install, or systemctl --user start lokr-daemon`. No tty for a password: `no terminal to ask for the password of <archive>; run lokr unlock <archive> in a terminal, or pass --password-stdin`. `matches no entry` adds `did you mean <name>?`: an entry with the same file name first (finds old long names), then the closest by `strsim` (already in `Cargo.lock` via clap; a new direct dependency of lokr-daemon, no new crate).
- Time: rendered on the CLI in local time with `libc::localtime_r` (libc is already a direct dependency of lokr-core; new direct dependency of lokr, no new crate), format `2026-11-28 17:07 PST`.
- Paths: displayed via `archive_identity` (canonical, no `..`).
- `otto install`, in second-brain's order (`.otto.yml:278-301`): build release first; then, if `lokr-daemon` is active, stop it, install the binaries, and start it again from an `EXIT` trap set before the stop; then print `keys dropped: run lokr unlock <archive>`.
- The no-daemon message names `systemctl --user start lokr-daemon` from Phase 3 and adds `lokr daemon install` in Phase 7, when that command exists.

### Implementation Plan

#### Phase 1: Locks move to the runtime dir
**Model:** opus
- Engine takes a lock dir; `lock_path` becomes `<dir>/<sha256 hex of identity>`. Callers: `engine/add.rs:74`, `write.rs:154`, `remove.rs:49`, `merge.rs:87`, `write_back.rs:78`, `checkout.rs:212`. Daemon passes `<runtime>/lokr/locks` (0700, created by `prepare_runtime_dir`).
- Delete `ArchiveNameTooLong`, `lock_name_fits`, `lock_name_len`, `archive_of_lock`, `remove_orphan_lock`. `is_lokr_internal` keeps the legacy `.lokr-lock` suffix.
- D2 identity check before every publish.
- Update the sidecar-asserting tests (`tests/add.rs:59,131,513`, `engine/tests.rs:63,685`, `engine/remove/tests.rs:64,460`, `watch/tests.rs:277`, `checkout/tests.rs:186,219,261,337-376`, `plan.rs:453-456`, `tree.rs:229-250`, `lock.rs:80-104`).
- **Success criteria:**
  - `cargo test -p lokr --test add` passes `add_leaves_only_the_archive_in_its_dir`: after add, checkout+checkin, rm and merge, the archive dir lists exactly the archive.
  - `cargo test -p lokr-core` passes `a_250_byte_archive_name_publishes`, `publish_refuses_an_archive_replaced_under_it`, `unchanged_add_keeps_sources_when_the_archive_changed`, and `new_archive_publish_does_not_replace_one_created_meanwhile`.
  - `cargo test -p lokr-daemon` passes `settlement_unlinks_a_legacy_sidecar` (the nested-checkout case with a hand-made `inner.7z.lokr-lock`).

#### Phase 2: Entry names and cross-add clashes
**Model:** opus
- `plan.rs`: names from the canonical path per the table; `.` takes the directory's own name; `/` refused. Delete `AddPath.given` (`lokr-ipc`, `args.rs`) and `GivenMismatch`. Replace the tar-style tests (`plan.rs:362-371,487-494`).
- D1: engine add keeps both on same-name different-bytes via `collision.rs`; `--replace` flag (CLI, `Request::Add`) keeps today's replace. Output lists any renamed entry. Watch never replaces.
- Update every test that relied on tar-style names (panel round 1; `--replace` alone does not fix them):
  - `lifecycle.rs:169-184` replaces `corpus/sizes/4095.bin` by adding the nested file; under G1 that is a new entry `4095.bin`. It re-adds the directory root (`corpus`) with `--replace` so names match.
  - `stress.rs:224` replace step: same fix.
  - rm implicit-parent fixture (`remove.rs:248-259`) adds nested files one by one to build nested entries: it adds the parent directory instead.
  - Exact stdout assertions in `tests/add.rs` and the checkin concurrent-replacement setup: new names and the new name lines.
- **Success criteria:**
  - `cargo test -p lokr --test add` passes `absolute_file_is_stored_by_its_file_name`, `directory_keeps_its_own_name`, `same_name_from_two_dirs_in_one_add_is_refused`, `second_add_of_a_different_same_named_file_keeps_both` (sources of both deleted, both entries' bytes intact, output names the kept name), `keep_both_name_of_a_255_byte_file_fits_255_bytes`, and `replace_flag_replaces`.

#### Phase 3: Errors and output
**Model:** sonnet
- Both bins: `main -> ExitCode`, `Error: {err:#}` on stderr, `{err:?}` to the log.
- No-daemon (naming `systemctl --user start lokr-daemon` only; Phase 7 adds `lokr daemon install`), no-tty and did-you-mean messages per API Design. `CLAUDE.md` "Gotchas" ENXIO line reworded.
- Update `skeleton.rs:54`, which asserts the old `lokr-daemon is not running` message.
- Local time on the CLI; `archive_identity` for every displayed archive path.
- **Success criteria:**
  - `cargo test -p lokr --test errors` passes `no_error_prints_a_location_line` (no daemon, missing archive, wrong password, no match, live checkout; each stderr has no `Location:` and starts `Error: `), `no_tty_password_names_unlock_and_password_stdin` (child under `setsid`), `no_match_suggests_the_entry_with_that_file_name`.
  - `checkout` stderr shows the expiry with a local zone abbreviation and no `..` in the path (`cargo test -p lokr --test checkout checkout_prints_local_time_and_a_clean_path`, run with `TZ=America/Los_Angeles` pinned so the expected `PST` is fixed).

#### Phase 4: `lokr ls`
**Model:** sonnet
- `Request::List`, Debug arm, `OpResult::Listed { entries, more }`, server arm on the `remove()` key-resolution shape, no lock (read through an open fd).
- CLI table/JSON with the house format resolver; `status` gains `--format`.
- **Success criteria:**
  - `cargo test -p lokr --test ls` passes `ls_lists_names_sizes_and_dirs_without_writing_a_file` and `ls_of_5000_entries_stays_under_the_reply_cap_and_reports_more`.

#### Phase 5: `lokr get`
**Model:** opus
- Selective engine extract: decode only blocks holding a selected entry (`source.rs:282-297` drain); selection from `remove.rs` `Operands`, moved to a shared module.
- All targets checked before the first write; refuse an existing target and a watched `-o`.
- **Success criteria:**
  - `cargo test -p lokr --test get` passes `get_one_entry_decodes_only_its_block`, `get_refuses_an_existing_target_and_writes_nothing`, `get_into_a_watched_dir_is_refused` (including a target whose parent is a watched subdir of `-o`), `get_writes_mode_0600`, and `get_error_prints_no_location_line`.

#### Phase 6: Checkout reuse, checkin by archive, watch state
**Model:** opus
- `Checkouts::create` reuses a live checkout under the archive lock; `Request::Checkin` takes `id_or_archive`.
- Shared `WatchState`; `WatcherInfo` gains state and pending; CLI renders it.
- Update tests that assert the old behavior: `checkout/tests.rs:132-139` (two checkouts of one archive, two ids) becomes one id; `tests/checkout.rs:408` (shorter-deadline second checkout) becomes the extend-to-later rule.
- **Success criteria:**
  - `cargo test -p lokr --test checkout` passes `second_checkout_returns_the_same_dir`, `checkin_by_archive_path`, `checkin_by_archive_with_no_checkout_is_a_named_error`.
  - `cargo test -p lokr --test watch` passes `status_shows_waiting_for_key_with_pending_count`.

#### Phase 7: Daemon install
**Model:** sonnet
- `lokr daemon install|uninstall|status`; unit rendered in code behind a `UserManager` trait for tests (`slack-cli` `timer.rs:24-50`); delete `systemd/lokr-daemon.service` and `unit_file.rs`'s static check (replaced by a render test).
- `otto install` per API Design. README install steps collapse to `otto install` + `lokr daemon install`.
- **Success criteria:**
  - `cargo test -p lokr` passes `rendered_unit_execs_the_sibling_daemon` and `install_refuses_a_binary_under_target`.

#### Phase 8: Journey suite and docs
**Model:** opus
- `crates/lokr/tests/journeys.rs`, small files (KB to a few MB), in `otto ci`:
  1. Lock a photo folder from elsewhere -> `ls` shows `trip/...` -> add a new photo by absolute path -> `ls` shows its file name -> `get` it -> `rm` it.
  2. Edit a document: checkout -> edit -> second checkout reuses -> `checkin <archive>` -> `get` shows the edit.
  3. Download into a watched dir: `.part` written then renamed -> no key -> `status` shows waiting -> `unlock` -> archived, source gone, `ls` shows it.
  4. Restart: stop the daemon -> `ls` fails with the no-daemon message naming the fix -> start -> `ls` prompts once.
  5. Mistakes: wrong password, typo in `rm` (gets the hint), `get` onto an existing file.
- README, `plugin/skills/*`, `CLAUDE.md` updated: names, ls, get, checkout reuse, locks, install.
- **Success criteria:**
  - `cargo test -p lokr --test journeys` passes all five journeys.
  - Each journey fails with its feature reverted (recorded in the notes).

## Acceptance Criteria

- [ ] An archive dir holds only the archive after add, checkout, checkin, rm and merge.
  - Observed on main: (branch `lokr` at 89f467f, installed build) `lokr add box.7z $HOME/src/sub/x.jpg` then `ls -A` lists `box.7z` and `box.7z.lokr-lock`. Built by Phase 1.
- [ ] `lokr add box.7z <abs path>/x.jpg` stores `x.jpg`: `lokr ls box.7z` prints it, and `lokr get box.7z x.jpg` writes only `./x.jpg`.
  - Observed on main: `lokr ls box.7z` -> `error: unrecognized subcommand 'ls'`; a checkout shows `./tmp/lokr-ac-BJUA/home/src/sub/x.jpg`; `lokr get` -> `error: unrecognized subcommand 'get'`. Built by Phases 2, 4, 5.
- [ ] No lokr error prints a `Location:` line, and `matches no entry` suggests a name.
  - Observed on main: `lokr rm box.7z nope.jpg` prints `Error: nope.jpg matches no entry in /tmp/lokr-ac-BJUA/home/box.7z`, a blank line, `Location:`, `crates/lokr/src/client.rs:123:44`, exit 1. Built by Phase 3.
- [ ] `lokr status --format json` for a watcher with no key and one waiting file reports `"state": "waiting for key"` and `"pending": 1`.
  - Observed on main: watch on `$HOME/w`, no unlock, `z.jpg` written, 3 s later `lokr status` prints `/tmp/lokr-ac-BJUA/home/w -> /tmp/lokr-ac-BJUA/home/w/w.7z (active)`. Built by Phase 6.
- [ ] Adding `a/notes.txt` then `b/notes.txt` (different bytes) in two adds keeps both: entries `notes.txt` and `notes.lokr-<8 hex>.txt`, each with its own bytes.
  - Observed on main: (installed build, sandbox `/tmp/lokr-ac2-QeUC`) both adds print `added 1, replaced 0, unchanged 0`; a checkout holds `./a/notes.txt: first` and `./b/notes.txt: second` (tar-style names keep them apart today). Built by Phase 2.
- [ ] `otto ci` exits 0 and `cargo test -p lokr --test journeys` passes five journeys.
  - Observed on main: `cargo test -p lokr --test journeys` -> `error: no test target named 'journeys' in 'lokr' package`. Built by Phase 8.

## Resolved Decisions

- 2026-11-28, entry names are file names; directories keep their own name. Scott: "we should store relative to the files only not any path".
- 2026-11-28, locks move to the runtime dir. Scott: "amateur hour". The multi-user serialization loss is accepted (README threat model treats other local users as adversaries; shared archives are not a use case), with D2 turning a lost update into an error.
- 2026-11-28, cross-add clash keeps both, `--replace` opts back in. Decided by the author agent: with file-name entries the old replace rule silently drops a different file whose source is already deleted; keep-both reuses the merge/checkin rule.
- 2026-11-28, `.` takes the directory's own name; `docs/` equals `docs`; `/` is refused. Decided by the author agent: one rule, no rsync-style trailing-slash meaning ("names tell the truth").
- 2026-11-28, `get` writes 0600, never overwrites, refuses a watched output dir. Decided by the author agent: custody default, fail closed, and a watched dir would eat the output.
- 2026-11-28, checkout reuse extends expiry to the later of the two. Decided by the author agent: `--for` is the user's latest ask.
- 2026-11-28, `otto install` restarts an active daemon. Decided by the author agent on second-brain's pattern: a stale daemon behind a new client is worse than re-unlocking; the SIGTERM path already saves checkouts.
- 2026-11-28, local time via `libc::localtime_r`, not jiff/chrono. Decided by the author agent: libc is already in the tree; chrono is not in `Cargo.lock`, jiff only transitively.

- 2026-11-28 (panel round 1), D2 is change detection, not serialization. Both seats: two writers in different lock domains can both pass a pre-rename stat. D2 covers the unchanged-add path and publishes a new archive with `RENAME_NOREPLACE`; README states the boundary.
- 2026-11-28 (panel round 1), `ls` and `status` follow the house format rule exactly: YAML on a tty, JSON when piped. The draft cited second-brain for a tty table, which that code does not do (`output.rs:17-24`).
- 2026-11-28 (panel round 1), one lock order: checkout op lock, then archive lock. Staff Engineer: reuse under the archive lock alone could return a checkout being settled, and adding the op lock under the archive lock would invert settlement's order.
- 2026-11-28 (panel round 1), legacy `.lokr-lock` sidecars are unlinked during checkout settlement (`remove_legacy_sidecar`). Both seats: settlement otherwise never completes for a checkout recovered from before the upgrade.
- 2026-11-28 (panel round 1), not adopted: network-share archives, a `get` preflight TOCTOU item (covered by `O_EXCL` at write time), a `PROTOCOL_VERSION` bump (nothing released), and narrowing `daemon uninstall|status`. Each is settled above or out of scope.

## Alternatives Considered

### Alternative 1: Keep tar-style names, teach `rm`/`get` to match by file name
- **Pros:** no change to add.
- **Cons:** archives still carry machine paths; 7-Zip extracts into `home/<user>/...`; the watch and add keep disagreeing.
- **Why not chosen:** Scott's rule.

### Alternative 2: Lock by `flock` on the archive file itself
- **Pros:** no extra file anywhere.
- **Cons:** every publish renames a new inode over the archive, so a lock on the old inode protects nothing.
- **Why not chosen:** does not serialize writers.

### Alternative 3: Replace on cross-add clash (today's rule)
- **Pros:** no renamed entries.
- **Cons:** silent loss of a different file under file-name entries.
- **Why not chosen:** fail closed.

### Alternative 4: Auto-fork the daemon from the CLI (loopr)
- **Pros:** zero setup.
- **Cons:** fights systemd ownership; a forked daemon outlives no session cleanly and has no `TimeoutStopSec`.
- **Why not chosen:** systemd owns the daemon; the CLI names the fix instead.

## Technical Considerations

### Dependencies

- No new crates. New direct dependencies on crates already in `Cargo.lock`: `strsim` (lokr-daemon), `libc` (lokr), `humantime` moves from dev to normal in lokr.

### Blast Radius

- This repo only. Branch `lokr` is unmerged; this work lands on it.
- Operator steps after release: `otto install`, `lokr daemon install`, `lokr unlock` for each archive, delete old `.lokr-lock` sidecars, a `/cli-shakedown`.

### Performance

- `get` decodes only the blocks it needs; a photo beside a large video in the same batch still decodes that block.
- `ls` reads only the header.
- Journey tests use small files; `otto ci` grows by seconds, recorded in the notes.

### Security

- `get` puts plaintext on disk by explicit request, 0600, never over an existing file.
- Lock dir is 0700 under the per-user runtime dir.
- D2 turns an observed cross-user write race into an error; a race it does not observe still loses an update (README states it).
- Error text and logs never carry a password; `password_never_logged` extends to `ls` and `get`.

### Testing Strategy

- Journeys are the bar; every phase adds named tests that are broken once on purpose.
- No long runs: journeys use small files; `otto stress` is untouched and on demand.

### Rollout Plan

- Phases 1-8 one commit each on `lokr`, implementation audit, then release via `bump`, then the operator steps.

## Risks and Mitigations

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Two daemons (two users) write one archive | Low | High | D2 refuses a publish or source delete after an observed change; the unobserved case is a stated boundary |
| A renamed keep-both entry surprises the user | Med | Low | Output names it; `--replace` opts out |
| `get` overwrites a user file | Low | High | All targets checked first; never overwrite |
| `daemon install` writes a bad unit and the daemon stays down | Low | Med | Render before stop; render test; refuse `target/` binaries |
| Restart on install drops keys | High | Low | `otto install` prints the unlock reminder |

## Open Questions

None.

## References

- Parent designs: `docs/plan/2026-11-27-lokr.md`, `docs/plan/2026-11-27-lokr-rm.md`.
- House patterns: `second-brain/sb/src/cli/output.rs`, `second-brain/borg/src/service.rs`, `second-brain/.otto.yml`, `tatari-tv/slack-cli/src/main.rs`, `tatari-tv/slack-cli/src/command/scheduled/timer.rs`, `aka/src/bin/aka.rs`.
