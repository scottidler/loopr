use ipc::{MAX_DOC_BYTES, PlanCreateDocParams, RpcError};

use super::plan_from;

const DOC: &str = "# A shop\r\n\r\n### Phase 1: Cart\r\n- Keep it\r\n- **Success criteria:** it is kept\r\n";

fn params(doc: &str) -> PlanCreateDocParams {
    PlanCreateDocParams {
        doc: doc.to_string(),
        repo: "acme/shop".to_string(),
    }
}

/// The items are numbered by line, so not a character may change.
#[test]
fn the_plan_keeps_the_text_as_it_is_and_what_was_read() {
    let plan = plan_from(params(DOC)).unwrap();
    assert_eq!(plan.goal, DOC);
    let doc = plan.doc.unwrap();
    assert_eq!((doc.title.as_str(), doc.repo.as_str()), ("A shop", "acme/shop"));
    assert_eq!(doc.phases[0].heading, "Phase 1: Cart");
}

#[test]
fn a_doc_is_checked_also_when_a_client_did_not() {
    let long = format!("{DOC}{}", " ".repeat(MAX_DOC_BYTES));
    for (doc, why) in [("# Notes\n", "no phase to build"), (long.as_str(), "at most")] {
        match plan_from(params(doc)) {
            Err(RpcError::InvalidParams(text)) => assert!(text.contains(why), "{text}"),
            other => panic!("{other:?}"),
        }
    }
}
