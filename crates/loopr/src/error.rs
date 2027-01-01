use std::path::{Path, PathBuf};

use thiserror::Error;
use worktree::RecordsPlace;

#[derive(Error, Debug)]
pub enum LooprError {
    #[error("target {} is a loopr source tree (sentinel found at {})", path.display(), sentinel.display())]
    SourceGuardTripped { path: PathBuf, sentinel: PathBuf },

    #[error("target {} does not exist", path.display())]
    TargetInvalid { path: PathBuf },

    #[error("target {} is a file, not a directory (try -C {} to use its parent)", path.display(), parent_hint(path))]
    TargetIsFile { path: PathBuf },

    #[error(
        "init refuses to re-root: the named target {} resolves to the enclosing git toplevel {}; \
         run init from the toplevel, or point -C directly at it",
        named.display(),
        resolved.display()
    )]
    InitTargetMismatch { named: PathBuf, resolved: PathBuf },

    #[error("log query failed: {0}")]
    LogsQuery(String),

    #[error("telemetry setup failed: {0}")]
    TelemetryInit(String),

    #[error("session resolution failed: {0}")]
    SessionResolve(String),

    #[error("ipc client error: {0}")]
    ClientIo(String),

    /// The operator has ended the command, and not what the daemon does for it.
    #[error("interrupted: {0}")]
    Interrupted(String),

    #[error("daemon startup failed: {0}")]
    DaemonStartup(String),

    #[error("daemon pid lock already held by another grandchild")]
    LockLost,

    #[error("handshake failed: {0}")]
    HandshakeFailed(String),

    #[error("daemon returned rpc error: {0}")]
    Rpc(#[from] ipc::RpcError),

    #[error("{}: {reason}", path.display())]
    Doc { path: PathBuf, reason: String },

    #[error("unknown id prefix in `{id}`; expected one of: pl-, wk-, bd-, tk-")]
    UnknownIdPrefix { id: String },

    #[error("the TUI is not built into this binary; install the `loopr-tui` crate or run `loopr <subcommand>`")]
    TuiNotInstalled,

    #[error(
        "daemon refused to start: {count} corrupt record(s) detected during sweep.\n  \
         Find:     loopr -C <target> logs tail  (it names the file and the line of each one)\n  \
         Repair:   copy .loopr/taskstore/, then correct or remove those lines, and start again\n  \
         Override: loopr -C <target> daemon start --accept-corruption  (starts without these records)"
    )]
    CorruptionGate { count: usize },

    #[error("{}", place.explain(target, "loopr does not start"))]
    RecordsInGit { target: PathBuf, place: RecordsPlace },
}

fn parent_hint(path: &Path) -> String {
    path.parent()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "/".to_string())
}
