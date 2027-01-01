use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::output::Format;

#[derive(Parser, Debug)]
#[command(
    name = "loopr",
    version = env!("GIT_DESCRIBE"),
    about = "Agent orchestrator; operates on a target repo via decompose/implement/integrate.",
    long_about = None,
)]
pub struct Cli {
    /// Change to <path> before doing anything (git-style).
    /// Falls back to $LOOPR_TARGET, then CWD.
    #[arg(short = 'C', long = "chdir", global = true, value_name = "PATH")]
    pub chdir: Option<PathBuf>,

    /// Set the tracing filter directive. Env: LOOPR_LOG_LEVEL. Default: info.
    ///
    /// Accepts any `EnvFilter`-parseable string:
    ///   --log-level debug                           (bare level, all targets)
    ///   --log-level loopr=debug,tools=error         (per-target directives)
    ///   --log-level warn,loopr::agents=trace        (combination)
    ///   --log-level off                             (silence everything)
    #[arg(short = 'l', long = "log-level", global = true, value_name = "DIRECTIVE")]
    pub log_level: Option<String>,

    /// Output format for data-returning verbs. Default picks JSON when
    /// stdout is a pipe, YAML when stdout is a TTY. Case-insensitive
    /// (`--output JSON` and `--output json` both parse).
    #[arg(
        short = 'o',
        long = "output",
        global = true,
        value_name = "FORMAT",
        ignore_case = true
    )]
    pub output: Option<Format>,

    /// Force attach this process to the given session id. Bypasses the
    /// active-session pointer. Rejected if the session is ended.
    #[arg(long = "session", global = true, value_name = "ID")]
    pub session: Option<String>,

    /// Optional subcommand. Bare `loopr` (no subcommand) launches the TUI
    /// (post-first-gate; returns `TuiNotInstalled` until the TUI crate
    /// ships). Use `loopr tui` for the explicit form.
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Initialize loopr state at the target (idempotent). Takes away the
    /// git hooks and the merge driver that an older loopr installed, creates
    /// `.loopr/`, opens the taskstore at `.loopr/taskstore/`, appends loopr's
    /// patterns to `.git/info/exclude`, and seeds `.loopr/prompts/` from the baked
    /// prompt tree. Refuses to re-root: run it from the repo toplevel (a
    /// `-C` into a subdirectory is rejected, not silently walked up). On a
    /// non-git target the steps for git are skipped. Refuses a target whose
    /// git tracks loopr's records, and says how to stop that.
    Init {
        /// Overwrite existing `.loopr/prompts/<file>` instead of
        /// preserving them. Default mode is merge: only missing files
        /// are written. Does not affect the other init steps (all
        /// idempotent regardless of `--force`).
        #[arg(long, short = 'f')]
        force: bool,
    },

    /// Plan lifecycle (create, override). Phase 10 of
    /// `docs/design/2026-05-09-director-phase-2.md` introduced
    /// `override` to revive Stalled Plans; `create` is the original
    /// `loopr plan <goal>` body now nested as a subcommand.
    Plan {
        #[command(subcommand)]
        cmd: PlanCmd,
    },

    /// Work lifecycle (override). Phase 18 of
    /// `docs/design/2026-07-11-verified-swarm.md` introduced
    /// `override` for operator intervention on a single Work: retry a
    /// stuck Work (`--status ready`) or abort an in-flight one
    /// (`--status blocked`).
    Work {
        #[command(subcommand)]
        cmd: WorkCmd,
    },

    /// List all Plans in the target's taskstore.
    Plans,

    /// List all Work items in the target's taskstore.
    Works,

    /// List all Bundles in the target's taskstore.
    Bundles,

    /// List all Ticks in the target's taskstore.
    Ticks,

    /// Show a single record by ID (prefix-routed: pl-/wk-/bd-/tk-). A Plan
    /// comes with its final audits, a Bundle with its last review.
    Show {
        /// Record ID. The 2-char prefix picks the record type.
        id: String,
    },

    /// Daemon lifecycle (start, stop, status).
    Daemon {
        #[command(subcommand)]
        cmd: DaemonCmd,
    },

    /// Stream the daemon's live event feed, one line per event
    /// (work/bundle/plan transitions, final audits, budget events, director
    /// mode changes). Long-lived: runs until the daemon shuts down or you
    /// interrupt it (ctrl-c). Phase 17 of
    /// `docs/design/2026-07-11-verified-swarm.md`. Does NOT fork a daemon:
    /// with no daemon running it prints "no daemon running" and exits.
    Watch {
        /// Restrict the stream to a single Plan's events. Events without a
        /// Plan scope (e.g. process-wide budget events) always pass
        /// through. Omit to watch every Plan.
        #[arg(long = "plan", value_name = "PLAN_ID")]
        plan: Option<String>,
    },

    /// Inspect run logs.
    Logs {
        #[command(subcommand)]
        cmd: LogsCmd,
    },

    /// Manage loopr sessions (list, new, resume, end, status).
    Sessions {
        #[command(subcommand)]
        cmd: SessionsCmd,
    },

    /// Director operator interaction (chat, status, ...). Phase 8 of
    /// `docs/design/2026-05-09-director-phase-2.md`.
    Director {
        #[command(subcommand)]
        cmd: DirectorCmd,
    },

    /// The final audit of a Plan.
    Audit {
        #[command(subcommand)]
        cmd: AuditCmd,
    },

    /// Operator budget-brake interaction. Phase 15 of
    /// `docs/design/2026-07-11-verified-swarm.md`.
    Budget {
        #[command(subcommand)]
        cmd: BudgetCmd,
    },

    /// Launch the TUI. Same as bare `loopr` (no subcommand).
    Tui,
}

