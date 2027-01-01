//! Orders to a daemon in the test's own process, over its socket and through the command.

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

use ipc::{DaemonResponse, MethodName};
use llm::LlmClient;
use loopr::daemon::{DAEMON_VERSION, DaemonHandle};
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::Value;

use super::audited::{Daemon, wait_until};

pub async fn ask<M>(daemon: &Daemon<M>, method: MethodName, params: Value) -> DaemonResponse
where
    M: LlmClient + Send + Sync + 'static,
{
    let handle = DaemonHandle::from_context(&daemon.ctx);
    wait_until("the daemon answers", async || {
        tokio::net::UnixStream::connect(handle.socket_path()).await.is_ok()
    })
    .await;
    let mut client = IpcClient::connect(handle.socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();
    client.request(method, params).await.unwrap().0
}

/// `loopr -C <target> <args>` with a data dir of its own.
pub fn loopr(target: &Path, args: &[&str]) -> Output {
    command(target, args).output().unwrap()
}

/// The same, still to be started.
pub fn command(target: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_loopr"));
    let own = target.join(".loopr/xdg");
    command.env("XDG_DATA_HOME", &own).env("XDG_CONFIG_HOME", &own);
    command.arg("-C").arg(target).args(args);
    command
}

/// A process that the command takes for the daemon of `target`, because the one of the
/// test has none. It is not asked anything.
pub struct Sentinel(Child);

impl Sentinel {
    pub fn new(target: &Path) -> Self {
        // The process has the name of the link.
        let link = target.join(".loopr/loopr");
        std::os::unix::fs::symlink("/bin/sh", &link).unwrap();
        let mut waits = Command::new(&link);
        let child = waits.args(["-c", "read -r _"]).stdin(Stdio::piped()).spawn().unwrap();
        std::fs::write(target.join(".loopr/daemon.version"), DAEMON_VERSION).unwrap();
        std::fs::write(target.join(".loopr/daemon.pid"), child.id().to_string()).unwrap();
        Self(child)
    }
}

impl Drop for Sentinel {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}
