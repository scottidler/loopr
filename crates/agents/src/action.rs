//! `AgentAction`: what the Implementer can do. Five variants, on purpose:
//! v3/v4 had over 20, and most were dead code.
//!
//! The model asks for them as tools (`implementer/request.rs`). `dispatch.rs`
//! carries them out, the Lifeguard compares them, and the trace shows them, in
//! the JSON form that `serde(tag = "type")` gives.

use serde::{Deserialize, Serialize};

/// One step that the Implementer asks for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentAction {
    /// Invoke a work tool by name. The tool checks the shape of the
    /// input, and the model gets a mismatch back as the result.
    RunTool { tool: String, input: serde_json::Value },

    /// Commit the current work, restricted to the Work's `files` scope.
    /// The dispatcher stages only the in-scope dirty paths (`git add --
    /// <in-scope...>`, so newly created in-scope files are included) and
    /// then `git commit --only -- <in-scope...>`; out-of-scope and
    /// `.loopr/` paths are dropped, not committed. This is NOT `git add
    /// -A` — that scoped-staging behavior shipped and is what makes the
    /// propose-time scope gate enforceable.
    CommitChanges { message: String },

    /// Finalize the Bundle. The dispatcher records HEAD SHA,
    /// computes `loc_changed` against the worktree base, and
    /// persists the Bundle via `BundlesStore::create`. No
    /// description field - Bundle references Work for spec content.
    ProposeBundle { claims: Vec<String> },

    /// No-op completion: the Work needs no change at all. Refused when
    /// the worktree holds work (`dispatch::done_refusal`). Emits a Bundle with `noop_reason = Some(...)`
    /// so downstream can distinguish intentional noops from forced
    /// ones.
    Done { message: String },

    /// Escalate to a human. Ends the attempt with `Err(EscalationNeeded)`;
    /// its edits are kept by `finish_attempt`, like those of any attempt that
    /// ends without a Bundle.
    NeedHelp { reason: String },
}

impl AgentAction {
    /// Discriminator string for span fields and log lines. Mirrors the
    /// serde tag (`snake_case`) so an event field's `action_kind` value
    /// matches what appears on the wire.
    pub fn kind(&self) -> &'static str {
        match self {
            AgentAction::RunTool { .. } => "run_tool",
            AgentAction::CommitChanges { .. } => "commit_changes",
            AgentAction::ProposeBundle { .. } => "propose_bundle",
            AgentAction::Done { .. } => "done",
            AgentAction::NeedHelp { .. } => "need_help",
        }
    }
}
