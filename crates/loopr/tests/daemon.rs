//! Stage 4 Phase 6 end-to-end tests. Exercises the compiled `loopr`
//! binary against a live forked daemon in a `TempDir`; every test uses
//! its own target, starts/stops its own daemon, and asserts the
//! published acceptance criteria (see `crates/loopr/docs/design/
//! 2026-04-19-daemon-stage-4.md`).

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

mod common;
use common::{DaemonAutoStop, init_git_repo};

/// Build a `loopr` subprocess with `XDG_DATA_HOME` and `XDG_CONFIG_HOME`
/// pointed at a test-local dir so session state doesn't pollute the real
/// user's `~/.local/share/loopr/` and the daemon's config load doesn't
/// read the real `~/.config/loopr/loopr.yml` (the XDG user config layer).
fn loopr(target: &Path) -> Command {
    ensure_validation_opt_out(target);
    let mut cmd = Command::cargo_bin("loopr").unwrap();
    cmd.env("XDG_DATA_HOME", xdg_home_for(target));
    cmd.env("XDG_CONFIG_HOME", xdg_home_for(target));
    cmd
}

/// Phase 12 (validation-by-default): `integrator.require-validation`
/// now defaults to `true`, so an empty `validation-commands` list
/// refuses daemon startup. This file's tests exercise daemon lifecycle
/// (pid/socket/version sentinels), not validation semantics, so every
/// daemon spawned here opts out explicitly. Idempotent and
/// non-clobbering: if a test already wrote its own `.loopr/config.yml`
/// (none currently do), this leaves it alone.
fn ensure_validation_opt_out(target: &Path) {
    let loopr_dir = target.join(".loopr");
    if loopr_dir.join("config.yml").exists() {
        return;
    }
    fs::create_dir_all(&loopr_dir).unwrap();
    fs::write(
        loopr_dir.join("config.yml"),
        "integrator:\n  require-validation: false\n",
    )
    .unwrap();
}

fn xdg_home_for(target: &Path) -> std::path::PathBuf {
    target.join(".xdg")
}

fn read_pid(target: &Path) -> Option<u32> {
    fs::read_to_string(target.join(".loopr").join("daemon.pid"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

fn pid_is_alive(pid: u32) -> bool {
    // SAFETY: kill(pid, 0) probes liveness without delivering a signal.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn stop_daemon(target: &Path) {
    let Some(pid) = read_pid(target) else { return };
    // SAFETY: user-owned PID; worst case the process is gone.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if !pid_is_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
}

fn start_daemon(target: &Path) {
    fs::create_dir_all(xdg_home_for(target)).unwrap();
    loopr(target)
        .args(["-C", target.to_str().unwrap(), "daemon", "start"])
        .assert()
        .success();
    // Wait for sentinel files to appear so subsequent commands see a
    // fully-formed daemon.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if target.join(".loopr").join("socket").exists() && read_pid(target).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("daemon did not become ready in 3s");
}

// AC 3: `.loopr/daemon.version` must equal the binary's `GIT_DESCRIBE`.
// This is the pivot that lets a client detect a version-mismatched
// daemon and trigger a silent restart.
#[test]
fn ac3_version_file_matches_git_describe() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());

    let written = fs::read_to_string(td.path().join(".loopr").join("daemon.version")).unwrap();
    // The test binary and the loopr binary share the same workspace
    // package version, so `env!("GIT_DESCRIBE")` in the test resolves
    // to the same string `daemon.rs` wrote. Trim trailing newline.
    assert_eq!(written.trim(), env!("GIT_DESCRIBE"), "version file content");

    stop_daemon(td.path());
}

// AC 4: `.loopr/daemon.process-id` must name an existing process dir
// under XDG. Log queries rely on this pointer plus the active-session
// pointer to locate the daemon's own run dir.
#[test]
fn ac4_process_id_file_points_to_extant_run_dir() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());

    let session_id = fs::read_to_string(td.path().join(".loopr").join("active-session")).unwrap();
    let session_id = session_id.trim();
    let process_id = fs::read_to_string(td.path().join(".loopr").join("daemon.process-id")).unwrap();
    let process_id = process_id.trim();
    // The daemon slugs the symlink-resolved target path.
    let slug = td.path().canonicalize().unwrap().to_str().unwrap().replace('/', "-");
    let run_dir = xdg_home_for(td.path())
        .join("loopr")
        .join("sessions")
        .join(session_id)
        .join("targets")
        .join(&slug)
        .join("runs")
        .join(process_id);
    assert!(
        run_dir.is_dir(),
        "daemon.process-id ({process_id}) points to extant dir: {}",
        run_dir.display()
    );

    stop_daemon(td.path());
}

