#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

#[test]
fn every_cause_keeps_its_stored_form() {
    let text = |s: &str| s.to_string();
    let causes = [
        (FailureCause::ChangesRequested, json!("changes-requested")),
        (FailureCause::Rejected, json!("rejected")),
        (FailureCause::ReviewerGaveUp, json!("reviewer-gave-up")),
        (
            FailureCause::IntegrationFailed {
                kind: Some(text("dirty-working-tree")),
                validated: Some(false),
            },
            json!({"integration-failed": {"kind": "dirty-working-tree", "validated": false}}),
        ),
        (FailureCause::AskedForHelp, json!("asked-for-help")),
        (
            FailureCause::RoundsUsedUp { limit: 20 },
            json!({"rounds-used-up": {"limit": 20}}),
        ),
        (FailureCause::NoToolUsed, json!("no-tool-used")),
        (
            FailureCause::ActionRepeated { tool: text("bash") },
            json!({"action-repeated": {"tool": "bash"}}),
        ),
        (
            FailureCause::RepliesCutOff { limit: text("output") },
            json!({"replies-cut-off": {"limit": "output"}}),
        ),
        (
            FailureCause::ToolsFailed { tool: text("read") },
            json!({"tools-failed": {"tool": "read"}}),
        ),
        (FailureCause::ModelRefused, json!("model-refused")),
        (FailureCause::NothingToPropose, json!("nothing-to-propose")),
        (FailureCause::OutOfScope, json!("out-of-scope")),
        (FailureCause::CostCap, json!("cost-cap")),
        (FailureCause::LlmError, json!("llm-error")),
        (FailureCause::GitError, json!("git-error")),
        (
            FailureCause::environment("cargo test"),
            json!({"environment": {"check": "cargo test"}}),
        ),
        (FailureCause::Crashed, json!("crashed")),
        (FailureCause::Interrupted, json!("interrupted")),
        (FailureCause::OperatorAbort, json!("operator-abort")),
        (FailureCause::DependencyGaveUp, json!("dependency-gave-up")),
    ];
    for (cause, stored) in causes {
        assert_eq!(serde_json::to_value(&cause).unwrap(), stored);
        assert_eq!(serde_json::from_value::<FailureCause>(stored.clone()).unwrap(), cause);
        let name = stored.as_str().map(str::to_string);
        let name = name.unwrap_or_else(|| stored.as_object().unwrap().keys().next().unwrap().clone());
        assert_eq!(cause.to_string(), name);
        let of_an_attempt = !["operator-abort", "dependency-gave-up"].contains(&name.as_str());
        assert_eq!(cause.is_failed_attempt(), of_an_attempt, "{name}");
    }
    assert!(serde_json::from_value::<FailureCause>(json!("bad-luck")).is_err());
}
