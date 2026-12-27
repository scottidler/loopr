//! The only way out of the jail of Codex: `CONNECT` to the allowed hosts, over a
//! unix socket. The jail has no network of its own.

use std::fs::File;
use std::io::{Error, Result};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{debug, info};

use super::login::Login;

pub(super) const SOCKET: &str = "proxy.sock";

const MAX_HEAD_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// It and its connections end when this is dropped.
#[derive(Debug)]
pub(super) struct Proxy(JoinHandle<()>);

impl Proxy {
    /// Listen in `folder`. `allowed` has `host:port`.
    pub(super) fn listen(folder: &Path, allowed: Vec<String>, login: Arc<Login>) -> Result<Self> {
        // The full path can be too long for a socket.
        let opened = File::open(folder)?;
        let listener = UnixListener::bind(format!("/proc/self/fd/{}/{SOCKET}", opened.as_raw_fd()))?;
        let allowed: Arc<[String]> = allowed.into();
        Ok(Self(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                while connections.try_join_next().is_some() {}
                let (allowed, login) = (Arc::clone(&allowed), Arc::clone(&login));
                connections.spawn(async move {
                    if let Err(e) = serve(client, &allowed, &login).await {
                        debug!(error = %e, "codex proxy: a connection ended");
                    }
                });
            }
        })))
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn serve(mut client: UnixStream, allowed: &[String], login: &Login) -> Result<()> {
    let (head, early) = read_head(&mut client).await?;
    let mut words = head.split_ascii_whitespace();
    let (method, host) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    if method != "CONNECT" || !allowed.iter().any(|a| a == host) {
        // Whatever runs in the jail chose this name.
        info!(host = login.hide(host), "codex proxy: refused");
        return client
            .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n")
            .await;
    }
    let connected = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(host)).await;
    let mut server = match connected.unwrap_or_else(|_| Err(Error::other("no answer in time"))) {
        Ok(server) => server,
        Err(e) => {
            info!(host, error = %e, "codex proxy: the host cannot be reached");
            return client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
                .await;
        }
    };
    debug!(host, "codex proxy: connected");
    client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
    server.write_all(&early).await?;
    copy_bidirectional(&mut client, &mut server).await?;
    Ok(())
}

/// The head of the request, and what came behind it already.
async fn read_head(client: &mut UnixStream) -> Result<(String, Vec<u8>)> {
    let mut read = Vec::new();
    loop {
        if let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            let early = read.split_off(end + 4);
            return Ok((String::from_utf8_lossy(&read).into_owned(), early));
        }
        if read.len() > MAX_HEAD_BYTES || client.read_buf(&mut read).await? == 0 {
            return Err(Error::other("no request"));
        }
    }
}

#[cfg(test)]
mod tests;
