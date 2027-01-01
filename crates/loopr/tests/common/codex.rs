//! A stand-in for the program of Codex, with an invented login. No test starts the real
//! one.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use loopr::config::Config;
use serde_json::json;
use tempfile::TempDir;

/// It ran a command and found nothing.
pub const CLEAN: &str = r#"
echo '{"type":"thread.started","thread_id":"t1"}'
echo '{"type":"item.completed","item":{"type":"command_execution","command":"ls","exit_code":0}}'
echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"findings\":[]}"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":5,"cached_input_tokens":1,"output_tokens":2}}'
"#;

/// The stand-in for Codex with its login, in a folder of its own.
pub struct Codex(TempDir);

impl Codex {
    pub fn new(stand_in: &str) -> Self {
        let codex = Self(TempDir::new().unwrap());
        codex.does(stand_in);
        let ends = chrono::Utc::now().timestamp() + 99_999;
        let token = ["{}", &json!({ "exp": ends }).to_string(), "an invented signature"];
        let token = token.map(|part| URL_SAFE_NO_PAD.encode(part)).join(".");
        let tokens =
            json!({ "id_token": token, "access_token": token, "refresh_token": "invented", "account_id": "a" });
        codex.write_login(&json!({ "auth_mode": "chatgpt", "tokens": tokens }).to_string());
        codex
    }

    pub fn program(&self) -> PathBuf {
        self.0.path().join("codex")
    }

    /// `$question` in the stand-in is what it was asked.
    pub fn does(&self, stand_in: &str) {
        std::fs::write(self.program(), format!("#!/bin/bash\nquestion=$(cat)\n{stand_in}")).unwrap();
        std::fs::set_permissions(self.program(), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn write_login(&self, login: &str) {
        std::fs::write(self.0.path().join("auth.json"), login).unwrap();
    }

    pub fn configure(&self, config: &mut Config) {
        config.audit.reviewers = vec!["claude-opus-5-6".to_string(), "codex".to_string()];
        config.audit.codex_program = Some(self.program());
        config.audit.codex_home = Some(self.0.path().to_path_buf());
    }
}
