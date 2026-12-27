//! The tools of an Implementer whose model is paid: the real ones, with every
//! command in the jail of the checks and every path inside the repository. The
//! model could otherwise read the evidence that the test is made of. It is not
//! in `tests/`, because the check that a test can fail breaks no file there.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::{DispatchError, RealTools, ToolExecutor};
use llm::Usage;
use serde_json::Value;
use tools::{BashDenylist, LaneRouter, SandboxMode, ToolError};

use crate::jail::Jail;
use crate::paid::{Call, Calls};

/// Characters of a result in the log of the test.
const SHOWN_CHARS: usize = 6000;

/// Keeps every tool call among the replies of the model.
pub struct Kept<T> {
    pub inner: T,
    pub calls: Calls,
}

impl<T: ToolExecutor> ToolExecutor for Kept<T> {
    async fn execute(&self, tool: &str, input: &Value, working_dir: &Path) -> Result<String, DispatchError> {
        let result = self.inner.execute(tool, input, working_dir).await;
        let shown = |text: &str| {
            let left_out = text.chars().count().saturating_sub(SHOWN_CHARS);
            let end: String = text.chars().skip(left_out).collect();
            match left_out {
                0 => end,
                _ => format!("[{left_out} characters left out]{end}"),
            }
        };
        self.calls.lock().unwrap().push(Call {
            what: "tool",
            request: String::new(),
            reply: match &result {
                Ok(output) => Ok(format!("[{tool}] {}", shown(output))),
                Err(error) => Err(format!("[{tool}] {}", shown(&error.to_string()))),
            },
            usage: Usage::default(),
            cost: 0,
        });
        result
    }
}

pub struct JailedTools {
    jail: Jail,
    commands: RealTools,
    files: RealTools,
    /// `bwrap` under a name that the lanes take for a build. Without it, every
    /// command in the jail has the short time limit.
    build: PathBuf,
}

impl JailedTools {
    /// `output` gets the output that is too long to keep. It has to outlive the
    /// tools.
    pub fn new(jail: Jail, output: &Path) -> Self {
        let tools = |sandbox| {
            let router = Arc::new(LaneRouter::new(sandbox).unwrap());
            let denylist = Arc::new(BashDenylist::with_base());
            RealTools::new(router, sandbox, denylist, Vec::new(), Some(output.to_path_buf()))
        };
        let build = output.join("cargo-jail");
        std::os::unix::fs::symlink("/usr/bin/bwrap", &build).unwrap();
        Self {
            jail,
            commands: tools(SandboxMode::Off),
            files: tools(SandboxMode::Required),
            build,
        }
    }

    fn in_the_jail(&self, working_dir: &Path, command: &str) -> String {
        let quoted = format!("'{}'", command.replace('\'', r"'\''"));
        let jailed = self.jail.wrap(working_dir, &format!("/bin/sh -c {quoted}"));
        match command.contains("cargo") {
            true => jailed.replacen("/usr/bin/bwrap", &self.build.to_string_lossy(), 1),
            false => jailed,
        }
    }
}

impl ToolExecutor for JailedTools {
    async fn execute(&self, tool: &str, input: &Value, working_dir: &Path) -> Result<String, DispatchError> {
        let Some(command) = input["command"].as_str().filter(|_| tool == "bash") else {
            return self.files.execute(tool, input, working_dir).await;
        };
        // The jail hides what the list is there to catch, so look at it bare.
        if let Err(denied) = BashDenylist::with_base().check(command) {
            let reason = denied.reason.clone();
            return Err(DispatchError::Tool(ToolError::BashDenied { reason }.to_string()));
        }
        let mut input = input.clone();
        input["command"] = self.in_the_jail(working_dir, command).into();
        self.commands.execute(tool, &input, working_dir).await
    }
}
