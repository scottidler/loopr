//! A jail that goes on between two questions, for a program that keeps a
//! conversation. What it prints is read line by line and never written to a file.

use std::fs::File;
use std::io::{Error, Result, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::pipe::Receiver;
use tokio::process::{Child, ChildStdin};
use tracing::{debug, instrument};

use super::Jail;

/// A program that never ends its line must not fill the memory.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

/// A file that only this jail sees. It is in memory and never on the disk, not in an
/// argument and not in a variable.
#[derive(Clone, Copy)]
pub struct SecretFile<'a> {
    pub inside: &'a str,
    pub content: &'a [u8],
}

/// A running script. It and everything that it started end when this is dropped.
#[derive(Debug)]
pub struct Session {
    _jail: Child,
    questions: ChildStdin,
    output: BufReader<Receiver>,
    /// The start of a line that has not ended yet. Here, because `line` can be
    /// dropped while it waits.
    line: Vec<u8>,
}

impl Jail {
    /// Start the bash script `script` with `args`. It reads what [`Session::ask`] sends
    /// with `read -r -d ''`.
    #[instrument(name = "jail.start", level = "debug", skip_all, err)]
    pub fn start(&self, script: &str, args: &[&str], secret: SecretFile<'_>) -> Result<Session> {
        let in_memory = in_memory(secret.content)?;
        let fd = in_memory.as_raw_fd();

        let mut cmd = self.command();
        cmd.args(["--perms", "0600", "--ro-bind-data", &fd.to_string(), secret.inside]);
        cmd.args(["--", "bash", "-c", script, "bash"]).args(args);
        let (output, printed) = std::io::pipe()?;
        cmd.stdin(Stdio::piped())
            .stdout(printed.try_clone()?)
            .stderr(printed)
            .kill_on_drop(true);
        #[cfg(unix)]
        // SAFETY: both calls are async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                // Only this child gets the file with the secret.
                if libc::setsid() == -1 || libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut jail = cmd.spawn()?;
        debug!(child_pid = ?jail.id(), "jail: started");
        let questions = jail.stdin.take().ok_or_else(|| Error::other("stdin not piped"))?;
        Ok(Session {
            _jail: jail,
            questions,
            output: BufReader::new(Receiver::from_owned_fd(OwnedFd::from(output))?),
            line: Vec::new(),
        })
    }
}

/// A file without a name, at its start. A pipe would hold only so much before somebody
/// reads it, and nobody does before the jail runs.
fn in_memory(content: &[u8]) -> Result<File> {
    // SAFETY: the name is a string that ends with 0, and the new descriptor has no other
    // owner.
    let mut file = unsafe {
        match libc::memfd_create(c"secret".as_ptr(), libc::MFD_CLOEXEC) {
            -1 => return Err(Error::last_os_error()),
            fd => File::from_raw_fd(fd),
        }
    };
    file.write_all(content)?;
    file.rewind()?;
    Ok(file)
}

impl Session {
    pub async fn ask(&mut self, texts: &[&str]) -> Result<()> {
        for text in texts {
            // The script reads up to the next one.
            self.questions.write_all(text.replace('\0', "").as_bytes()).await?;
            self.questions.write_all(b"\0").await?;
        }
        self.questions.flush().await
    }

    /// The next line of stdout or stderr. `None` when the script has ended. Nothing is
    /// lost when this is dropped while it waits.
    pub async fn line(&mut self) -> Result<Option<String>> {
        let room = (MAX_LINE_BYTES - self.line.len()) as u64;
        let read = (&mut self.output).take(room).read_until(b'\n', &mut self.line).await?;
        if self.line.len() >= MAX_LINE_BYTES {
            return Err(Error::other("it printed a line that has no end"));
        }
        if read == 0 && self.line.is_empty() {
            return Ok(None);
        }
        let line = std::mem::take(&mut self.line);
        Ok(Some(String::from_utf8_lossy(&line).trim_end().to_string()))
    }
}
