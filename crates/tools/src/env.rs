//! Subprocess environment scrubbing (D12).
//!
//! The daemon process inherits whatever the operator has in the shell's
//! environment at fork time: `ANTHROPIC_API_KEY`, Slack tokens, AWS
//! credentials, GitHub PATs. Without scrubbing, every `cargo build` / `npm
//! install` / agent-generated bash command reads those keys directly from
//! `std::env`. That is an exfiltration channel a hostile LLM output can
//! trigger with one `env > /tmp/dump` call.
//!
//! The design's posture (Architect R1 flip from allowlist to denylist, R2
//! prefix/suffix expansion, R3 `_PASS` removal for false-positives): strip
//! every env var whose name starts with a known-provider prefix OR ends
//! with a known-secret-shape suffix. Everything else passes through so
//! `cargo`/`rustup`/`git`/`npm` can find their config (`SSH_AUTH_SOCK`,
//! `XDG_*`, `RUSTUP_HOME`, `CARGO_HOME`, etc.).
//!
//! The match is strict prefix/suffix — NOT substring — so `SSH_AUTH_SOCK`
//! passes (ends `_SOCK`, not `_AUTH`) and `MULTIPASS_*` / `BYPASS_*` /
//! `CLI_PASS_ARGS` pass (no `_PASSWORD` suffix). `SLACK_BOT_TOKEN` is
//! stripped (ends `_TOKEN`).
//!
//! Denylists are never complete. A new provider's unanticipated env shape
//! can leak; defense-in-depth is that the daemon's env shouldn't hold
//! arbitrary-provider secrets anyway. The one name that loopr does know, the
//! configured variable of the API key, is added with `register_secret`.

use std::collections::BTreeSet;
use std::sync::{PoisonError, RwLock};

/// Provider-prefix denylist. Match is `var.starts_with("X_")` with the
/// underscore included — not a bare-prefix substring — so `LOOPRA_FOO`
/// does not match `LOOPR_`.
const DENY_PREFIXES: &[&str] = &[
    "LOOPR_",
    "ANTHROPIC_",
    "AWS_",
    "GITHUB_",
    "GOOGLE_",
    "GCP_",
    "AZURE_",
    "OPENAI_",
    "GEMINI_",
];

/// Secret-shape suffix denylist. Match is `var.ends_with("_X")` with the
/// leading underscore included so `FOOAUTH` does not match `_AUTH`.
const DENY_SUFFIXES: &[&str] = &["_API_KEY", "_SECRET", "_TOKEN", "_PASSWORD", "_CREDENTIALS", "_AUTH"];

/// Names that `register_secret` added to the denylist.
static REGISTERED: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

/// Keep the variable `name` from every subprocess started from now on, whatever
/// its name looks like. For the variable that the configuration names as the
/// one with the API key.
pub fn register_secret(name: &str) {
    let mut names = REGISTERED.write().unwrap_or_else(PoisonError::into_inner);
    names.insert(name.to_string());
}

/// True when a subprocess must not get the variable `var_name`.
fn is_denied(var_name: &str) -> bool {
    DENY_PREFIXES.iter().any(|p| var_name.starts_with(p))
        || DENY_SUFFIXES.iter().any(|s| var_name.ends_with(s))
        || REGISTERED
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(var_name)
}

/// A command that `scrubbed` can strip.
pub trait Subprocess {
    fn std_mut(&mut self) -> &mut std::process::Command;
}

impl Subprocess for std::process::Command {
    fn std_mut(&mut self) -> &mut std::process::Command {
        self
    }
}

impl Subprocess for tokio::process::Command {
    fn std_mut(&mut self) -> &mut std::process::Command {
        self.as_std_mut()
    }
}

/// `cmd` without the denied variables of this process. Every subprocess goes
/// through here: `git` too, because it runs the target's hooks, and what a hook
/// prints ends up in errors, in the trace and in prompts.
///
/// The child inherits the parent's full env by default; we can't mutate
/// the parent. Instead we explicitly `env_remove` every matching var on
/// the Command. `Command::env_remove` overrides the inheritance — the
/// child spawns without that var regardless of what the parent has.
///
/// `LaneRouter::spawn` applies this AFTER bwrap-wrapping: bwrap inherits the
/// scrubbed env, and its inner `sh -c` gets the scrubbed view.
pub fn scrubbed<C: Subprocess>(mut cmd: C) -> C {
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(is_denied) {
            cmd.std_mut().env_remove(&name);
        }
    }
    cmd
}

#[cfg(test)]
mod tests;
