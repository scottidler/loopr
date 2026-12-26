use std::time::Duration;

use super::Shutdown;

const SOON: Duration = Duration::from_secs(5);

/// Nobody waits when the signal comes, as during a model call.
#[tokio::test]
async fn a_request_before_the_wait_is_heard() {
    let shutdown = Shutdown::default();
    assert!(!shutdown.requested());
    shutdown.clone().request();
    assert!(shutdown.requested());
    tokio::time::timeout(SOON, shutdown.wait()).await.expect("heard");
}

#[tokio::test]
async fn only_a_request_ends_the_wait() {
    let shutdown = Shutdown::default();
    let waiting = shutdown.wait();
    tokio::pin!(waiting);
    let early = tokio::time::timeout(Duration::from_millis(20), &mut waiting).await;
    assert!(early.is_err(), "nobody asked for a shutdown");
    shutdown.request();
    tokio::time::timeout(SOON, waiting).await.expect("heard");
}