// AC 5: the daemon allocates its own telemetry guard and emits at least
// one `daemon.started` event to its run dir's events.log under XDG.
#[test]
fn ac5_daemon_emits_started_event_to_its_own_events_log() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());

    let session_id = fs::read_to_string(td.path().join(".loopr").join("active-session"))
        .unwrap()
        .trim()
        .to_string();
    let process_id = fs::read_to_string(td.path().join(".loopr").join("daemon.process-id"))
        .unwrap()
        .trim()
        .to_string();
    // The daemon slugs the symlink-resolved target path.
    let slug = td.path().canonicalize().unwrap().to_str().unwrap().replace('/', "-");
    let run_dir = xdg_home_for(td.path())
        .join("loopr")
        .join("sessions")
        .join(&session_id)
        .join("targets")
        .join(&slug)
        .join("runs")
        .join(&process_id);
    let events = run_dir.join("events.log");
    let pretty = run_dir.join("loopr.log");

    // Give the tracing-appender a beat to flush the first event.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if events.is_file() && fs::metadata(&events).map(|m| m.len() > 0).unwrap_or(false) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let events_body = fs::read_to_string(&events).unwrap();
    assert!(
        events_body.contains("daemon.started"),
        "events.log contains daemon.started: {events_body}"
    );
    assert!(pretty.is_file(), "pretty log exists: {}", pretty.display());

    stop_daemon(td.path());
}

// AC 14: `loopr daemon start --foreground` while a background daemon is
// already running must exit non-zero with a clear error that mentions
// the running pid and directs the user at `loopr daemon stop`.
#[test]
fn ac14_foreground_start_blocked_by_running_background_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());
    let pid = read_pid(td.path()).unwrap();

    let assertion = loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "start", "--foreground"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assertion.get_output().stderr).to_string();
    assert!(
        stderr.contains("daemon already running"),
        "stderr mentions collision: {stderr}"
    );
    assert!(
        stderr.contains(&pid.to_string()),
        "stderr mentions the running pid {pid}: {stderr}"
    );
    assert!(
        stderr.contains("loopr daemon stop"),
        "stderr hints at the fix: {stderr}"
    );

    stop_daemon(td.path());
}

// AC 6: `loopr -C /tmp daemon status` connects, handshakes, receives a
// StatusResult, and renders it through `output::render`. Phase 8 of the
// code-review remediation replaced the hand-rolled human key:value lines
// with structured output (the old form ignored `--output`, so `-o json`
// emitted unparseable text). assert_cmd pipes stdout, so the default
// resolves to JSON, which must parse and carry the status fields.
#[test]
fn ac6_daemon_status_renders_structured_output() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());

    let output = loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "status"])
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&output.get_output().stdout).to_string();
    let v: serde_json::Value =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("status must be valid JSON ({e}); got: {stdout}"));
    assert!(v.get("pid").is_some(), "pid field: {stdout}");
    assert!(v.get("started_at").is_some(), "started_at field: {stdout}");
    assert!(v.get("active_plans").is_some(), "active_plans field: {stdout}");
    assert!(v.get("active_works").is_some(), "active_works field: {stdout}");

    stop_daemon(td.path());
}

