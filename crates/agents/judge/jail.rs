//! Runs the checks of a paid test without the network and without the home
//! folder, on code that a model has just changed. It is not in `tests/`, because
//! the check that a test can fail breaks no file there.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use agents::{CheckOutcome, CheckRunner, ProductionCheckRunner};
use tools::{LaneRouter, SandboxMode, ToolsConfig};

/// A break can make the code loop for ever.
const LONGEST_CHECK_SECS: u64 = 120;

pub struct Jail {
    /// Where the checks see the checkout. It is the same for every copy, so a
    /// copied build cache stays valid.
    place: &'static str,
    home: String,
    threads: usize,
    inner: ProductionCheckRunner,
}

impl Jail {
    /// `output` gets the output of a check that is too long to keep.
    pub fn new(place: &'static str, threads: usize, output: &Path) -> Self {
        let mut config = ToolsConfig::default();
        config.lane_overrides.heavy.default_timeout_secs = Some(LONGEST_CHECK_SECS);
        // One router per jail: a router runs one check at a time.
        let router = LaneRouter::with_config(SandboxMode::Off, &config).unwrap();
        Self {
            place,
            home: std::env::var("HOME").unwrap(),
            threads,
            inner: ProductionCheckRunner::new(Arc::new(router), Some(output.to_path_buf())),
        }
    }

    /// `/tmp` and the home folder are empty, but for the checkout and the parts
    /// of the Rust toolchain that a build reads. `env` stands in for `sccache`,
    /// which needs its server.
    fn wrap(&self, checkout: &Path, command: &str) -> String {
        let Self {
            place, home, threads, ..
        } = self;
        let checkout = checkout.display();
        let words = format!(
            "/usr/bin/bwrap --ro-bind / / --dev /dev --proc /proc \
             --unshare-net --unshare-pid --unshare-ipc --die-with-parent \
             --tmpfs /tmp --tmpfs /run --tmpfs /media --tmpfs /mnt --tmpfs /var/tmp --tmpfs {home} \
             --ro-bind-try {home}/.rustup {home}/.rustup \
             --ro-bind-try {home}/.cargo/bin {home}/.cargo/bin \
             --ro-bind-try {home}/.cargo/registry {home}/.cargo/registry \
             --ro-bind-try {home}/.cargo/git {home}/.cargo/git \
             --ro-bind-try {home}/.cargo/config.toml {home}/.cargo/config.toml \
             --dir /tmp/home --bind {checkout} {place} --chdir {place} \
             --clearenv --setenv PATH {home}/.cargo/bin:/usr/bin:/bin --setenv HOME /tmp/home --setenv TMPDIR /tmp \
             --setenv CARGO_HOME {home}/.cargo --setenv RUSTUP_HOME {home}/.rustup \
             --setenv CARGO_NET_OFFLINE true --setenv CARGO_BUILD_RUSTC_WRAPPER /usr/bin/env \
             --setenv CARGO_BUILD_JOBS {threads} --setenv RUST_TEST_THREADS {threads}"
        );
        assert!(
            !checkout.to_string().contains(char::is_whitespace) && !home.contains(char::is_whitespace),
            "the runner splits a command at spaces: {checkout}, {home}"
        );
        format!("{words} {command}")
    }
}

impl CheckRunner for Jail {
    fn run<'a>(
        &'a self,
        checkout: &'a Path,
        commands: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Vec<CheckOutcome>> + Send + 'a>> {
        Box::pin(async move {
            let wrapped: Vec<String> = commands.iter().map(|command| self.wrap(checkout, command)).collect();
            let mut outcomes = self.inner.run_untraced(checkout, &wrapped).await;
            // The reviewer is shown what was asked for.
            for (outcome, command) in outcomes.iter_mut().zip(commands) {
                outcome.command = command.clone();
            }
            outcomes
        })
    }
}
