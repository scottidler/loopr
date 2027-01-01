//! An order without a limit, whose daemon goes away.

#![allow(clippy::unwrap_used)]

use ipc::{DaemonResponse, MethodName};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;

/// A daemon that was killed writes no answer, and the command has no limit that would end it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_order_without_a_limit_ends_with_the_daemon() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join(".loopr")).unwrap();
    let listener = UnixListener::bind(sentinel::socket_path(dir.path())).unwrap();
    let dies = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let hello = json!({ "protocol_version": ipc::PROTOCOL_VERSION, "daemon_version": "" });
        let answer = serde_json::to_string(&DaemonResponse::ok(1, hello)).unwrap();
        stream.write_all(format!("{answer}\n").as_bytes()).await.unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        line
    });
    let target = dir.path().to_path_buf();
    let asked = tokio::task::spawn_blocking(move || {
        let words = WaitingWords {
            notice: String::new(),
            interrupted: String::new(),
            no_answer: "Ask again".to_string(),
        };
        ipc_call_that_waits::<_, Value>(&target, MethodName::PlanAmend, &json!({}), &words)
    });
    let asked = tokio::time::timeout(Duration::from_secs(5), asked).await;
    let refused = asked
        .expect("it ends with the daemon")
        .unwrap()
        .unwrap_err()
        .to_string();
    assert_eq!(refused, "ipc client error: daemon closed connection. Ask again");
    assert!(dies.await.unwrap().contains("plan.amend"));
}
