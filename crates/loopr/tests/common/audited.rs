//! A daemon in the test's own process, with a Plan that waits for its final audit.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use domain::{Audit, Plan, PlanId, PlanStatus, Role, TargetKind, Work, WorkStatus};
use llm::LlmClient;
use loopr::config::Config;
use loopr::daemon::{DaemonContext, DaemonHandle, build_context, serve_core};
use store::Store;
use telemetry::digest::process::ProcessSnapshot;
use telemetry::{ProcessId, SessionId};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tools::SandboxMode;

use super::{init_git_repo, test_trace};

const LONG_ENOUGH: Duration = Duration::from_secs(30);

/// A target whose Plan waits for its audit.
pub struct Target {
    pub dir: TempDir,
    pub plan_id: PlanId,
}

pub struct Daemon<M: LlmClient + Send + Sync + 'static> {
    pub ctx: Arc<DaemonContext<M>>,
    handle: DaemonHandle,
    served: JoinHandle<()>,
}

impl Target {
    /// `None` on a host that cannot make a sandbox.
    pub async fn new(goal: &str) -> Option<Self> {
        if !tools::detect_bwrap_functional() {
            eprintln!("skipped: bwrap is not functional on this host");
            return None;
        }
        let dir = TempDir::new().unwrap();
        init_git_repo(dir.path());
        let head = std::fs::read_to_string(dir.path().join(".git/refs/heads/main")).unwrap();
        let mut plan = Plan::new(goal.to_string());
        plan.branch = Some("main".to_string());
        plan.base_commit = Some(head.trim().to_string());
        plan.status = PlanStatus::Auditing;
        let mut work = Work::new(plan.id.clone(), "Build it".to_string());
        work.status = WorkStatus::Done;
        let plan_id = plan.id.clone();
        let store = Store::open(dir.path()).await.unwrap();
        store.works().create(work).await.unwrap();
        store.plans().create(plan).await.unwrap();
        store.close().await.unwrap();
        Some(Self { dir, plan_id })
    }

    pub async fn start<M>(&self, model: &M, customize: impl FnOnce(&mut Config)) -> Daemon<M>
    where
        M: LlmClient + Clone + Send + Sync + 'static,
    {
        let path = self.dir.path().to_path_buf();
        let mut config = Config::default();
        config.tools.sandbox = SandboxMode::Off;
        config.integrator.require_validation = false;
        // Codex would run for real, with the login of whoever runs the tests.
        config.audit.reviewers = vec!["claude-opus-4-7".to_string()];
        config.audit.codex_home = Some(self.dir.path().join("no-login"));
        customize(&mut config);
        config.audit.validate().unwrap();
        let mut snapshot = ProcessSnapshot::new("test-stub-model");
        snapshot.llm_cost_micros = 1_000_000;
        let ctx = build_context(
            path.clone(),
            SessionId::parse("20260422-000000").unwrap(),
            "-test-audit".to_string(),
            ProcessId::parse("pc-audit1").unwrap(),
            0,
            model.clone(),
            config,
            false,
            Arc::new(Mutex::new(snapshot)),
            test_trace(&path),
        )
        .await
        .unwrap();
        let handle = DaemonHandle::from_context(&ctx);
        let serving = Arc::clone(&ctx);
        let served = tokio::spawn(async move { drop(serve_core(serving).await.unwrap()) });
        Daemon { ctx, handle, served }
    }

    /// The Plan and its only audit, once the Plan is `status`. Its daemon is gone then.
    pub async fn ends<M>(&self, daemon: Daemon<M>, status: PlanStatus) -> (Plan, Audit)
    where
        M: LlmClient + Send + Sync + 'static,
    {
        wait_until(&format!("the Plan is {status}"), async || {
            daemon.plan(&self.plan_id).await.status == status
        })
        .await;
        let plan = daemon.plan(&self.plan_id).await;
        let mut audits = daemon.ctx.store.audits().list_by_plan_id(&self.plan_id).await.unwrap();
        assert_eq!(audits.len(), 1);
        daemon.stop().await;
        (plan, audits.pop().unwrap())
    }

    /// `loopr plan override --to active`, with the daemon that starts next.
    pub async fn revive(&self) {
        let store = Store::open(self.dir.path()).await.unwrap();
        let mut plan = store.plans().get(&self.plan_id).await.unwrap();
        let version = plan.updated_at;
        plan.override_status(PlanStatus::Active, Role::Director).unwrap();
        let (role, kind) = (Role::Director, TargetKind::Override);
        store.plans().update(plan, version, role, kind).await.unwrap();
        store.close().await.unwrap();
    }
}

impl<M: LlmClient + Send + Sync + 'static> Daemon<M> {
    pub async fn plan(&self, id: &PlanId) -> Plan {
        self.ctx.store.plans().get(id).await.unwrap()
    }

    pub async fn stop(self) {
        drop(self.ctx);
        self.handle.shutdown();
        let ended = tokio::time::timeout(LONG_ENOUGH, self.served).await;
        ended.expect("the daemon ends").unwrap();
    }
}

pub async fn wait_until(what: &str, done: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !done().await {
        assert!(start.elapsed() < LONG_ENOUGH, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