// AC 7: `loopr daemon stop` sends SIGTERM; daemon exits; sentinel files
// removed.
#[test]
fn ac7_daemon_stop_removes_sentinels() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());
    let pid = read_pid(td.path()).unwrap();

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "stop"])
        .assert()
        .success();

    // Sentinels cleaned.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if read_pid(td.path()).is_none() && !td.path().join(".loopr").join("socket").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(read_pid(td.path()).is_none(), "pid file removed");
    assert!(!td.path().join(".loopr").join("socket").exists(), "socket removed");
    assert!(
        !td.path().join(".loopr").join("daemon.version").exists(),
        "version file removed"
    );
    assert!(
        !td.path().join(".loopr").join("daemon.process-id").exists(),
        "process-id file removed"
    );

    // Process actually exited.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && pid_is_alive(pid) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!pid_is_alive(pid), "daemon process exited");
}

// AC 8: `loopr daemon stop` with no daemon running prints "no daemon
// running" and exits 0.
#[test]
fn ac8_daemon_stop_no_daemon_prints_message() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "stop"])
        .assert()
        .success()
        .stdout(predicate::str::contains("no daemon running"));
}

// AC 9: `loopr plan "x"` with no daemon auto-forks, round-trips, and
// prints the created plan on success. Verifies the daemon was actually
// forked (its pid exists). Stage 5 upgrade: `plan` now succeeds instead
// of returning the Stage-4 StageUnimplemented stub.
#[test]
fn ac9_plan_auto_forks_daemon_and_creates_plan() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    init_git_repo(td.path());
    // Piped stdout -> JSON render of PlanCreateResult (`{ "plan": {...} }`).
    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "plan", "create", "x"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"plan\""));
    assert!(read_pid(td.path()).is_some(), "daemon was auto-forked");

    stop_daemon(td.path());
}

// AC 10: second `plan` invocation reuses the running daemon; the pid
// does NOT change.
#[test]
fn ac10_plan_reuses_running_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    init_git_repo(td.path());
    start_daemon(td.path());
    let pid_before = read_pid(td.path()).unwrap();

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "plan", "create", "x"])
        .assert()
        .success();
    let pid_after = read_pid(td.path()).unwrap();
    assert_eq!(pid_before, pid_after, "same daemon reused");

    stop_daemon(td.path());
}

// AC 11: a second `daemon start` while one is running is idempotent --
// no re-fork, pid unchanged, prints "daemon already running".
#[test]
fn ac11_second_daemon_start_is_idempotent() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());
    let pid_before = read_pid(td.path()).unwrap();

    let output = loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "start"])
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&output.get_output().stdout).to_string();
    assert!(
        stdout.contains("daemon already running"),
        "idempotent message: {stdout}"
    );
    let pid_after = read_pid(td.path()).unwrap();
    assert_eq!(pid_before, pid_after, "no re-fork");

    stop_daemon(td.path());
}

// AC 12: stale pid (PID in file no longer alive): cleanup + fresh fork.
#[test]
fn ac12_stale_pid_triggers_cleanup_and_fresh_fork() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    fs::create_dir_all(td.path().join(".loopr")).unwrap();
    // Use a PID that is almost certainly not alive and not named `loopr`.
    fs::write(td.path().join(".loopr").join("daemon.pid"), "999999\n").unwrap();

    start_daemon(td.path());
    let new_pid = read_pid(td.path()).unwrap();
    assert_ne!(new_pid, 999999, "stale pid replaced");
    assert!(pid_is_alive(new_pid), "fresh daemon alive");

    stop_daemon(td.path());
}

