//! Seam: decomposer -> store. The brief a decomposed Work carries must
//! survive a reopened store byte for byte.

use serde_json::json;
use tempfile::TempDir;

use decomposer::{DecomposerConfig, decompose};
use domain::Plan;
use llm::{ScriptedLlm, ToolCall};
use store::Store;

#[tokio::test]
async fn brief_survives_a_reopened_store_byte_for_byte() {
    let dir = TempDir::new().expect("tempdir");
    let content = "  ## File\n\n```python\nimport database\n```\nquote \" slash \\ tab\t\u{65e5}\r\n\n";
    let llm = ScriptedLlm::new();
    llm.queue_tool(Ok(ToolCall {
        tool_name: "submit_decomposition".to_string(),
        input: json!({
            "children": [{
                "title": "main.py",
                "content": content,
                "acceptance_criteria": ["assert it serves"],
                "files": ["main.py"]
            }]
        }),
    }));

    let store = Store::open(dir.path()).await.expect("open");
    let plan = Plan::new("goal".to_string());
    store.plans().create(plan.clone()).await.expect("create plan");
    let works = decompose(&plan, dir.path(), &llm, &DecomposerConfig::default())
        .await
        .expect("decompose")
        .works;
    let id = works[0].id.clone();
    store.works().create_many(works).await.expect("create works");
    store.close().await.expect("close");

    let reopened = Store::open(dir.path()).await.expect("reopen");
    let work = reopened.works().get(&id).await.expect("get");
    assert_eq!(work.brief.as_deref(), Some(content));
}
