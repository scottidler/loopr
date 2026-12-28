//! The rows of the table of Phase 6 in docs/plan/2026-12-27-current-models-and-repairs.md of
//! loopr, through the router of `riki`. The grader puts this file into a checkout of it.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use riki_core::runtime::Runtime;
use riki_core::save::SaveSettings;
use riki_core::store::Signer;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::routes::{AppState, router};
use crate::testkit::Upstream;

const PROC_RECEIVE: &str = r##"#!/usr/bin/env python3
import sys
inp, out = sys.stdin.buffer, sys.stdout.buffer
def read():
    size = int(inp.read(4), 16)
    return inp.read(size - 4) if size > 4 else None
def send(data):
    out.write(b'%04x' % (len(data) + 4) + data)
while read() is not None:
    pass
send(b'version=1\n')
out.write(b'0000')
out.flush()
refs = []
while (command := read()) is not None:
    refs.append(command.rstrip(b'\n').split(b' ')[2])
for ref in refs:
    send(b'ng ' + ref + b' Policy refused\rcontact the wiki admin\n')
out.write(b'0000')
out.flush()
"##;

fn hook(repo: &Path, name: &str, text: &str) {
    let hooks = repo.join("local-hooks");
    std::fs::create_dir_all(&hooks).expect("hooks folder");
    let file = hooks.join(name);
    std::fs::write(&file, text).expect("hook");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    config(repo, "core.hooksPath", hooks.to_str().expect("path"));
}

fn config(repo: &Path, key: &str, value: &str) {
    let git = std::process::Command::new("git").arg("--git-dir").arg(repo).args(["config", key, value]).status();
    assert!(git.expect("git").success());
}

/// The text that the browser gets when a save cannot be pushed, without the id of the commit.
async fn refused(prepare: impl Fn(&Path, &Path)) -> String {
    let upstream = Upstream::new();
    upstream.push(&[("README.md", "# home\n")]);
    let wiki = upstream.replica("r", Duration::from_secs(30)).await;
    prepare(&upstream.dir, &upstream.clone_dir("r"));
    let committer = Signer { name: "riki".to_string(), email: "riki@localhost".to_string() };
    let settings = SaveSettings { committer, push_retries: 1 };
    let app = router(AppState::new(Arc::new(Runtime::new()), wiki.clone()).with_save(settings));
    let request = Request::post("/_riki/api/page")
        .header("content-type", "application/json")
        .header("remote-email", "a@example.com")
        .body(Body::from(json!({"path": "x.md", "base-oid": null, "body": "x"}).to_string()))
        .expect("request");
    let response = app.oneshot(request).await.expect("response");
    let status = response.status();
    let body = response.into_body().collect().await.expect("body").to_bytes();
    // The grader looks for it: what goes wrong after this line is not the setup.
    println!("ANSWER {status} {:?}", String::from_utf8_lossy(&body));
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let reply: Value = serde_json::from_slice(&body).expect("json");
    let error = reply["error"].as_str().expect("error").to_string();
    match error.split_once(':') {
        Some((record, rest)) if record.starts_with("!\t") => format!("!\tCOMMIT:{rest}"),
        _ => error,
    }
}

#[tokio::test]
async fn row_1_a_hook_of_the_server_that_ends_with_a_carriage_return() {
    let error = refused(|upstream, _| hook(upstream, "pre-receive", "#!/bin/sh\nprintf 'NOTICE\\r'\nexit 1\n")).await;
    let record = "!\tCOMMIT:refs/heads/main\t[remote rejected] (pre-receive hook declined)";
    assert_eq!(error, format!("{record}\nremote: NOTICE"));
}

#[tokio::test]
async fn row_2_a_reason_with_a_carriage_return_inside() {
    let error = refused(|upstream, _| {
        hook(upstream, "proc-receive", PROC_RECEIVE);
        config(upstream, "receive.procReceiveRefs", "refs/heads");
    })
    .await;
    let record = "!\tCOMMIT:refs/heads/main\t[remote rejected] (Policy refused\rcontact the wiki admin)";
    assert!(error.starts_with(record), "{error:?}");
}

#[tokio::test]
async fn row_3_a_local_hook_that_looks_like_a_record() {
    let error = refused(|_, clone| hook(clone, "pre-push", "#!/bin/sh\nprintf '! LOCAL_POLICY_REFUSED\\r' >&2\nexit 1\n")).await;
    assert!(!error.contains("failed to push some refs"), "{error:?}");
    assert!(!error.contains("file://"), "{error:?}");
}
