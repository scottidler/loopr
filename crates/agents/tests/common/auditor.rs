//! Scripted reviewers of the final audit: the models of loopr, and a stand-in for the
//! program of Codex with an invented login. No test starts the real one.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use agents::auditor::{AuditConfig, CODEX};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use llm::{LlmClient, LlmError, Message, MessageContent, ToolCall, ToolSchema, Turn, Usage, asks};
use serde_json::{Value, json};
use tempfile::TempDir;

/// In the invented login, and nowhere else.
pub const SECRET: &str = "an invented signature that nobody may save";

/// The models of loopr. Each conversation runs one command and then sends its next
/// report.
#[derive(Clone, Default)]
pub struct Models {
    /// Words of the rules or the first message of a conversation, and the reports in it, one after
    /// the other. The last one is repeated. Without an entry, nothing is found.
    pub reports: Vec<(String, Vec<Value>)>,
    /// To every question about a finding.
    pub answers: Vec<Value>,
    pub usage: Usage,
    /// The number of the call that panics, from 1.
    pub panics_at: Option<usize>,
    pub calls: Arc<Mutex<usize>>,
}

impl Models {
    pub fn count(&self) -> usize {
        *self.calls.lock().unwrap()
    }

    fn called(&self) {
        let number = {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            *calls
        };
        assert_ne!(Some(number), self.panics_at, "the process dies here");
    }
}

fn first_message(messages: &[Message]) -> String {
    let texts = messages[0].content.iter().filter_map(|block| match block {
        MessageContent::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

impl LlmClient for Models {
    async fn converse(
        &self,
        system: &str,
        messages: &[Message],
        _: &[ToolSchema],
        _: Option<&str>,
    ) -> Result<(Turn, Usage), LlmError> {
        self.called();
        let replies = messages.len() / 2;
        let turn = if replies == 0 {
            asks([("bash", json!({ "version": "new", "command": "ls" }))])
        } else {
            let first = format!("{system}\n{}", first_message(messages));
            let reports = self.reports.iter().find(|(words, _)| first.contains(words));
            let report = reports.and_then(|(_, reports)| reports.get(replies - 1).or(reports.last()));
            asks([("report", report.cloned().unwrap_or_else(|| json!({ "findings": [] })))])
        };
        Ok((turn, self.usage.clone()))
    }

    async fn complete_with_tool(
        &self,
        _: &str,
        _: &str,
        tool: ToolSchema,
        _: Option<&str>,
    ) -> Result<(ToolCall, Usage), LlmError> {
        self.called();
        let call = ToolCall {
            tool_name: tool.name,
            input: json!({ "answers": self.answers }),
        };
        Ok((call, self.usage.clone()))
    }

    async fn complete_free(&self, _: &str, _: &[Message], _: Option<&str>) -> Result<(String, Usage), LlmError> {
        panic!("no reviewer asks for a text alone")
    }
}

/// The stand-in for Codex, in a folder of its own.
pub struct Codex(TempDir);

impl Codex {
    /// It answers `report` to the look at the branch, and `answers` to a question.
    pub fn new(report: &Value, answers: &Value) -> Self {
        let codex = Self(TempDir::new().unwrap());
        let ends = chrono::Utc::now().timestamp() + 99_999;
        let token = ["{}", &json!({ "exp": ends }).to_string(), SECRET];
        let token = token.map(|part| URL_SAFE_NO_PAD.encode(part)).join(".");
        let tokens =
            json!({ "id_token": token, "access_token": token, "refresh_token": "invented", "account_id": "a" });
        let login = json!({ "auth_mode": "chatgpt", "tokens": tokens });
        std::fs::write(codex.0.path().join("auth.json"), login.to_string()).unwrap();
        codex.says(report, answers);
        codex
    }

    pub fn says(&self, report: &Value, answers: &Value) {
        let said = |text: &Value| {
            let message =
                json!({ "type": "item.completed", "item": { "type": "agent_message", "text": text.to_string() } });
            message.to_string()
        };
        let [report, answers] = [report, answers].map(|text| said(text).replace('\'', r"'\''"));
        // The token of the login is in what it prints, as a careless command would do it.
        let program = format!(
            r#"#!/bin/bash
question=$(cat)
echo '{{"type":"thread.started","thread_id":"t1"}}'
echo '{{"type":"item.completed","item":{{"type":"command_execution","command":"ls","exit_code":0}}}}'
grep -o 'access_token.*' "$CODEX_HOME/auth.json"
if [[ $question == *"You audit the whole plan"* ]] || [ "$2" = resume ]; then
    printf '%s\n' '{report}'
else
    printf '%s\n' '{answers}'
fi
echo '{{"type":"turn.completed","usage":{{"input_tokens":90,"cached_input_tokens":80,"output_tokens":7}}}}'
"#
        );
        self.write(&program);
    }

    /// The `config.toml` of its user.
    pub fn settings(&self, text: &str) {
        std::fs::write(self.0.path().join("config.toml"), text).unwrap();
    }

    /// Any other program in its place.
    pub fn write(&self, program: &str) {
        let path = self.0.path().join("codex");
        std::fs::write(&path, program).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn config(&self) -> AuditConfig {
        let mut reviewers = AuditConfig::default().reviewers;
        reviewers.push(CODEX.to_string());
        AuditConfig {
            reviewers,
            codex_program: Some(self.0.path().join("codex")),
            codex_home: Some(self.0.path().to_path_buf()),
            ..AuditConfig::default()
        }
    }
}

/// The invented secret as it stands in the login.
pub fn encoded_secret() -> String {
    URL_SAFE_NO_PAD.encode(SECRET)
}

/// The whole text of a folder, for a look at what was saved.
pub fn everything_in(folder: &Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.push_str(&everything_in(&path));
        } else {
            all.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    all
}
