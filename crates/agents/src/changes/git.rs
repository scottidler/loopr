//! How this crate's file tracking calls git: hooks off, so that a hook of the
//! target can neither refuse nor react, and pathspecs taken literally.

use std::io;
use std::path::Path;
use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub(crate) fn git(worktree: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(worktree)
        .args(["--literal-pathspecs", "-c", "core.hooksPath=/dev/null"])
        .env("LC_ALL", "C")
        // Reading must not rewrite the index beside a command of the agent.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// Run `cmd` with `input` on its stdin. Any exit code but 0 is an error.
pub(crate) async fn output(cmd: &mut Command, input: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut child = cmd.stdin(Stdio::piped()).spawn()?;
    let stdin = child.stdin.take();
    let feed = async move {
        if let Some(mut stdin) = stdin {
            // A git that stops reading reports why with its exit code.
            let _ = stdin.write_all(&input).await;
        }
    };
    let ((), done) = tokio::join!(feed, child.wait_with_output());
    let done = done?;
    if !done.status.success() {
        return Err(io::Error::other(format!(
            "{:?} failed ({}): {}",
            cmd.as_std(),
            done.status,
            String::from_utf8_lossy(&done.stderr).trim()
        )));
    }
    Ok(done.stdout)
}