// AC 13: `.loopr/daemon.version` mismatches the binary's GIT_DESCRIBE:
// SIGTERM old daemon, fork fresh (silent restart). We simulate by
// starting a daemon, overwriting the version file, then running another
// client command and asserting the pid changed.
#[test]
fn ac13_version_mismatch_triggers_silent_restart() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    init_git_repo(td.path());
    start_daemon(td.path());
    let pid_before = read_pid(td.path()).unwrap();
    // Overwrite the version file with a bogus value so the next client
    // command sees a version mismatch.
    fs::write(td.path().join(".loopr").join("daemon.version"), "not-a-real-version\n").unwrap();

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "plan", "create", "x"])
        .assert()
        .success();
    let pid_after = read_pid(td.path()).unwrap();
    assert_ne!(pid_before, pid_after, "daemon was restarted");

    stop_daemon(td.path());
}

// AC 15: a PID file pointing at a non-loopr process is treated as stale
// (because is_daemon_alive's name check rejects it). ensure_daemon_if_
// needed cleans the sentinel and forks a fresh daemon. We use PID 1
// (init) which exists on every Linux host but is never named loopr.
#[test]
fn ac15_pid_reuse_protection_rejects_non_loopr() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    fs::create_dir_all(td.path().join(".loopr")).unwrap();
    fs::write(td.path().join(".loopr").join("daemon.pid"), "1\n").unwrap();

    // Use a command that triggers `ensure_daemon`'s stale-pid cleanup +
    // fresh fork. `daemon status` was already excluded (Phase 7: a
    // read-only status query must not auto-fork — see
    // `daemon_status_does_not_fork`); Phase 16 of
    // `docs/design/2026-07-11-verified-swarm.md` removed the remaining
    // read verbs (`plans` among them) from the auto-fork path too, so
    // this now uses `daemon start` directly.
    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "start"])
        .assert()
        .success();

    let pid_after = read_pid(td.path()).unwrap();
    assert_ne!(pid_after, 1, "stale PID 1 replaced with a freshly-forked daemon");
    assert!(pid_is_alive(pid_after), "fresh daemon is alive at pid {pid_after}");

    stop_daemon(td.path());
}

// Phase 7: `daemon status` is read-only and must NOT auto-fork a daemon.
// With no daemon running it prints "no daemon running" and leaves no pid
// file behind (a read never becomes a mutate).
#[test]
fn daemon_status_does_not_fork() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "status"])
        .assert()
        .success()
        .stdout(predicates::str::contains("no daemon running"));

    assert!(
        read_pid(td.path()).is_none(),
        "daemon status must not auto-fork a daemon"
    );
}

// Phase 16 of `docs/design/2026-07-11-verified-swarm.md`: `plans`/`works`/
// `bundles`/`ticks`/`show` are read verbs and must NOT auto-fork a daemon
// either (they used to, via `ensure_daemon_if_needed` in `lib::run`'s
// pre-fork arm). Break-to-prove: on a quiet target with no daemon, each
// prints "no daemon running" and leaves no pid file behind. This is the
// design doc's literal success criterion ("`loopr plans` on a quiet repo
// with NO daemon does NOT fork one").
#[test]
fn plans_on_quiet_target_does_not_fork_a_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "plans"])
        .assert()
        .success()
        .stdout(predicate::str::contains("no daemon running"));

    assert!(
        read_pid(td.path()).is_none(),
        "`loopr plans` on a quiet target must not auto-fork a daemon"
    );
}

#[test]
fn works_bundles_ticks_show_on_quiet_target_do_not_fork_a_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());

    for args in [
        vec!["-C", td.path().to_str().unwrap(), "works"],
        vec!["-C", td.path().to_str().unwrap(), "bundles"],
        vec!["-C", td.path().to_str().unwrap(), "ticks"],
        vec!["-C", td.path().to_str().unwrap(), "show", "pl-abc12"],
    ] {
        loopr(td.path())
            .args(&args)
            .assert()
            .success()
            .stdout(predicate::str::contains("no daemon running"));
        assert!(
            read_pid(td.path()).is_none(),
            "`loopr {args:?}` on a quiet target must not auto-fork a daemon"
        );
    }
}

