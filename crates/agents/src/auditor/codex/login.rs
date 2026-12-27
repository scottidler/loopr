//! The login that the jail of Codex gets.
//!
//! When Codex refreshes a login, the old refresh token is dead, and the new one is
//! only where Codex wrote it. So a copy that refreshed itself would log the user
//! out. This one cannot: it has no refresh token, and the proxy does not reach the
//! server for it. The user's own file is only read.

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

const TOKENS: [&str; 3] = ["access_token", "id_token", "refresh_token"];

/// Shorter parts of a token are no secret, and could be words of a report.
const SHORTEST_PART: usize = 12;

const RENEW: &str = "Run `codex login`, or any `codex exec` when the login has almost ended, outside of loopr";

/// Has no `Debug`, so that no log line can show it.
pub(super) struct Login {
    /// What the jail sees as `auth.json`.
    pub(super) file: Vec<u8>,
    hidden: Vec<String>,
}

impl Login {
    /// The login in `home`, when it lasts for `needed` from `now` on. The error is the
    /// reason, and never has a value of the file.
    pub(super) fn read(home: &Path, needed: Duration, now: DateTime<Utc>) -> Result<Self, String> {
        let path = home.join("auth.json");
        let shown = path.display();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("the login of codex, {shown}: {e}. Run `codex login`"))?;
        let login: Value =
            serde_json::from_str(&text).map_err(|_| format!("the login of codex, {shown}, cannot be read"))?;
        let tokens = &login["tokens"];
        let token = |name: &str| tokens[name].as_str().filter(|t| !t.is_empty());
        let (Some(access), Some(id)) = (token("access_token"), token("id_token")) else {
            return Err(format!(
                "{shown} has no ChatGPT login, which is the only kind that the audit can use. Run `codex login`"
            ));
        };
        let ends = expiry(access).ok_or_else(|| format!("{shown} does not say when its login ends. {RENEW}"))?;
        let left = ends - now.timestamp();
        if left < needed.as_secs() as i64 {
            return Err(format!(
                "the login of codex lasts {} more minutes, and an audit can need it for {}. {RENEW}",
                left.max(0) / 60,
                needed.as_secs().div_ceil(60)
            ));
        }

        let secrets = TOKENS.iter().filter_map(|name| token(name)).chain(
            [token("account_id"), login["OPENAI_API_KEY"].as_str()]
                .into_iter()
                .flatten(),
        );
        let parts = secrets.flat_map(|secret| secret.split('.'));
        let hidden = parts.filter(|part| part.len() > SHORTEST_PART);
        // Only these fields: another one could hold another secret.
        let file = json!({
            "auth_mode": login["auth_mode"],
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": id,
                "access_token": access,
                "refresh_token": "not-in-the-jail",
                "account_id": tokens["account_id"],
            },
            // Codex refreshes a login that is old by this date.
            "last_refresh": now.to_rfc3339_opts(SecondsFormat::Secs, true),
        });
        Ok(Self {
            file: file.to_string().into_bytes(),
            hidden: hidden.map(str::to_string).collect(),
        })
    }

    /// The JSON in `text` without the login, for everything that comes out of the jail as
    /// JSON. A text in JSON can write each character in another way, so the login is
    /// taken out of what was decoded. `None` when `text` is no JSON.
    pub(super) fn decode(&self, text: &str) -> Option<Value> {
        let mut value = serde_json::from_str(text).ok()?;
        self.hide_in(&mut value);
        Some(value)
    }

    fn hide_in(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.hide(text),
            Value::Array(values) => values.iter_mut().for_each(|value| self.hide_in(value)),
            Value::Object(fields) => {
                // An error about a report can quote the name of a field.
                for (name, mut value) in std::mem::take(fields) {
                    self.hide_in(&mut value);
                    fields.insert(self.hide(&name), value);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    /// `text` without the login, for what is no JSON.
    pub(super) fn hide(&self, text: &str) -> String {
        let hide = |text: String, secret: &String| text.replace(secret.as_str(), "[login]");
        self.hidden.iter().fold(text.to_string(), hide)
    }
}

/// When an access token ends, in seconds since 1970.
fn expiry(token: &str) -> Option<i64> {
    let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Value>(&claims).ok()?["exp"].as_i64()
}

#[cfg(test)]
mod tests;
