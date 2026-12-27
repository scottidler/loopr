#![allow(clippy::unwrap_used)]

use tempfile::TempDir;
use tokio::net::TcpListener;

use super::*;
use crate::auditor::codex::tests::invented_login;

/// A server that sends back what it gets, and its address.
async fn echo() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut from, mut to) = client.split();
                tokio::io::copy(&mut from, &mut to).await
            });
        }
    });
    address
}

/// The answer to `request`, up to `expected` bytes.
async fn answer(folder: &Path, request: &str, expected: usize) -> String {
    let asking = async {
        let mut proxy = UnixStream::connect(folder.join(SOCKET)).await.unwrap();
        proxy.write_all(request.as_bytes()).await.unwrap();
        let mut read = vec![0; expected];
        let mut filled = 0;
        while filled < expected {
            match proxy.read(&mut read[filled..]).await.unwrap() {
                0 => break,
                n => filled += n,
            }
        }
        String::from_utf8_lossy(&read[..filled]).into_owned()
    };
    tokio::time::timeout(Duration::from_secs(20), asking).await.unwrap()
}

#[tokio::test]
async fn only_the_allowed_host_and_port_can_be_reached() {
    let dir = TempDir::new().unwrap();
    // Longer than a socket can be named.
    let folder = dir.path().join("a".repeat(100));
    std::fs::create_dir(&folder).unwrap();
    let (allowed, other) = (echo().await, echo().await);
    let login = invented_login(dir.path(), 9999);
    let proxy = Proxy::listen(&folder, vec![allowed.clone()], login).unwrap();
    let short = dir.path().join("s");
    std::os::unix::fs::symlink(&folder, &short).unwrap();

    let request = format!("CONNECT {allowed} HTTP/1.1\r\nHost: x\r\n\r\nhello");
    let expected = "HTTP/1.1 200 Connection established\r\n\r\nhello";
    assert_eq!(answer(&short, &request, expected.len()).await, expected);

    let port = allowed.rsplit(':').next().unwrap();
    for refused in [
        format!("CONNECT {other} HTTP/1.1"),
        format!("CONNECT localhost:{port} HTTP/1.1"),
        format!("CONNECT {allowed}0 HTTP/1.1"),
        "CONNECT auth.openai.com:443 HTTP/1.1".to_string(),
        format!("GET http://{allowed}/ HTTP/1.1"),
        format!("GET {allowed} HTTP/1.1"),
        String::new(),
    ] {
        let told = answer(&short, &format!("{refused}\r\n\r\n"), 1000).await;
        assert_eq!(told, "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n", "{refused}");
    }

    drop(proxy);
    let is_closed = async {
        while UnixStream::connect(short.join(SOCKET)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), is_closed).await.unwrap();
}