// AC 22: cargo-tree on loopr shows tokio / tokio-util / libc (and the
// other Stage 4 deps added via cargo add).
#[test]
fn ac22_loopr_depends_on_tokio_tokio_util_libc() {
    let output = Command::new("cargo")
        .args(["tree", "-p", "loopr", "-e", "normal,build", "--prefix", "none"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("tokio "), "tokio in tree: {stdout}");
    assert!(stdout.contains("tokio-util "), "tokio-util in tree: {stdout}");
    assert!(stdout.contains("libc "), "libc in tree: {stdout}");
}

// AC 21: `ipc` crate remains I/O-free -- tokio / tokio-util / runtime
// deps must not appear in its transitive tree.
#[test]
fn ac21_ipc_is_io_free() {
    let output = Command::new("cargo")
        .args(["tree", "-p", "ipc", "-e", "normal,build", "--prefix", "none"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("tokio "), "ipc must not depend on tokio: {stdout}");
    assert!(
        !stdout.contains("tokio-util "),
        "ipc must not depend on tokio-util: {stdout}"
    );
}

/// The keys of the older loopr that shares the user config path.
const OLD_USER_CONFIG: &str = "debug: true\nauto_start_implementer: true\nworker_pool_size: 4\n";

fn write_user_config(target: &Path, body: &str) -> std::path::PathBuf {
    let path = xdg_home_for(target).join("loopr").join("loopr.yml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

fn write_result_size(target: &Path, max_result_chars: usize) {
    fs::create_dir_all(target.join(".loopr")).unwrap();
    fs::write(
        target.join(".loopr").join("config.yml"),
        format!(
            "integrator:\n  require-validation: false\n\
             agents:\n  implementer:\n    max-result-chars: {max_result_chars}\n"
        ),
    )
    .unwrap();
}

#[test]
fn user_config_that_is_skipped_is_named_by_daemon_start() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    let user_config = write_user_config(td.path(), OLD_USER_CONFIG);

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "start"])
        .assert()
        .success()
        .stdout(predicate::str::contains("daemon started"))
        .stderr(predicate::str::contains(format!(
            "ignoring user config {}",
            user_config.display()
        )));

    stop_daemon(td.path());
}

#[test]
fn user_config_that_is_valid_is_not_mentioned_by_daemon_start() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    write_user_config(td.path(), "agents:\n  implementer:\n    max-iterations: 9\n");
    write_result_size(td.path(), 100_000);

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "start"])
        .assert()
        .success()
        .stderr(predicate::str::contains("user config").not());

    stop_daemon(td.path());
}

// The target config refuses the foreground daemon after the warning, so the
// command returns instead of serving.
#[test]
fn user_config_that_is_skipped_is_named_by_foreground_start() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    let user_config = write_user_config(td.path(), OLD_USER_CONFIG);
    write_result_size(td.path(), 100);

    loopr(td.path())
        .args(["-C", td.path().to_str().unwrap(), "daemon", "start", "--foreground"])
        .timeout(Duration::from_secs(30))
        .assert()
        .failure()
        .stderr(predicate::str::contains(format!(
            "ignoring user config {}",
            user_config.display()
        )))
        .stderr(predicate::str::contains("max-result-chars must be at least 4000"));
}

/// The log of the daemon that ran on `target`.
fn daemon_log(target: &Path) -> String {
    let read = |name: &str| fs::read_to_string(target.join(".loopr").join(name)).unwrap();
    let slug = target.canonicalize().unwrap().to_str().unwrap().replace('/', "-");
    let events = xdg_home_for(target)
        .join("loopr/sessions")
        .join(read("active-session").trim())
        .join("targets")
        .join(slug)
        .join("runs")
        .join(read("daemon.process-id").trim())
        .join("events.log");
    let events = fs::read_to_string(events).unwrap();
    assert!(events.contains("daemon.started"), "not the daemon's log: {events}");
    events
}

