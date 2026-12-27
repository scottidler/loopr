#![allow(clippy::unwrap_used)]

use super::shows_failure;
use crate::check::CheckOutcome;

fn printed(output: &str) -> CheckOutcome {
    CheckOutcome {
        command: "t".to_string(),
        exit_code: 1,
        combined_output: output.to_string(),
        persisted_output_path: None,
        duration_ms: 1,
        environment_error: None,
        overruled: None,
    }
}

fn shown(output: &str, test: &str) -> bool {
    shows_failure(&printed(output), test)
}

#[test]
fn the_failure_line_of_each_runner_is_read() {
    for (output, test) in [
        ("test walker::tests::hidden ... FAILED", "hidden"),
        ("test walker::tests::hidden ... FAILED", "walker::tests::hidden"),
        ("test hidden ... FAILED", "src/walker.rs::tests::hidden"),
        ("test hidden - should panic ... FAILED", "hidden"),
        ("test tests::hidden::case_1_dot ... FAILED", "hidden"),
        ("        FAIL [   0.005s] (1/9) x walker::tests::hidden", "hidden"),
        (
            "FAILED tests/test_walk.py::test_hidden - AssertionError: assert 1",
            "test_hidden",
        ),
        (
            "FAILED tests/test_walk.py::TestWalk::test_hidden[a b] - assert",
            "tests/test_walk.py::TestWalk::test_hidden",
        ),
        (
            "tests/test_walk.py::test_hidden FAILED                [ 50%]",
            "test_hidden",
        ),
        ("ERROR tests/test_walk.py::test_hidden - ValueError", "test_hidden"),
        (
            "FAIL: test_hidden (test_walk.TestWalk.test_hidden)",
            "test_walk.TestWalk.test_hidden",
        ),
        ("ERROR: test_hidden (test_walk.TestWalk)", "test_hidden"),
        ("--- FAIL: TestHidden (0.00s)", "TestHidden"),
        ("    --- FAIL: TestHidden/dot_file (0.00s)", "TestHidden/dot_file"),
        ("    ✕ skips hidden files (5 ms)", "skips hidden files"),
        ("  ● walk › skips hidden files", "walk › skips hidden files"),
        ("   × walk > skips hidden files 5ms", "skips hidden files"),
        (" FAIL  src/walk.test.ts > walk > skips a > b", "walk > skips a > b"),
        ("✖ skips hidden files (1.2ms)", "skips hidden files"),
        ("not ok 3 - skips hidden files", "skips hidden files"),
        ("(fail) walk > skips hidden files [0.12ms]", "skips hidden files"),
        ("  1) skips hidden files", "skips hidden files"),
        ("\u{1b}[31mtest hidden ... \u{1b}[1;31mFAILED\u{1b}[0m", "hidden"),
    ] {
        assert!(shown(output, test), "{test} in {output}");
    }
}

#[test]
fn a_line_about_something_else_is_no_failure_of_the_test() {
    for (output, test) in [
        ("test tests::hidden ... ok", "hidden"),
        ("test tests::hidden_too ... FAILED", "hidden"),
        ("test tests::not_hidden ... FAILED", "hidden"),
        ("test hidden::other ... FAILED", "hidden"),
        ("error[E0425]: cannot find function `hidden` in this scope", "hidden"),
        ("error: test failed, to rerun pass `--test hidden`", "hidden"),
        (
            "failures:\n    tests::hidden\n\ntest result: FAILED. 1 passed",
            "hidden",
        ),
        ("ERROR tests/test_walk.py - ImportError", "test_walk"),
        ("FAILED tests/test_walk.py::test_other", "test_walk"),
        ("test reads_FAILED ... ok", "reads_FAILED"),
        ("  ✓ marks FAILED rows (2 ms)", "marks FAILED rows"),
        ("  ✕ adds two numbers (2 ms)", "adds"),
        ("  ✕ never adds", "adds"),
        ("test hidden ... FAILED", ""),
        ("✕ ", ""),
    ] {
        assert!(!shown(output, test), "{test} in {output}");
    }
}

#[test]
fn a_cut_output_is_read_in_full() {
    let dir = tempfile::TempDir::new().unwrap();
    let full = dir.path().join("full.log");
    std::fs::write(&full, "test hidden ... FAILED\n").unwrap();
    let mut check = printed("... [truncated 9 bytes]");
    check.persisted_output_path = Some(full.clone());
    assert!(shows_failure(&check, "hidden"));

    std::fs::remove_file(full).unwrap();
    assert!(!shows_failure(&check, "hidden"));
    check.combined_output = "test hidden ... FAILED".to_string();
    assert!(shows_failure(&check, "hidden"));
}
