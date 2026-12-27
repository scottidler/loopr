//! What a test asks before it uses a jail. Without one the test fails, because a test
//! that was skipped looks like one that has passed.

use std::io::Write;
use std::process::Stdio;
use std::sync::OnceLock;

use crate::env::scrubbed;

/// Set to `1`, it lets the tests pass on a host without a jail, untested.
pub const WITHOUT_JAIL: &str = "LOOPR_TESTS_WITHOUT_JAIL";

/// For the start of a test that needs a jail. `false` when there is none and a person has
/// said that this is fine: the test returns then, and stderr has its name.
///
/// # Panics
///
/// When there is no jail, and nobody has said so.
pub fn required_by_a_test() -> bool {
    static WORKS: OnceLock<Result<(), String>> = OnceLock::new();
    let opted_out = std::env::var(WITHOUT_JAIL).is_ok_and(|value| value == "1");
    match decide(WORKS.get_or_init(probe), opted_out) {
        Ok(runs) => {
            if !runs {
                let thread = std::thread::current();
                let test = thread.name().unwrap_or("a test");
                // Not `eprintln`, which nobody sees when the test passes.
                let _ = writeln!(
                    std::io::stderr(),
                    "NOT TESTED: {test} ({WITHOUT_JAIL}=1, and no jail works here)"
                );
            }
            runs
        }
        Err(why) => panic!("{why}"),
    }
}

fn decide(works: &Result<(), String>, opted_out: bool) -> Result<bool, String> {
    match works {
        Ok(()) => Ok(true),
        Err(_) if opted_out => Ok(false),
        Err(why) => Err(format!(
            "this test needs a jail, and `bwrap` (0.11 or newer) could not make one: {why}\n\
             On a machine that cannot have one, {WITHOUT_JAIL}=1 leaves these tests out"
        )),
    }
}

/// With an overlay, which the lanes do not need.
fn probe() -> Result<(), String> {
    let mut cmd = scrubbed(std::process::Command::new("bwrap"));
    cmd.args(["--unshare-all", "--die-with-parent", "--ro-bind", "/", "/"]);
    cmd.args(["--overlay-src", "/usr", "--tmp-overlay", "/usr", "--", "true"]);
    let run = cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    match run.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&run.stderr).trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jail_that_does_not_work_is_a_failure_unless_a_person_says_otherwise() {
        let broken = Err("No permissions to create a new namespace".to_string());
        assert_eq!(decide(&broken, true), Ok(false));
        let why = decide(&broken, false).unwrap_err();
        assert!(why.contains("new namespace") && why.contains("LOOPR_TESTS_WITHOUT_JAIL=1"));
        // It is an excuse, and no switch: with a jail the test runs.
        assert_eq!([true, false].map(|said| decide(&Ok(()), said)), [Ok(true), Ok(true)]);
    }
}
