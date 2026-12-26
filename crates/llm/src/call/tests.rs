#![allow(clippy::unwrap_used)]

use super::*;

#[tokio::test]
async fn current_is_default_outside_any_scope() {
    let cc = CallContext::current();
    assert_eq!(cc.plan_id, None);
    assert_eq!(cc.work_id, None);
    assert_eq!(cc.role, None);
}

#[tokio::test]
async fn scope_installs_context_for_the_future() {
    let ctx = CallContext {
        plan_id: Some("p-1".to_string()),
        work_id: Some("wk-1".to_string()),
        role: Some("implementer".to_string()),
        ..CallContext::default()
    };
    let observed = CallContext::scope(ctx, async { CallContext::current() }).await;
    assert_eq!(observed.plan_id.as_deref(), Some("p-1"));
    assert_eq!(observed.work_id.as_deref(), Some("wk-1"));
    assert_eq!(observed.role.as_deref(), Some("implementer"));
    // The scope is gone once the future completes.
    assert_eq!(CallContext::current().plan_id, None);
}

#[tokio::test]
async fn nested_scope_shadows_outer() {
    let outer = CallContext {
        role: Some("director".to_string()),
        ..CallContext::default()
    };
    let inner = CallContext {
        role: Some("implementer".to_string()),
        ..CallContext::default()
    };
    let role = CallContext::scope(outer, async {
        CallContext::scope(inner, async { CallContext::current().role }).await
    })
    .await;
    assert_eq!(role.as_deref(), Some("implementer"));
}

#[tokio::test]
async fn iteration_set_inside_the_scope_is_seen_by_the_clone_outside() {
    let ctx = CallContext::default();
    let kept = ctx.clone();
    CallContext::scope(ctx, async { CallContext::begin_iteration(7) }).await;
    assert_eq!(kept.iteration.load(Ordering::Relaxed), 7);
    // Outside of a scope there is nothing to set, and nothing to leak into.
    CallContext::begin_iteration(9);
    assert_eq!(CallContext::current().iteration.load(Ordering::Relaxed), 0);
}

#[test]
fn conversation_is_shared_by_clones_and_new_in_a_new_context() {
    let messages = [Value::from("a"), Value::from("b")];
    let first_new = |ctx: &CallContext| {
        let mut at = None;
        ctx.conversation.write_new(&messages, |first_new| {
            at = Some(first_new);
            true
        });
        at.unwrap()
    };
    let attempt = CallContext::default();
    assert_eq!(first_new(&attempt), 0);
    assert_eq!(first_new(&attempt.clone()), 2);
    assert_eq!(first_new(&CallContext::default()), 0);
}