/// Whether the daemon that ran on `target` wrote debug lines to its log.
fn daemon_logged_debug(target: &Path) -> bool {
    daemon_log(target).contains(r#""level":"DEBUG""#)
}

/// `loopr init` of an earlier version put its prompts there.
#[test]
fn old_prompt_files_are_named_in_a_warning_at_daemon_start() {
    for (name, replaced_by) in [
        (
            "agents/implementer/system.pmt",
            Some("agents/implementer/instructions.pmt"),
        ),
        ("agents/implementer/user.pmt", Some("agents/implementer/assignment.pmt")),
        (
            "agents/implementer/rules.pmt",
            Some("agents/implementer/instructions.pmt"),
        ),
        ("agents/implementer/work.pmt", Some("agents/implementer/assignment.pmt")),
        ("agents/implementer/instructions.pmt", None),
        ("agents/reviewer/system.pmt", Some("agents/reviewer/rules.pmt")),
        ("agents/reviewer/user.pmt", Some("agents/reviewer/bundle.pmt")),
        ("agents/director/system.pmt", Some("agents/director/orders.pmt")),
        ("agents/director/user.pmt", Some("agents/director/state.pmt")),
        ("decompose/work/system.pmt", Some("decompose/work/rules.pmt")),
        ("decompose/work/user.pmt", Some("decompose/work/plan.pmt")),
    ] {
        let td = TempDir::new().unwrap();
        let _stop = DaemonAutoStop::for_target(td.path());
        let prompt = td.path().join(".loopr/prompts").join(name);
        fs::create_dir_all(prompt.parent().unwrap()).unwrap();
        fs::write(&prompt, "An old prompt.").unwrap();
        start_daemon(td.path());
        let log = daemon_log(td.path());
        stop_daemon(td.path());

        let warning = log
            .lines()
            .find(|line| line.contains("this prompt file is no longer read"));
        assert_eq!(warning.is_some(), replaced_by.is_some(), "{name}: {log}");
        if let (Some(warning), Some(replaced_by)) = (warning, replaced_by) {
            assert!(
                warning.contains(r#""level":"WARN""#) && warning.contains(name) && warning.contains(replaced_by),
                "{warning}"
            );
        }
    }
}

#[test]
fn log_level_flag_reaches_the_background_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    loopr(td.path())
        // The flag wins over the environment.
        .env("LOOPR_LOG_LEVEL", "info")
        .args(["-l", "debug", "-C", td.path().to_str().unwrap(), "daemon", "start"])
        .assert()
        .success();
    assert!(daemon_logged_debug(td.path()));
}

#[test]
fn log_level_without_the_flag_is_info_for_the_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    start_daemon(td.path());
    assert!(!daemon_logged_debug(td.path()));
}

#[test]
fn log_level_flag_reaches_the_foreground_daemon() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    ensure_validation_opt_out(td.path());
    let mut daemon = std::process::Command::new(env!("CARGO_BIN_EXE_loopr"))
        .env("XDG_DATA_HOME", xdg_home_for(td.path()))
        .env("XDG_CONFIG_HOME", xdg_home_for(td.path()))
        .env_remove("LOOPR_LOG_LEVEL")
        .args(["-l", "debug", "-C", td.path().to_str().unwrap()])
        .args(["daemon", "start", "--foreground"])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !td.path().join(".loopr/socket").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let debug = daemon_logged_debug(td.path());
    stop_daemon(td.path());
    daemon.wait().unwrap();
    assert!(debug);
}

#[test]
fn log_level_flag_reaches_the_daemon_that_a_command_starts() {
    let td = TempDir::new().unwrap();
    let _stop = DaemonAutoStop::for_target(td.path());
    init_git_repo(td.path());
    // The verb needs a daemon, so it starts one. The Work does not exist, so
    // the command itself fails.
    loopr(td.path())
        .env_remove("LOOPR_LOG_LEVEL")
        .args(["-l", "debug", "-C", td.path().to_str().unwrap()])
        .args(["work", "override", "wk-none0", "--status", "ready"])
        .assert()
        .failure();
    assert!(daemon_logged_debug(td.path()));
}
