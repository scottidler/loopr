//! IPC transport: `tokio`-based Unix socket accept loop on the daemon side
//! and a short-lived `IpcClient` on the client side. Consumes `ipc` crate
//! types via `LinesCodec`. Does not know about fork, pid files, or process
//! lifetime -- that's `daemon`'s job.
//!
//! Submodules: `server` (accept loop + per-connection handler), `client`
//! (`IpcClient` + handshake), `handler` (exhaustive `ipc::Method` dispatch).

pub(crate) mod client;
pub(crate) mod handler;
pub(crate) mod server;

use std::path::Path;
use std::pin::pin;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

pub use client::IpcClient;

use crate::config::{Config, TransportSection};
use crate::daemon::sentinel;
use crate::error::LooprError;

/// Client-side IPC timeouts. Production builds these from
/// `TransportSection` via `From`, so the operator-facing knob in
/// `.loopr/config.yml` is the single source of truth for the numbers.
/// `Default` is provided as a convenience that routes through
/// `TransportSection::default()` — same numbers, no duplicate constants.
#[derive(Debug, Clone, Copy)]
pub struct ClientTimeouts {
    /// Wall-clock cap on `request_impl` (send + response loop).
    pub request: Duration,
    /// Ceiling on the socket-wait poll in `connect_or_wait_with_timeouts`
    /// before giving up on a not-yet-bound daemon. Defaults to the daemon
    /// startup budget (was a hard 3s that failed connects against a daemon
    /// still running a slow crash-recovery reconcile).
    pub connect_wait: Duration,
}

impl From<&TransportSection> for ClientTimeouts {
    fn from(t: &TransportSection) -> Self {
        Self {
            request: Duration::from_secs(t.client_request_secs),
            connect_wait: Duration::from_secs(t.client_connect_secs),
        }
    }
}

impl Default for ClientTimeouts {
    fn default() -> Self {
        Self::from(&TransportSection::default())
    }
}

/// Server-side IPC timeouts. Production builds these from
/// `TransportSection` via `From`. Held on `DaemonContext` so every
/// `handle_client` task reads the same budgets. `Default` routes through
/// `TransportSection::default()` so the numbers stay in one place.
#[derive(Debug, Clone, Copy)]
pub struct ServerTimeouts {
    /// Wall-clock cap on read silence inside `handle_client`. Reset only
    /// on real client traffic from `framed.next()`; broadcasts do not reset.
    /// The long-lived `events.subscribe` stream is EXEMPT from this budget
    /// (it never arms the idle `Sleep`); see `server::serve_event_stream`.
    pub idle: Duration,
    /// Wall-clock cap on each `framed.send(...).await` inside
    /// `handle_client` (response-write and event-broadcast-write).
    pub write: Duration,
    /// Cadence of keepalive frames on an `events.subscribe` stream. Phase
    /// 17 of `docs/design/2026-07-11-verified-swarm.md`. Held here (not a
    /// bare const) so tests can inject a short interval and drive several
    /// heartbeats without a multi-second wall-clock wait.
    pub heartbeat: Duration,
}

impl From<&TransportSection> for ServerTimeouts {
    fn from(t: &TransportSection) -> Self {
        Self {
            idle: Duration::from_secs(t.server_idle_secs),
            write: Duration::from_secs(t.server_write_secs),
            heartbeat: Duration::from_secs(t.server_heartbeat_secs),
        }
    }
}

impl Default for ServerTimeouts {
    fn default() -> Self {
        Self::from(&TransportSection::default())
    }
}

/// Polling cadence used by `connect_or_wait` while waiting for a freshly-
/// forked daemon to bind its socket. v4 value; matches `POLL_INTERVAL_MS`
/// in the Stage 4 design doc.
pub const POLL_INTERVAL_MS: u64 = 100;

/// Connect to the daemon at `<target>/.loopr/socket` using the
/// no-config-file defaults from `TransportSection::default()`. Short-
/// lived CLI invocations call this; commands that want operator-tunable
/// budgets call `connect_or_wait_with_timeouts` after loading `Config`.
pub async fn connect_or_wait(target: &Path) -> Result<IpcClient, LooprError> {
    connect_or_wait_with_timeouts(target, ClientTimeouts::from(&TransportSection::default())).await
}