impl Command {
    /// Stable string label for telemetry and error reporting.
    pub fn label(&self) -> &'static str {
        match self {
            Command::Init { .. } => "init",
            Command::Plan { cmd } => match cmd {
                PlanCmd::Create { .. } => "plan-create",
                PlanCmd::Override { .. } => "plan-override",
                PlanCmd::Amend { .. } => "plan-amend",
            },
            Command::Work { cmd } => match cmd {
                WorkCmd::Override { .. } => "work-override",
                WorkCmd::Allow { .. } => "work-allow",
            },
            Command::Plans => "plans",
            Command::Works => "works",
            Command::Bundles => "bundles",
            Command::Ticks => "ticks",
            Command::Show { .. } => "show",
            Command::Daemon { cmd } => match cmd {
                DaemonCmd::Start { .. } => "daemon-start",
                DaemonCmd::Stop => "daemon-stop",
                DaemonCmd::Status => "daemon-status",
            },
            Command::Watch { .. } => "watch",
            Command::Logs { cmd } => match cmd {
                LogsCmd::Tail { .. } => "logs-tail",
                LogsCmd::Runs => "logs-runs",
                LogsCmd::Trace { .. } => "logs-trace",
            },
            Command::Sessions { cmd } => match cmd {
                SessionsCmd::List => "sessions-list",
                SessionsCmd::New => "sessions-new",
                SessionsCmd::Resume { .. } => "sessions-resume",
                SessionsCmd::End => "sessions-end",
                SessionsCmd::Status => "sessions-status",
            },
            Command::Director { cmd } => match cmd {
                DirectorCmd::Chat { .. } => "director-chat",
                DirectorCmd::Status { .. } => "director-status",
            },
            Command::Audit { cmd } => match cmd {
                AuditCmd::Dismiss { .. } => "audit-dismiss",
            },
            Command::Budget { cmd } => match cmd {
                BudgetCmd::Reset => "budget-reset",
            },
            Command::Tui => "tui",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum PlanCmd {
    /// Start a Plan from a goal, or from a planning doc with `--doc`.
    ///
    /// A goal is cut into Works by a model. Each phase of a doc is one Work, in the
    /// order of the doc. loopr does not guess which of the two a text is.
    Create {
        /// What to build.
        #[arg(required_unless_present = "doc", conflicts_with = "doc")]
        goal: Option<String>,

        /// A planning doc as `/plan:create` writes it, with success criteria in each
        /// phase. One that loopr cannot build phase by phase is refused, with every
        /// reason.
        #[arg(long, value_name = "PATH")]
        doc: Option<PathBuf>,

        /// The name of the target repo, as `org/name` or `name`. A phase of the doc for
        /// another repo is refused. Default: the remote `origin`, else the name of the
        /// folder.
        #[arg(long, value_name = "NAME", requires = "doc", conflicts_with = "goal", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        repo: Option<String>,
    },
    /// Operator FSM override on a Plan. The only practical use today
    /// is `--to active` to revive a Stalled Plan; Phase 10 of
    /// `docs/design/2026-05-09-director-phase-2.md` introduced the
    /// `Stalled -> Active` recovery edge that this verb drives.
    Override {
        /// Target Plan id, e.g. `pl-abc12`.
        plan_id: String,
        /// Target status. Case-insensitive, so `--to Stalled` (what `show`
        /// displays) and `--to stalled` both parse.
        #[arg(long = "to", ignore_case = true)]
        to: PlanOverrideTo,
    },
    /// Change the words of items of a stalled Plan: apply the change that waits for you
    /// (`--accept <n>`), or give your own words (`--doc`). It starts nothing:
    /// `loopr plan override <plan-id> --to active` goes on with the Plan. While loopr merges, it
    /// waits for the end of that.
    ///
    /// Only for a Plan from a planning doc, after all its Works and its last audit have
    /// ended. A change gives an item other words and never adds, removes or moves one: a
    /// doc that does is a new Plan.
    #[command(group(clap::ArgGroup::new("how").required(true)))]
    Amend {
        /// Target Plan id, e.g. `pl-abc12`.
        plan_id: String,
        /// Apply the change with this number, which waits for you. The reason of the stall and
        /// `loopr show <plan-id>` have its words and its number.
        #[arg(long, value_name = "N", group = "how")]
        accept: Option<usize>,
        /// Your copy of the plan's text, with other words in some of its items.
        #[arg(long, value_name = "PATH", group = "how", requires = "reason")]
        doc: Option<PathBuf>,
        /// Why the words differ. It is stored and shown. Only with `--doc`.
        #[arg(long, value_name = "TEXT", requires = "doc", conflicts_with = "accept")]
        reason: Option<String>,
        /// The number of the newest change that your copy has. Needed as soon as a change is
        /// applied, so that an older copy does not take it back. The reason of the stall has the
        /// whole command. Only with `--doc`.
        #[arg(long, value_name = "N", requires = "doc", conflicts_with = "accept")]
        after: Option<usize>,
    },
}

/// Operator-permitted Plan override targets. Mirrors the closed set the
/// daemon's `parse_plan_status` accepts; a `ValueEnum` (not a bare
/// `String`) so clap rejects typos at parse time and `--to` is
/// case-insensitive. `Abandoned` was added in Phase 18 of
/// `docs/design/2026-07-11-verified-swarm.md` (kill a Plan outright,
/// terminal; the Director exits). `Superseded` stays absent (no operator
/// use case: supersession is a Director/Reactor decision, not a manual
/// intervention).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[clap(rename_all = "lower")]
pub enum PlanOverrideTo {
    Draft,
    Active,
    Complete,
    Stalled,
    Abandoned,
}

impl PlanOverrideTo {
    /// Canonical lowercase status string sent to the daemon's
    /// `plan.override` RPC (`PlanOverrideParams::target_status`).
    pub fn as_str(self) -> &'static str {
        match self {
            PlanOverrideTo::Draft => "draft",
            PlanOverrideTo::Active => "active",
            PlanOverrideTo::Complete => "complete",
            PlanOverrideTo::Stalled => "stalled",
            PlanOverrideTo::Abandoned => "abandoned",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum WorkCmd {
    /// Operator FSM override on a single Work. Phase 18 of
    /// `docs/design/2026-07-11-verified-swarm.md`. Two practical uses:
    /// `--status ready` retries a stuck (Blocked) Work by re-dispatching
    /// an Implementer, and `--status blocked` aborts an in-flight
    /// (InProgress) Work -- the daemon cancels its Implementer task,
    /// reaps the subprocess tree, and records the block as an operator
    /// abort.
    Override {
        /// Target Work id, e.g. `wk-abc12`.
        work_id: String,
        /// Target status. Case-insensitive, so `--status Blocked` (what
        /// `show` displays) and `--status blocked` both parse.
        #[arg(long = "status", ignore_case = true)]
        status: WorkOverrideTo,
    },
    /// Add a file to the ones that a Work may change. Only for a Blocked Work that builds a
    /// phase of a planning doc, whether it asked for the file or not. It does not start the
    /// Work: go on with `loopr work override`, then `loopr plan override`.
    Allow {
        /// Target Work id, e.g. `wk-abc12`.
        work_id: String,
        /// One file, relative to the root of the repo. It can be a new one.
        path: String,
        /// Why the Work may change it. The reviewer reads this.
        #[arg(long)]
        reason: String,
    },
}

/// Operator-permitted Work override targets. Mirrors the closed set the
/// daemon's `parse_work_status` accepts for operator intervention; a
/// `ValueEnum` so clap rejects typos at parse time and `--status` is
/// case-insensitive. Only the two intervention edges are exposed: `Ready`
/// (retry a Blocked Work) and `Blocked` (abort an InProgress Work). Other
/// `WorkStatus` values are pipeline-internal and not operator-driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[clap(rename_all = "lower")]
pub enum WorkOverrideTo {
    Ready,
    Blocked,
}

impl WorkOverrideTo {
    /// Canonical lowercase status string sent to the daemon's
    /// `work.override` RPC (`WorkOverrideParams::target_status`), matching
    /// `WorkStatus`'s `Display` impl.
    pub fn as_str(self) -> &'static str {
        match self {
            WorkOverrideTo::Ready => "ready",
            WorkOverrideTo::Blocked => "blocked",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum DirectorCmd {
    /// Send a chat message to the Director task for the given Plan.
    /// The message is persisted as an `OperatorNote` and read by the
    /// Director's next iteration. Messages longer than 4 KB are
    /// truncated with a marker server-side.
    Chat {
        /// Target Plan id, e.g. `pl-abc12`.
        plan_id: String,
        /// One-shot message to route to the Director's user prompt.
        message: String,
    },
    /// Show the live Director task's mode, no-progress streak, last
    /// action, and unread-note count for the given Plan. Returns
    /// "director: not running (plan is <status>)" when no Director
    /// task is currently supervising the Plan (Stalled, Complete, or
    /// transient pre-spawn).
    Status {
        /// Target Plan id, e.g. `pl-abc12`.
        plan_id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum AuditCmd {
    /// Overrule one finding that keeps a Plan from completing. The reason is stored
    /// and shown. A red configured check cannot be overruled, and nothing skips the
    /// audit. When the Plan has stalled, `loopr plan override <plan-id> --to active`
    /// goes on with it afterwards.
    Dismiss {
        /// The audit, e.g. `ad-abc12`. The reason of the stall names it.
        audit_id: String,
        /// The number of the finding, as the reason of the stall shows it.
        finding: usize,
        /// Why the plan does not demand its repair.
        #[arg(long)]
        reason: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum BudgetCmd {
    /// Clear the daemon's one-shot per-run budget soft-pause guard, so a
    /// budget-tripped daemon starts the waiting Works and the Director of
    /// every active Plan. Phase 15 of
    /// `docs/design/2026-07-11-verified-swarm.md`. Note: the guard is
    /// re-derived from `budgets.per-run-cost-usd` vs. live spend on every
    /// spawn attempt, so if the cap itself was not also raised (a
    /// `.loopr/config.yml` edit + `loopr daemon stop`/`daemon start`
    /// today), the very next spawn attempt re-trips it.
    Reset,
}

#[derive(Subcommand, Debug)]
pub enum LogsCmd {
    /// Show the latest run's pretty log.
    Tail {
        #[arg(long, default_value_t = 100)]
        lines: usize,
    },
    /// List known runs.
    Runs,
    /// Show what a run did: every model call, stage, tool and file.
    ///
    /// On a terminal this prints a timeline, one line per event. Piped, it
    /// prints the lines of `trace.jsonl` unchanged. `-o text` prints the
    /// timeline through a pipe, `-o json` prints the lines on a terminal.
    Trace {
        /// Process id of the run, as in the run directory (`pc-...`).
        /// Default: the newest run of this target that has a trace.
        #[arg(long, value_name = "PROCESS_ID")]
        run: Option<String>,

        /// Only the lines of one Work.
        #[arg(long, value_name = "WORK_ID")]
        work: Option<String>,

        /// Only the lines of one attempt of the Work.
        #[arg(long, value_name = "NUMBER", requires = "work")]
        attempt: Option<u32>,

        /// Print prompts, replies and outputs whole in the timeline. The
        /// plain lines always hold them whole.
        #[arg(long)]
        full: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum SessionsCmd {
    /// List all known sessions under XDG.
    List,
    /// Allocate a new session and make it the active session for this target.
    New,
    /// Attach this target's active-session pointer to an existing (not-ended) session.
    Resume {
        /// Session id to attach, e.g. `20260424-150000` or `20260424-150000-2`.
        id: String,
    },
    /// Mark the active session as ended and clear this target's pointer.
    End,
    /// Show the target's active session and its processes.
    Status,
}

#[derive(Subcommand, Debug)]
pub enum DaemonCmd {
    /// Fork-to-daemon (default) or run in-foreground with `--foreground`.
    Start {
        #[arg(long)]
        foreground: bool,

        /// Override the post-sweep corruption gate. Without this flag,
        /// the daemon refuses to bind the IPC listener if reconcile
        /// surfaced any corrupt JSONL rows; with it, the daemon emits a
        /// `warn!` and proceeds in degraded mode. Daemon-scoped: does
        /// not persist past this process's lifetime.
        #[arg(long = "accept-corruption")]
        accept_corruption: bool,
    },
    /// Stop the running daemon (SIGTERM, escalate to SIGKILL after 3s).
    Stop,
    /// Query the running daemon's status via IPC.
    Status,
}

#[cfg(test)]
mod tests;