/// Connect with explicit `ClientTimeouts`. Polls for the socket up to
/// `timeouts.connect_wait` at `POLL_INTERVAL_MS` cadence; by the time any
/// async code runs, `lib::run`'s pre-telemetry hoist has already
/// decided whether to fork a daemon, so this function only needs to
/// wait for the grandchild's `bind`. It never forks: that authority
/// lives in `daemon::ensure_daemon[_if_needed]`.
///
/// The wait defaults to the daemon startup budget (60s), not a hard 3s:
/// a daemon running a slow crash-recovery reconcile binds its socket only
/// after `build_context` returns, and a 3s client cap gave up first. While
/// waiting we poll the daemon's startup-error sentinel so a genuine boot
/// failure (gated corruption, config error) surfaces immediately with its
/// real reason instead of the client polling to the full deadline.
#[tracing::instrument(name = "client.connect_or_wait", level = "debug", skip_all, fields(target = %target.display()), err)]
pub async fn connect_or_wait_with_timeouts(target: &Path, timeouts: ClientTimeouts) -> Result<IpcClient, LooprError> {
    let socket = sentinel::socket_path(target);
    let deadline = Instant::now() + timeouts.connect_wait;
    loop {
        let err = match IpcClient::connect(&socket, timeouts).await {
            Ok(client) => return Ok(client),
            Err(e) => e,
        };
        // Fail fast (with the real reason) if the grandchild recorded a
        // fatal startup failure. `preflight_clean` removes any stale
        // sentinel before the fork, so a present one is from this boot.
        if let Some(reason) = sentinel::read_startup_error(target) {
            return Err(LooprError::DaemonStartup(format!("daemon failed to start: {reason}")));
        }
        if Instant::now() > deadline {
            // Carry the most recent connect failure into the timeout message
            // so the operator sees WHY (ENOENT vs ECONNREFUSED vs perms),
            // not just "socket never appeared".
            return Err(LooprError::DaemonStartup(format!(
                "socket never appeared at {} (last connect error: {err})",
                socket.display()
            )));
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
}

/// One-shot typed IPC call: build a current-thread runtime, connect (with
/// operator-tunable timeouts loaded from `Config`), handshake, send `method`
/// with `params`, and decode the success result as `R`. Collapses the ~7
/// hand-rolled runtime+connect+handshake+request+decode blocks that the CLI
/// verb bodies each carried.
///
/// Client timeouts honor `<target>/.loopr/config.yml`'s `transport:` section
/// (the `client-request-secs` knob, previously unreachable from the CLI).
/// A config that fails to load is **best-effort**: warn and fall back to
/// defaults rather than blocking a read verb on a malformed config — the
/// daemon's own startup is where a broken config is surfaced strictly.
pub fn ipc_call<P, R>(target: &Path, method: ipc::MethodName, params: &P) -> Result<R, LooprError>
where
    P: Serialize,
    R: DeserializeOwned,
{
    call(target, method, params, None)
}

/// The same for an order that can wait for something that the daemon does already, such as a
/// merge with its tests. A limit would report a failure while the order is still carried out,
/// so there is none for the answer. The connection and the handshake keep theirs.
pub fn ipc_call_that_waits<P, R>(
    target: &Path,
    method: ipc::MethodName,
    params: &P,
    words: &WaitingWords,
) -> Result<R, LooprError>
where
    P: Serialize,
    R: DeserializeOwned,
{
    call(target, method, params, Some(words))
}

/// What a person reads about an order without a limit.
#[derive(Debug, Clone)]
pub struct WaitingWords {
    /// On stderr, when the answer does not come at once.
    pub notice: String,
    /// After Ctrl-C.
    pub interrupted: String,
    /// Behind the error, when the connection ends without an answer.
    pub no_answer: String,
}

/// How long an answer counts as one that comes at once.
const AT_ONCE: Duration = Duration::from_secs(1);

impl WaitingWords {
    async fn until<T>(&self, answer: impl Future<Output = Result<T, LooprError>>) -> Result<T, LooprError> {
        let interrupt = async {
            if let Err(e) = tokio::signal::ctrl_c().await {
                tracing::warn!(error = %e, "ctrl-c cannot be heard; it ends the command without a word");
                std::future::pending::<()>().await;
            }
        };
        let (mut answer, mut interrupt) = (pin!(answer), pin!(interrupt));
        let mut notice = pin!(tokio::time::sleep(AT_ONCE));
        let mut is_told = false;
        loop {
            tokio::select! {
                biased;
                answer = &mut answer => {
                    return answer.map_err(|e| match e {
                        LooprError::ClientIo(why) => LooprError::ClientIo(format!("{why}. {}", self.no_answer)),
                        e => e,
                    });
                }
                () = &mut interrupt => return Err(LooprError::Interrupted(self.interrupted.clone())),
                () = &mut notice, if !is_told => {
                    eprintln!("{}", self.notice);
                    is_told = true;
                }
            }
        }
    }
}

fn call<P, R>(
    target: &Path,
    method: ipc::MethodName,
    params: &P,
    waiting: Option<&WaitingWords>,
) -> Result<R, LooprError>
where
    P: Serialize,
    R: DeserializeOwned,
{
    let timeouts = match Config::load(target) {
        Ok(cfg) => ClientTimeouts::from(&cfg.transport),
        Err(e) => {
            tracing::warn!(error = %e, "config load failed; using default client timeouts");
            ClientTimeouts::default()
        }
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| LooprError::ClientIo(format!("runtime build: {e}")))?;
    rt.block_on(async {
        let mut client = connect_or_wait_with_timeouts(target, timeouts).await?;
        client.handshake(None).await?;
        let params_value = serde_json::to_value(params)
            .map_err(|e| LooprError::ClientIo(format!("serialize {method} params: {e}")))?;
        let (resp, _events) = match waiting {
            None => client.request(method, params_value).await?,
            Some(words) => words.until(client.request_without_limit(method, params_value)).await?,
        };
        if let Some(err) = resp.error {
            return Err(LooprError::Rpc(err));
        }
        let result_value = resp
            .result
            .ok_or_else(|| LooprError::ClientIo(format!("{method} response missing result")))?;
        serde_json::from_value(result_value).map_err(|e| LooprError::ClientIo(format!("decode {method}: {e}")))
    })
}

#[cfg(test)]
mod tests;
