# loopr

The driver. Binary crate: daemon process, IPC transport, CLI dispatch, source-guard and `-C` flag handling.

## In scope

- `main.rs`: thin shell that parses args, checks the source-guard, resolves the effective target (`-C <path>` or CWD), and forks-to-daemon or connects-as-client
- `lib.rs`: daemon, transport, cli modules
- Daemon: owns `TaskStore`, runs the reactive loop, threads records through stage crates, emits events via the `telemetry` crate
- **IPC transport:** Unix socket bind/accept, `tokio::net::UnixListener`/`UnixStream`, `LinesCodec` hookup with the 1 MiB max line from v3/v4, client connect lifecycle, stale-socket detection, PID lockfile. Protocol definitions (message types, framing choice, error codes) live in `crates/ipc` and are imported here.
- Fork-to-daemon mechanics and daemon-client coordination (pattern from `docs/v2-proven-patterns.md` in the v4 tree)
- **Session lifecycle.** `session.rs` resolves the process's `SessionId` at startup (from `--session`, the `.loopr/active-session` pointer, or a fresh allocation), and owns the `loopr sessions {list, new, resume, end, status}` verb bodies that manipulate that pointer plus the XDG-backed session manifests.
- CLI: subcommands mirror stage boundaries (`loopr plan`, `loopr decompose`, `loopr execute`, `loopr integrate`, `loopr experiment`, `loopr logs`, `loopr sessions`)
- `loopr init`: idempotent per-target setup (verify source-guard, take the old taskstore setup away, refuse tracked records, create `.loopr/`, open TaskStore, append to `.git/info/exclude`, seed the prompts). It installs no git hook and makes no commit.
- The records stay out of git (`records.rs`). `loopr init` and each start of the daemon take the same steps in the same order: the old setup goes, then the check, then git is told to ignore the records. Keep that order. A target whose `.git` has nothing of a repo in it is one without git (`has_git`). The old `pre-commit` can stop the commit that the refusal asks for, and a switch of branches overwrites ignored files.
- Top-level `Config` that composes each stage crate's `Config`
- Experiment harness: runs a config against a target repo, emits a score

## Out of scope

- Any stage logic; that lives in the corresponding stage crate
- **Protocol definitions** (`DaemonRequest`/`DaemonResponse`/`DaemonEvent`, NDJSON framing choice, RPC error codes) — those live in `crates/ipc`. If you find yourself defining a new message variant here, move it to `ipc` and import it
- LLM client (`llm`), tool impls (`tools`), worktree lifecycle (`worktree`), persistence (`store`)
- Record types (`domain`)
- Decomposition math (`decomposer`), agent loops (`agents`), integration logic (`integrator`)
- Tracing subscriber init, span conventions, session-id / process-id / target-slug generation, XDG path composition (`telemetry`)
- **TUI:** deferred to its own future crate. When it lands, `loopr` may spawn or exec into it; rendering never lives here

## Rule

This crate orchestrates. It does not implement any pipeline stage. If you catch yourself writing decomposition logic or an agent loop here, move it to the stage crate and call it from the driver.

## Which model a role has

- `Config::load` merges every layer over `ROLE_TIERS`, which names the tier of each role: `llm.model`, the Implementer, the Reviewer, the Director, `audit.reviewers` and `audit.replacement`. So a `models:` block moves every role that no file and no override names a model for.
- A new role with a model of its own gets a line in `ROLE_TIERS`, and its `Default` reads `ModelTiers::default()`.
- Never put a tier name into a `Default`: a config that is built without the loader sends it to the API.

## Instrumentation (client side)

The client-side IPC and CLI bodies open spans so a `loopr <subcommand>` invocation produces a self-describing trace under its own per-process run dir:

- `client.connect_or_wait`, `client.connect`, `client.handshake`, `client.request` — debug/info+err with socket path / method / session_id.
- `client.plan_command`, `client.plan_doc_command`, `client.list`, `client.show` — info+err with `target`, `subcommand`, and the command-specific payload (`goal_len`, `kind`, `record_id`).

The handshake span carries the caller's `session_id` so the daemon-side `ipc.connection` span records it as `client_session_id` (see Phase 6 of the layout doc). That is the correlation key for stitching client-side and daemon-side logs of the same request.

## Instrumentation (daemon side)

The daemon's IPC dispatch and pipeline-spawn methods carry `#[tracing::instrument]`:

- `ipc.dispatch` (info) — every request, fields(`request_id`, `method`, `handshake_state`).
- `ipc.handshake` is recorded inline; `ipc.plan_create` (info, `goal_len`, post-record `plan_id`), `ipc.record_list` (debug, `kind`), `ipc.record_get` (debug, `record_id`), `ipc.status` (debug).
- `daemon.run_active`, `daemon.build_context`, `daemon.serve_core` — info+err with `target`/`session_id`/`process_id`/`target_slug`/`pid` so a daemon-startup failure carries every identifier needed to correlate against XDG paths.
- `daemon.reconcile`, `daemon.sweep_worktrees` — info/debug+err.
- `daemon.spawn_implementer_for_work`, `daemon.spawn_reviewer_for_bundle`, `daemon.spawn_integrator_for_bundle` — info, work_id/bundle_id + status fields. Every event emitted while these run inherits the relevant ids automatically.

Per-request scope fields available on the daemon's `ipc.connection` span (set in transport/server.rs at handshake completion): `client_session_id` and `request_id` propagate from the connection span downward into every handler's span.

**Visibility (2026-05-09 sweep).** `transition_and_persist_work` emits an `info!("work: terminal-state summary", ...)` when a Work transition lands on a terminal state; `transition_and_persist_plan` emits an `info!("plan: terminal-state summary", ...)` on the Plan terminal transition with per-Work counts. The richer per-run rollups (LLM tokens, cost, lifeguard fires) live on `ProcessSnapshot` and the per-process digest under `runs/<pid>/summary.md`. The contract test `tests/work_plan_summary_visibility.rs` exercises both helpers under the production telemetry subscriber. Operator grep patterns: [`docs/telemetry-grep-cookbook.md`](../../docs/telemetry-grep-cookbook.md).

## Shutdown drain order

The daemon drains its task pools in reverse-spawn-chain order at the end of `run_active_daemon`:

```
implementer -> reviewer -> director -> work_spawner -> integrator
```

The fourth pool (`work_spawner_tasks`) holds Director-issued `accept_bundle` / `retry_work` / `assign_work` tasks and the orders of its sweep; it lands between `director_tasks` (its upstream) and `integrator_tasks` (its downstream, which `accept_bundle` spawns into). Reverse-toposort drain guarantees no pool can receive a new spawn after its drain returns. The defensive `shutting_down` check at every spawned task body's entry stays as belt-and-suspenders.

Design doc: [`docs/design/2026-05-09-director-phase-1-followups.md`](../../docs/design/2026-05-09-director-phase-1-followups.md). Drain helpers live in `crates/loopr/src/daemon.rs`; the inline rationale comment at the call site is the canonical short version, and the design doc's "Drain Ordering Rationale" section is the long version.

## Retry-budget enforcement (Director)

Three layers gate `Work.attempt_count` so a Plan's retry budget can't loop indefinitely:

1. **Layer 1 — increment.** `transition_and_persist_work` (`crates/loopr/src/daemon/context/transition.rs`) bumps `Work.attempt_count` by 1 on any successful transition into `WorkStatus::Ready`, before the persist write. 1-based: a Work that has run once has `attempt_count == 1`. Fires for both initial `Pending -> Ready` dispatch and Director-issued `Blocked -> Ready` retries.
2. **Layer 2 — Director-layer soft cap.** The `RetryWork` arm of `DirectorSession::iterate` checks `work.attempt_count >= deps.config.max_work_attempts` (default 3, operator-tunable via `agents.director.max-work-attempts`). On exhaustion, the Director transitions the Plan to `PlanStatus::Stalled` and returns `DirectorError::NeedHelp` without dispatching the retry. Persist precedes NeedHelp so a daemon restart's `resume_live_plans` skips the Stalled Plan and the cold-boot loop closes.
3. **Layer 3 — spawner-layer hard cap.** `MAX_WORK_ATTEMPTS_HARD_CAP = 100` in `transition_and_persist_work` refuses the persist when `attempt_count >= HARD_CAP`. Defense-in-depth backstop behind Layer 2's soft cap; should never fire in well-behaved deployments.

Operator-recovery path: a `Stalled` Plan transitions back to `Active` via the Director-role override (`Stalled => Active`). The CLI verb is the existing `loopr plan override <plan-id> --to active` (no new verb). A Blocked Work needs `loopr work override <work-id> --status ready` first, or the Plan can stop again at once. The reason of a stall by the Director names both commands.

Apart from the budget, the Director refuses a retry after the same failure twice (`Work::no_retry`). `loopr work override` is never refused for that.

Tests: `tests/retry_budget.rs` (Layer 1 + 3), `crates/agents/src/director/tests.rs` (Layer 2), `tests/director_reconcile.rs::convergence_retry_exhaustion_stalls_plan_and_skips_on_restart` (end-to-end).

## One runner per Plan

`daemon/runner.rs`. A runner is a decomposition, a Director, the final audit, or a short job that stalls the Plan. `runner::start` is the only place that starts one; `resume` also starts the Works that wait for an Implementer, for a revival, a start of the daemon and `budget.reset`.

- `DaemonContext::runners` holds the Plans that have a runner. A start while one runs sets "run again". `next_job` decides under the same lock what follows a job, from the store alone: no Works, a decomposition; Works, a Director; all finished, or the Plan in `Auditing`, the audit.
- Whoever sets a Plan to `Active` holds that lock from before the write until `run_again`. Otherwise the Director that has just stalled the Plan would stall it once more on its way out.
- A live Plan (`Active` or `Auditing`) never stays without a runner. The next job starts, with `agents.director.max-restarts` as the limit when the same job follows itself. Or the Plan stalls with the reason, and a stall that cannot be saved is tried until it is. Or the Plan waits for the budget, also before its decomposition: then nothing runs. Over the cap, only a higher cap and a restart of the daemon help. The cap is read at the start of the daemon, and `loopr budget reset` only looks again.
- Works that cannot be read are never "no Works": a revival is refused, and a runner stalls the Plan.
- Works that are in the JSONL file and not in the index are not "no Works" either (`works_only_in_the_file`): the write of a decomposition failed halfway. Another one would save a second set beside them, so the Plan stalls until a restart of the daemon has read the file.
- Never lock `runners` while holding the lock of a task pool. A drain holds the pool's lock and waits for jobs that need the registry.
- Whether the Plan is active is checked in `spawn_implementer_for_work`, after the queue. An order for a Work of a stalled Plan leaves the Work as it is, and the revival starts it. Two orders for one Work are harmless: the store lets one begin, `implementer_abort_handles` keeps both handles, and the live ids (`ScopedIdGuard`) are counted, so the end of the losing order does not make the running attempt look dead.
- Over a shutdown, the Director makes no further model call, also no retry of a failed one (`reply::call_until`). The Implementer and the Reviewer keep their retries: they have their drain to finish, and an error would be saved as the reason of a failed attempt.

## The final audit

`daemon/runner/audit.rs`, a job of the runner. A Plan is complete only after it.

- `audit/step.rs:next_step` decides from the Plan, its audits, its Works, the config and the tip of the Plan's branch alone, and each step is saved before the next one. So a restart and a revival need no case of their own:

  | What was saved last | Next |
  |---|---|
  | an open Work | the Plan is `Active` again, and the Work starts |
  | nothing | round 1 |
  | an unfinished audit | the same round goes on with the sentences that nobody has looked at. When the branch has moved, everything is looked at again. The findings keep their numbers and dismissals, and their proofs run again (`Audit::go_on_at`, `repeat::run_due`) |
  | anything above, and the plan has an applied change that no reviewed round has seen (`repeat.rs:changes_seen`), and the round would be skipped because `audit.enabled` is false | the Plan stalls and says so |
| a finished one, and the plan has such a change | another round. This row stands before completion: that audit is about the old words, or it has looked at nothing |
  | a finished one that allows the tip (`Audit::allows_completion_at`) | `Complete` |
  | any other finished one, but the branch has moved, for example by a merged repair | another round, and no Work from the old commit |
  | something that blocks | the first line of the next table that fits |

- **Something blocks, and the branch has not moved** (`step.rs:after_a_finding`). An answer of the Director *waits* while no Work was ordered from it (`Work.direction`) and what it names is still what is open. Otherwise it is used, or void:

  | Records | Next |
  |---|---|
  | the answer that waits is `design` with changes, and `apply` finds a fault | the Plan stalls with the question, the changes and the fault |
  | a changed item is protected | the amendment is saved as waiting, and the Plan stalls |
  | `audit.max-amendments` changes were applied by loopr already, or it is 0 | the same |
  | a reviewer of the check says `changes`, or gives no answer that counts | the same, with the words of all |
  | everybody who was asked says `keeps` | the amendment is applied, and the next step is decided anew |
  | the answer that waits is any other `design` or `give-up` | the Plan stalls with its words |
  | `audit.max-repairs` are ordered, merged or given up | the Plan stalls |
  | less than `audit.next-round-cost-usd` is left | the Plan stalls |
  | the answer that waits is `repair` | the Work that it orders |
  | the Plan had a repair before | the Director is asked |
  | anything else | the first repair, without a question |

  When a finding needs a file that no Work had, the Plan stalls instead of a repair, and before a question. A red check makes all configured checks run once more before this table, once per run of the audit (`audit.rs:check_again`): after a revival, a repair that was given up, and a restart of the daemon. A repair that the store has only in its file stalls the Plan before a repair and before a question (`repairs_saved_halfway`).
- **Giving up a repair:** `Work::given_up` in `domain` says when, and `DaemonContext::give_up_repair` writes `Blocked -> Abandoned` with the reason in `failure_reason`. It is asked by the runner before it starts the Director, by the running Director at the start of each pass, before it orders a retry, and when its model asks for help while the repair is the only open Work (`GivenUp::by_the_director`). A failure that is not about the attempt (`FailureCause::is_about_the_attempt`) gives nothing up, and that is asked first: two failures of the environment are also the same failure twice. No audit follows, because the branch is the same.
- **The question to the Director** (`audit/direct.rs`) gets what changed between the audited commits, so repairs by hand are in it, and how each given-up repair ended. Its cost is saved beside a dismissal that comes meanwhile (`CostDesk`). The answer is saved only when the findings, the checks and the tip are still the ones that it saw, under both locks. Otherwise it is dropped, and the next step is decided anew.
- **A change to the plan** (`audit/amend.rs`), for a Plan from a planning doc. `step.rs:with_a_change` decides in the order of the table, so nobody is asked about a change that waits for the author anyway.
  - `ask_director` gets `reviewers.rs:try_change`, so a change that `apply` refuses goes back to the Director. `apply` is asked again in the step and again under the locks.
  - One write of the Plan has the new text, `Plan.doc` and the entry in `Plan.amendments`, under `git_lock` and `runners`, and only when the findings, the checks, the answers, the tip and the number of applied changes are the ones that were read (`direct.rs:is_as_seen`) and the Plan is still `Auditing`. Otherwise the answer is dropped. No lock is held while anybody is asked.
  - One entry per answer. A revival finds it and stalls with the same words. One that waits only because an answer or the money was missing is checked again, and its entry gets the new answers. What a reviewer has said is in `Audit.change_checks`, saved with its cost, and it is not asked again about the same answer and the same text, also after a restart. After the answers, `Decided::ask` counts the money once more: with less than `audit.next-round-cost-usd` a yes of everybody waits. So is one that only the limit has stopped, when the limit is higher now. `check` stalls the Plan itself after such an answer: the next step would ask again at once.
  - `Plan::standing_of` says what became of an entry. Ask it before you apply one that waits.
- **The round after a change** (`audit/repeat.rs:changed_items`, `Due::after_a_change`) has everything due, `Audit.due` says so after a restart too, and each changed item is a sentence. So is each goal that only the guard knows, such as one under "Goals for riki" (`decomposer::amendment::goals`). The proof of a finding about a changed item does not run again, and its dismissal does not carry over. Of any other finding, a negative `Opinion` does not carry over either, so `needs_opinion` asks again. What needs a look of its own there is in `agents/CLAUDE.md`.
- **The stall** (`step.rs:why_it_stalls`) says when the plan was changed before the last round, and that no repair removes a test. It has the text of each finding that an answer names and that is not open any more, or of an earlier round (`step/named.rs`). The Director calls a finding "finding N of audit M", and without M it is one of the last round.
- When a repair after a change was given up and its review had asked for tests back, the stall names the tests and the change (`step.rs:tests_of_the_old_words`). No repair removes a test, so the operator has to.
- **The order of the repairs** is that of their audits and answers (`domain::repairs`). The store lists Works by their last change.

- `Auditing -> Complete` is written in one place, the step `Complete`. Never add a second one. The tip is read once more and the status is written under `DaemonContext::git_lock`, because another Plan can merge into the same branch. A commit by hand in that instant is not seen: the audit names the commit that it looked at.
- **The Work of a repair is made under the lock of `DaemonContext::runners`,** which `audit.dismiss` holds too, and only when the audit, the status of the Plan and the number of its applied changes are still the ones that were read (`audit.rs:order_repair`). Its brief has the words that the Plan has then. A Work with the same audit and the same `direction` that is only in the file of the store stalls the Plan: the write failed halfway.
- **Limits.** `audit.max-repairs`, and `audit.time-limit-secs` for one audit. A panic, the time limit and an end of the daemon are an entry in `Audit.interruptions`, and the third one per Plan stalls it. They are counted in the store and not by the runner. A graceful shutdown drops the audit at once and counts too.
- **A revival allows one more try** at that limit. It is seen by the status: a Plan with an unfinished audit is `Active` only when the operator revived it, and a restart leaves it `Auditing`. Keep it that way: whoever takes an unfinished audit to `Active` for another reason lifts the limit.
- **`Reviewers`** is where the reviewers go. `audit/reviewers.rs:Auditors` gives `agents::auditor::run_round` the plan, the checkouts and the money that is left, and saves what comes back. Its future is dropped at the time limit, so nothing in it may outlive a drop.
- **The order:** the look at everything at once, then the first reviewer with the sentences. `audit.replacement` has that look, and with `codex` in `audit.reviewers` Codex, and then the replacement only when Codex failed. Codex costs nothing of the audit's money, so its failure is known before anybody spends some. A restart runs nobody again that has finished, and goes on with a replacement that has begun. After a stall, Codex gets another chance.
- **A round:** the configured checks (`audit/checks.rs`), then the stored proofs of the round before (`audit/repeat.rs`), then the look at everything at once, the question about its findings, the first reviewer, and the question about the findings of that one.
- **Configured checks** are those of the reviews and those after a merge, each run as it runs there (`CheckKind`), in a new checkout per command. The same command in both lists runs twice, because only one of them has a shell. Stored results count for the same commit and the same commands (`checks::are_current`), and `Audit.earlier_checks` has the replaced ones. A red one blocks. `audit.rs:check_again` runs all of them again without a model, after a revival or after a repair that was given up, and an audit that passes only then is degraded. A red one that is taken out of the config does not block any more, and a line of `degraded` names it with its exit code. One that cannot run, twice, stalls the Plan with the audit unfinished, because no Work could repair it.
- **A later round** (`Audit.follows` and `Audit.due`, set in `audit.rs:begin` after a round with the outcome `Reviewed`) repeats all stored proofs on the new code, gives each broken sentence a look of its own, and has one reviewer look at the change since. When nobody finishes that look, the Plan stalls. In the first round it is a line in `degraded`. `Due` (`agents`) says which of the two holds. A finding that is taken over has the audit and the number of the one that it repeats (`repeats`, `repeats_finding`). The lines of `degraded` of the earlier rounds are taken over.
- **Whether a finding blocks** (`AuditFinding::judge`) can need the word of another reviewer (`agents::auditor`, `round/questions.rs`): the other one, then the replacement, and never the one that found it. So `audit.replacement` has to be another model than the first reviewer. When nobody gives an answer that counts, the Plan stalls and names the finding. It is never dropped and never taken for confirmed.
- **The Work of the repair** (`audit/fix.rs`): one at a time per audit. One that the Director orders begins with its cause and guidance, and also has the files of the last repair and the ones that the answer names. Its files are those of the Works that own the broken sentences, the ones that a finding names and a Work had, and the tests. For a red check, and a sentence without an owner, the files of all Works. Its criteria name the proofs, and the review runs those that they name (`daemon/context/proofs.rs`).
- **`audit.dismiss`** (`transport/handler/dismiss.rs`) writes only the last audit of a Plan, and an unfinished one only while the Plan has no runner. A dismissed finding stays dismissed in later rounds, and the reviewers are told about it. Another round begins under the lock of `DaemonContext::runners` (`audit.rs:begin`), only when the last audit is still the one that was read. So a dismissal that was answered with a yes is in it.
- **`plan.amend`** (`transport/handler/amend.rs`, `loopr plan amend <plan-id> --accept <n>` or `--doc <path> [--after <n>] --reason "..."`) is the author's answer to a stall. It starts nothing: `plan override --to active` does.
  - It takes a Plan from a planning doc that is `Stalled`, has no open Work, and whose last audit is finished. Each refusal says what to do.
  - `--accept <n>` applies the entry with that number (`Plan::number_of`, the one that the stall, `loopr show` and the summary print) when it waits by `Plan::standing_of`, through `put_into` as loopr would. Any other number is refused, and the answer names the one that waits. One that is applied already answers `changed: false`. Never let it apply an entry that the operator has not named: another one can wait since he read.
  - `--doc` takes the changes from `decomposer::amendment::between` and applies them with `apply`, also to protected items. Its entry has no audit, so each one stands beside the others, and a change that waited is void. `--after` is the number of the newest applied change that the copy has (`Plan::newest_applied`), and any other is refused (`why_outdated`): `between` cannot tell old words that somebody wants back from old words of an old copy. `summary/amendment.rs:own_words_command` prints the command with the number.
  - Nobody is asked about a change of the author, and it does not count against `audit.max-amendments`.
  - The command waits for its answer without a limit (`transport.rs:ipc_call_that_waits`), because a merge with its tests holds `git_lock` for minutes. It says on stderr that it waits, and after Ctrl-C that the change may still be applied. A daemon that ends answers at once that nothing was changed. No other command waits like that.
  - Both forms hold `git_lock` and `runners` from the first read to the write, and write through `audit/amend.rs:write`, which loopr's own change uses too. Never write `Plan.amendments` anywhere else.
- **What a look is worth** is decided in `agents::auditor::conclude_round`. The Plan stalls when no reviewer finished, or when nobody looked at a goal, at a non-goal, or at anything at all. One end without `Finished` is enough: the money of the first reviewer ran out after its own look at every goal and non-goal. Everything else that is less than two full looks is a line in `Audit.degraded`, and the Plan completes. A stall leaves the audit unfinished, so a revival goes on with the rest.
- **Codex is off by default,** and an audit without it is a full one. Two places set `audit.reviewers`: `AuditConfig::default()`, and `ROLE_TIERS`, which wins in production. Change both. A `codex-*` key without `codex` in `audit.reviewers` has no effect, and the start of the daemon warns (`AuditConfig::codex_key_without_codex`): a config from before can count on it.
- **Never start the real Codex in a test.** One that switches it on uses a stand-in with `codex-program` and `codex-home`.
- **The config** is `agents::auditor::AuditConfig`, because the live test of the reviewers needs the same limits.
- **Money:** `AuditConfig::allowance_micros`. `audit.max-cost-usd` is for all audits of the Plan, and each applied change to the plan adds `audit.change-cost-usd`, whoever made it: `AuditConfig::limit_usd` reads the number from `Audit.amendments` of the last round, and nothing else reads the two keys. The first round leaves `next-round-cost-usd` of it, unless `max-repairs` is 0. A later round may spend all that is left. A question to the Director may use only what is above `next-round-cost-usd` (`allowance_with_a_question_micros`). The start of the daemon refuses every role whose model has no price (`Config::validate_prices`, and `AuditConfig::validate` for those of the audit). The look of `audit.replacement` gets `replacement-cost-usd`, and never more than half of what the audit has left (`replacement_micros`). Its answers about findings and its check of a change have `answers-cost-usd` together, so that a look at full price leaves them something. What the first reviewer answers has the same limit as its looks. One that cannot be paid stalls the Plan, and is asked after a higher limit and a revival. Only what the rows of the store say counts.
- **`audit.max-amendments`** is how many changes to a plan loopr may apply by itself, 1 without the key. `Config::amendment_limit` settles it at the start of the daemon, because `AuditConfig` does not know the Director: with the Director's model as `audit.replacement`, a named value above 0 is refused, and without the key it is 0 with a warning. `DaemonContext.audit_config` has the settled number. It counts what loopr has applied, per Plan. What the author applies never counts.
- `Seen::Stall` is how the reviewers stall the Plan, and `Seen::PlanLeft` says that somebody else took it out of its audit. Neither is an interruption.
- `audit.enabled: false` writes `Skipped` and counts no interruption. It is the only way to that outcome. An audit that has a finding already, and a round after one that is blocked, run all the same (`audit.rs:is_skipped`). After a change to the plan that no reviewed round has seen, nothing is skipped: the Plan stalls instead.
- A merged branch that loopr cannot build stalls the Plan: no finding could be proven.
- The result of an audit is saved also when the operator stalled the Plan meanwhile. The revival then completes with it.
- The branch can be where it started, when no Work needed a change. Then `head_commit` is `base_commit`. `base_commit` is `None` for a Plan from before the field.
- Before every model call the status of the Plan and the budget of the run are asked (`reviewers.rs:Desk`). A spent budget stalls the Plan, so that the audit does not wait unseen.
- Tests that take a Plan to `Complete` set `audit.enabled = false`, or their model is asked for an audit.
- **Proofs** run in `agents::proof`, with `AuditConfig::proof_config`. The start of the daemon removes the checkouts that a killed audit left in `.loopr/audits`.

### The paid test of the Director after a failed repair

- `tests/live_repair_direction.rs` measures it on the recorded Plan of `riki`: Part A asks for the cause, and Part B builds repairs with the answers and without them. `judge/repairs/` has both parts and the grader. It lies outside `tests/`, so that `plan-bite` can break it. The free twin of both parts is in the same test file.
- It uses the product's own question and order. For that, `daemon::runner` exports `Past`, `audited_plan`, `question_config` and `repair_of`, and they take the store, the target and the config instead of a `DaemonContext`.
- Part A cannot pass by itself: a person reads the causes and starts Part B with the numbers of those that count (`LOOPR_TEST_CAUSES`).
- Both parts share one ledger beside the results. A saved result is not paid for again, and an attempt that an outage or the cap has ended is saved under another name, so that it is made again.
- `tests/fixtures/repairs/rows_tests.rs` is code of `riki` and no test of loopr. The grader puts it into a checkout.

## What a person sees of an audit

`summary/audit.rs:shown` sorts the records of all rounds into `ipc::ShownAudit`, the last round first. `summary.md` of the Plan, `loopr show <plan-id>`, the trace and `loopr watch` all show that, so they agree. Never sort the findings in a second place.

- **The number of a finding** counts from 1 over all of `Audit.findings`, and the stall reasons and `loopr audit dismiss` use the same. The command is shown only where the daemon would take it: in the last round, for a finding that is stored as open.
- **What blocks** is `open_findings` and `red_checks` together. A running audit writes `blocking` only at its end, so `shown` judges a copy.
- **Repaired** is a finding with `repeats` whose proof holds now and was broken before. The earlier round still says `blocking: true`, and is shown with what became of it.
- **A degraded audit is called that in its verdict,** and the verdict stands in every place that shows the audit, also in `plan.terminal` as `final_audit`. It says "it cannot be read" when the store cannot give the audits: `null` is only for a Plan without one.
- Text of a model, a script or the target goes through `text` or `several_lines` there, which also cut it. `output::for_a_terminal` escapes what JSON leaves in it.
- `runner/audit.rs:save` writes the summary of the Plan anew after each change of an audit. The events are `audit.started`, `audit.ended` and `audit.dismissed`.
- **The Director's answers** are `ShownAudit.directions`, the oldest first, each with the cause, what it decided and the Work that came of it (`Work.fixes_audit` and `Work.direction`). An answer without a Work says so, and whether it still counts. A `design` with changes shows the new text of each item and the proof, and the summary cuts neither: somebody decides about these words. Only `size.rs` shortens them, visibly, in an answer that would not fit. What became of the change is in `ShownPlan.amendments`. `repaired_by` has all repairs of the audit, in the order of `domain::repairs`.
- **The trace:** the stage `direct-repair` is the question to the Director, and `order-repair` a repair that an answer has ordered. Both end with the shown audit, and their lines have its answers under them. The model call is a line of its own with the name `direct_repair` and its cost. The stage `audit` has the shown audit as its output. Each configured check on the merged branch writes a `check` line with the role `auditor`, the ones of the integrator too.
- `UNTESTED` in the summary of a Bundle is about the tests of that Bundle, and says so. It is no finding of the audit.
- `Work.fixes_audit` is shown on both sides: the Work names the audit, and the audit names the Work.

## A Plan from a planning doc

- `loopr plan create --doc <path>`. `doc.rs` reads the file, before a daemon starts, and prints the phases and the operator steps to stderr. A doc that cannot be built exits 1 with every reason. A relative path begins at `-C`, as for git, else at the current folder.
- **The name of the target repo** is `--repo`, else the one in the address of the remote `origin`, else the folder. The refusal of a phase for another repo says which of them it was.
- `transport/handler/doc.rs` reads the text again: the daemon does not trust its clients. The Plan keeps the text as `goal` and what was read as `doc`. So the file has no effect afterwards, and `decomposer::decompose` takes the way of a doc also after a restart.
- `loopr show <work-id>` and the summary of a Work have the sorted paths, and those that the model left unsorted. `loopr show <plan-id>` and its summary have the phases, the steps, and the goals, non-goals, decisions and criteria that no Work owns (`checked_by_no_work`), each with the reason.
- **Why a phase has a goal:** `Work.rule_items` has the tasks and success criteria that the model named for each goal and non-goal. `loopr show <work-id>` and the summary of the Work print them, and the summary of the Plan prints them beside each owner of a goal. `Plan.unproven_owners` says which goals have owners without that proof, and why. It is saved with the background and emptied with it.
- **A goal that no Work owns** is accepted only while `audit.enabled` is true: `decomposition.rs` tells the decomposer so (`DecomposerConfig.final_audit`). The final audit compares every goal, non-goal and decision with the merged branch, whoever owns it. Switching the audit off between the decomposition and the audit takes that away, and the audit says `SKIPPED` then.
- The Director of a chain with more phases than `decomposer.max-children` gets its limits in multiples (`DirectorConfig::for_a_chain`): they are made for what a goal is cut into.
- **The Works are the phases** (`daemon/context/phases.rs`). `fault_of` compares them with `Plan.doc`: one per phase, each waiting for the one before, and a saved background. `runner.rs:look` asks it before every job, so before the first Work starts and after a restart. A difference stalls the Plan and names the phase, and nothing repairs it.
- **No phase starts before the one before it is `Done`.** `why_it_waits` is asked in `spawn_implementer_for_work`, whoever gave the order. `work override --status ready` and a retry of the Director are refused with it before anything is written. For a Plan from a goal, it never says anything.
- When the attempts of a phase are used up, the reason of the stall says that the phase can be split in the doc.
- `tests/plan_doc.rs` runs the command against a daemon in the test's own process, with a process that only has the right name in `daemon.pid`.

## A file that is not on the list of a phase

- **The Implementer asks the Director** through `request_files`, see "More files for a running attempt" in `agents/CLAUDE.md`. `DaemonContext::phase_context` decides who may: a phase of a planning doc, and neither a Work of a goal nor the one that repairs an audit. That one gets the added files of the phases that it repairs, because `fix.rs` reads `Work.files`.
- **A new file needs no request:** the `write` of a phase puts it on the list, see "A new file of a phase" there. It is an entry like the others, so everything below holds for it, and `is_new_file` tells it apart in the event.
- **Who sees it:** the summary of the Work has every request, and the one of the Plan every added file by phase. `SummaryFanout::save_work` and `work allow` send the event `work.file_requests`, because the status of the Work does not change. In the trace, the tool line has the answers. `Work.sorted_paths` is older than an added file, and what shows both says so (`ipc::ShownWork`, `summary/work.rs`).
- **`loopr work allow <work-id> <path> --reason "..."`** (`transport/handler/allow.rs`) adds a file to a Blocked Work that builds a phase of a planning doc, whether it asked or not. The path is checked on the branch of the Plan, because a Blocked Work has no checkout and the target can have another branch checked out. A second call for the same file changes nothing and says so. A folder on the list is enough for every file but one that another phase lists by its name. It starts nothing: `work override` and `plan override` do.
- **A question for the operator** is an `ask` in `Work.file_requests`. While it is open, no attempt starts by itself, and the Plan stalls with the question and the commands. `work allow` for that file closes it, and so does `work override --status ready`.
- `end_attempt` stalls the Plan right after it has blocked such a Work. A crash or a failed write can come before that:

  | What was saved last | Who goes on |
  |---|---|
  | the question, the Work is `InProgress` | `end_attempt` blocks the Work with the question instead of `Ready`, for the sweep. `repair_ended_attempt` does it at the start of the daemon |
  | the Work is `Blocked`, the Plan is `Active` | `runner.rs:look` before every job, also without a budget. A Director that runs already does it in its next pass |
  | the Plan is `Stalled` | nobody. A revival without an answer stalls it again |

- `spawn_implementer_for_work` owns the one Work of an attempt. See "More files for a running attempt" in `agents/CLAUDE.md`.

## Background and stalled reason of a Plan

- `transport/handler/decomposition.rs:decompose_and_dispatch` is a job of `daemon/runner.rs`. The background is saved first and then the Works, because a Plan without Works is decomposed again at start.
- Both belong to one decomposition, and `Plan.updated_at` says which one is current: only the operator writes the Plan meanwhile. A Plan that was stalled and revived since then gets neither, and the runner decomposes it again. `save_and_start_works` holds `runners` from that check until the Works are saved, so no revival comes in between.
- A second decomposition begins without a background: `decompose_and_dispatch` empties it first of all through `forget_background`. When that write fails, the Plan stalls. The revival leaves it alone, because Works that were saved halfway still need it.
- When the background cannot be saved, no Work is saved and the Plan stalls. The list is in the output of the `decompose` stage in the trace.
- These steps stall a Plan, and each leaves a reason through `Plan::stall`: the runner (`try_to_stall`, also for a failed decomposition), a merge that landed without a green validation (`attempt.rs:stall_plan`), the integrator's refusal because git has the records (`integration.rs`, `IntegrationError::RecordsInGit`), the Director, and `plan override --to stalled`. The refusal fails no attempt, because no retry can help. It asks no Director by itself, but a stall and a revival can each cost one call of the Director that runs beside the integrator. A new one needs `daemon/context/transition.rs:stall_and_persist_plan`.
- The Director writes through `SummaryFanout` as well (`DirectorStore`), so its stall reaches `summary.md` and the event bus. The events `plan.stalled` and `plan.terminal` have the whole reason in `stalled_reason`.
- `loopr show <plan-id>` (`ipc::ShownPlan`, the Plan with its audits) and `summary.md` print both. "Not recorded" is `null` in `show`, and "none" is `[]`.

## What fits into one answer

`size.rs`. An answer is one line of at most `ipc::MAX_LINE_BYTES`.

- `plan create` refuses a Plan whose record cannot fit, before anything is saved. `why_too_big` measures the JSON with every item as background: a long lead-in above a long list is in each of its items. For a doc, the command says so before a daemon starts.
- `record.get` sends what fits as it is. In a longer record, `fit` cuts the long texts, each with a mark, and then leaves out audits and background items of a Plan, which `ShownPlan.left_out` says. The store keeps all of it.
- `plan override` and `work override` answer with a summary, so an order that was carried out never fails because of its answer.

## An attempt owns its Bundle

`daemon/context/attempt.rs`. `Work.attempt_count` is the only number of an attempt: the branch, the Bundle (through its branch name) and the trace use it.

- **Start.** `start_attempt` makes the worktree on the tip of the Plan's branch (`integrator::branch_of`), never on what the target has checked out. The git lock is held from reading the branch until the worktree exists, and never across a model call. The blocking task owns the guard, so an abort of the Implementer does not free the lock while git still writes. A Work that starts during a validation waits for it.
- **Why it ended.** `block_and_persist_work` is the only way to `Blocked`, and it takes a `Failure` (`daemon/context/failure.rs`), which has a `FailureCause`. `transition_and_persist_work` refuses `Blocked`. The entry in `Work.failed_attempts` is part of the same write, and so is the one of an `interrupted` attempt, whose Work goes to `Ready`. `block_unstarted` is for an attempt whose Implementer did not start. An abort and a dependency that gave up set `blocked_cause` and add no entry.
- An attempt that looks cut short, but whose Bundle has the cause of its end (`Failure::saved_with`), was ended: the daemon was gone between the two writes. The start of the daemon and `end_attempt` then block the Work with that cause, so an abort by the operator is never repeated.
- A Bundle that ends with its attempt gets `failure_cause` first, so that `Failure::from_records` can repair the Work after a crash. A `Rejected` one has its Review for that.
- **End.** An attempt that can have a Bundle ends through `fail_attempt` or `end_attempt`, never through a bare transition to `Ready`. Its open Bundles are settled first and then the Work is written, both under the git lock:

  | The merge | Result |
  |---|---|
  | has not landed | `Superseded` |
  | has landed, validation green | `integrator::adopt`, the Work is done |
  | has landed, validation red or without a result | the Plan stalls and names the commit; Bundle and Work stay, and a revival validates again |
  | cannot be told, or a record cannot be read | nothing changes; the next sweep integrates it again |

  Only a Bundle in `Integrating` needs git: the status is written before the merge begins. The validation is read from the `CheckRun`s and not run again. The newest run of a command counts, also one that did not finish.
- **Old Bundles.** The Reviewer, `accept_bundle` and the integrator refuse a Bundle that is not from the current attempt (`worktree::is_current_attempt`), and `refuse_bundle` settles it, so that no sweep brings it again. One that landed stalls the Plan once.
- **Repair.** `repair_ended_attempt` finishes a Work in `InReview` whose newest Bundle has ended: `Blocked` with the cause from the records, or done. A review or a check run that cannot be read (`read_again` tries three times) is no cause: the Work stays, the Plan stalls and says so, and its revival reads again. It runs at the start of the daemon before anything is requeued, and in the Director's sweep. It skips a Bundle that a live task works on. It reads the Work before the Bundles, and every write names that version of the Work, so a repair that comes late changes nothing.
- **Orders of the operator.** `work override` and `plan override` read with `get_settled`, and are decided again when loopr wrote the record in between. A read from SQLite can be behind the JSONL file, because taskstore writes the file first.
- **A new Plan** keeps its branch and its base commit (`transport/handler.rs:save_new_plan`). When its random id is taken, by a branch or by a Plan, it gets another one. Only a branch that this request made is deleted again. `plan create` refuses a target that has a `loopr/plan-*` branch checked out, which is where the integrator leaves it.

## A retry that the Director orders

- `DaemonSpawner::retry_work` runs `daemon/context/retry.rs:order_retry`. It refuses the order when the Work is of another Plan than the Director that gave it, or not `Blocked` on the attempt that the order names.
- `transition.rs:retry_and_persist_work` writes the guidance, `carry_after` and `Blocked -> Ready` at once. So an attempt that waits for a restart or for the revival of its Plan still has its guidance.
- Every other `Blocked -> Ready` goes through `transition_and_persist_work` and clears the guidance: `loopr work override` is one. When the order of the Director waits already (`Ready` with guidance), the same command replaces it through `replace_waiting_order`: the guidance goes, the number of the attempt and `carry_after` stay. An attempt that a restart cut short goes from `InProgress` to `Ready` and keeps it.
- `clean` sets `carry_after` to the number of the attempt that failed. Nothing ever lowers it.

## What a retry starts from

`daemon/context/retry.rs`. The changes come from the Work's newest Bundle or from `Work.unfinished_attempt.changes`, whichever has the higher attempt number in its own `branch_name`:

| Higher number | Carry |
|---|---|
| the Bundle, with or without a commit | the table of the newest Bundle below |
| `changes` with a `head_commit` | yes |
| `changes` without a `head_commit` | no: that attempt put everything back to the base, and the prompt says so |

Whatever the tables say, no code of an attempt up to `Work.carry_after` is carried (`plan_retry`). The number compared is the one of the branch that holds the changes, because an attempt that made none, or lost its edits, leaves the older `changes` in place. The feedback stays in both cases.

The number of `unfinished_attempt.branch_name` never decides the carry. It only says whether the reason of the last attempt without a Bundle is newer than the Bundle. If so, it follows the Bundle's feedback in the prompt. A Work without a Bundle gets that reason alone, also when there are no changes.

The newest Bundle (highest attempt number in `branch_name`):

| Newest Bundle | Carry | Feedback |
|---|---|---|
| latest Review `ChangeRequested` | yes | the review's issues |
| no Review | yes | "this work was never judged" |
| latest Review `Accept`, not integrated | yes | accepted, but not integrated |
| latest Review `Reject` | no | the reject reason |
| `IntegrationFailed` | no | the failed validation `CheckRun`, else `Bundle.failure_reason` |
| `Rejected` with no Review row | no | `Bundle.verification` |
| no `head_commit` | no | whatever the rows above say |

- `Worktree::carry` runs in `spawn_blocking`, right after `Worktree::create`. `NotClean` blocks the Work with the reason; any other error starts clean, and the prompt says so.
- `retry/unfinished.rs:unfinished_attempt` builds the field from `agents::KeptAttempt`, before the match on the result in `spawn_implementer_for_work`, so the transition to `Blocked` saves it. An attempt that changed nothing, or whose edits could not be committed, leaves the older `changes` in place. One that ended equal to the base has nothing to lose, so its undo counts even when the commit failed. The reason names lost edits and files out of scope. It is capped and indented there, once.
- Nothing clears the field: a Bundle of a later attempt wins by its number.
- `record_integration_failure` writes the integration error on an `IntegrationFailed` Bundle before the Work goes `Blocked`, so the retry can read it. A `Superseded` Bundle has its reason from `supersede`.
- Bundles that cannot be read block the Work: a retry must not pass for a first attempt. So does the review of the newest Bundle, because it decides the carry, unless that Bundle failed at integration. The cause is `environment` with "the store".
- Log lines: `info!("retry: newest Bundle read", bundle_id, branch, bundle_status)`, then `info!("retry: planned", source, carry)`.

## What follows a Work reaching `Done`

`daemon/context/completion.rs:finish_done_work` reaps the worktree, starts the dependents and, after the last Work, takes the Plan to `Auditing`. The integrator, the Director's sweep (`override_work`) and the operator's `work.override` can all write `Integrated -> Done`. The one whose write persists must call it; a writer that gets `Stale` must not.

`follow_override` next to it is what follows every override, by the sweep and by the operator over IPC: `Ready` starts the attempt, `Done` runs `finish_done_work`, and `Abandoned` or `Superseded` blocks the dependents, reaps the worktree and, after the last open Work, takes the Plan to `Auditing` too. A new writer of an override calls it and copies nothing.

## What a person sees of a review

- `loopr show <bundle-id>` answers with `ipc::ShownBundle`: the Bundle and its last Review. When the reviews cannot be read, the request fails.
- `summary.md` of a Bundle has the same Review (`summary/review.rs`): the breaks that blocked and those that did not, the status of each goal and non-goal, and the notes. `SummaryFanout` reads it when it writes the Bundle, and a Review is saved before the transition that it causes. A failed read is written as such, never left out.
- **What a model or a check wrote is data.** It goes into a Bundle summary only through `summary/markdown.rs` or a fence of `context::dynamic_fence`, so that it opens no heading and closes no fence. The stalled reason of a Plan and the attempts of a Work do the same. The goal, the background, titles and criteria do not do this yet.
- `loopr logs trace` shows a `break` line as what it is: a failed check is wanted there, and only a weak test is in capital letters.

## What a person sees of the Intent

`summary.md` of the Plan has a section "Intent" above the planning doc and the goals, fenced (`summary/markdown.rs:intent`), and `loopr show <plan-id>` has `intent` before the Plan (`ipc::ShownPlan`). Both read the items from `Plan.goal` with `size::intent_texts`: nothing is stored. Without an Intent there is neither. `size::why_too_big` counts the items a second time, because the answer has them twice.

## What a person sees of a change to the plan

`summary/amendment.rs:shown` makes `ipc::ShownAmendment` out of `Plan.amendments`, the newest first: the old and the new words, who wrote it, whether it is applied, waits or is void, and what each reviewer said. `loopr show <plan-id>`, the summary of the Plan under its Intent, and the stage `amend-plan` in the trace show it, and the stall takes its reasons from the same file. Only `loopr show` and the trace know the tip of the branch, so a summary can say "waits" after a repair by hand.

- The events are `plan.amendment.waiting` and `plan.amendment.applied`.
- **A copy of the words in a record stays as it was.** Where the summary of the Plan or `loopr show <plan-id>` prints one as the plan (background, goals and their items), `summary/amendment.rs:current` gives the words of today and a mark. The summary of a Work and an audit show what was said then.
- `size.rs:fit` leaves out every change but the newest before it cuts a text.

## What a person sees of the attempts

- `summary.md` of a Work has a section "Attempts" (`summary/attempts.rs`): per failed attempt the cause, the Bundle, the command for its trace, the changed files, the guidance and the reason. It is not there for a Work that never failed and has no guidance.
- An abort and a dependency that gave up have no entry. They are shown while the Work is `Blocked`, from `blocked_cause`. An earlier attempt without an entry is "not recorded".
- `context::changed_files` renders the files for this section and for the Director, so both read the same words.
- `loopr show <work-id>` prints the whole record, with `failed_attempts`, `guidance` and `carry_after`.

## Where a review's checks run

`daemon/context/checkout.rs`. With checks configured: the Work's warm implementer worktree, else an ephemeral detached worktree at the Bundle's `head_commit` (its branch for a no-op Bundle). When neither can be had, the result is `ReviewerError::CheckEnvironment`: the Bundle is superseded and the Work goes `Blocked` with no Review, never a run against the target repo. With no check configured, nothing is executed and the target is returned.

- **One review at a time per checkout** (`daemon/context/owner.rs`). `spawn_reviewer_for_bundle` claims the branch of the attempt before anything else, reads the Bundle again, and holds the claim until the Bundle is saved. A second review of the same Bundle ends at once: the first one finishes the Bundle, or the Director's sweep orders another.
- **After a kill,** the start of the daemon removes every `-review` checkout, and `resolve_review_checkout` replaces one that is still there. The break in a warm worktree is undone by the next review, also when the check commands are gone from the config.

## Operator intervention (Director Phase 2)

`docs/design/2026-05-09-director-phase-2.md` wires three operator-facing mechanisms:

- **Per-Plan wake-up channel.** `DaemonContext::operator_notifies: Arc<RwLock<HashMap<PlanId, Arc<Notify>>>>` holds one `Notify` per live Director task. Inserted and removed by `daemon/runner/director.rs` around each run of a Director. A `Notify` lookup miss in `handle_director_chat` is benign — the note still persists, and the next Director iteration picks it up via `list_unread_notes_for_plan`.
- **`loopr director chat <plan-id> "<message>"` CLI verb.** `Method::DirectorChat` IPC method (wire name `director.chat`) persists an `OperatorNote` to the per-Plan `NotesStore` and calls `notify_one()` on the matching `Notify`. Messages above 4 KB are truncated with a `[truncated: original N bytes]` marker (UTF-8 char-boundary safe). The CLI prints `note: <note-id>` on success. `handle_director_chat` validates the Plan exists; missing Plans yield an IPC error.
- **NeedsOperator -> Stalled grace.** When the Director's mode FSM reaches `NeedsOperator` and no operator note arrives within `agents.director.needs-operator-grace-iters` consecutive iterations (default 5), the Director transitions the Plan to `Stalled` (Director role) and exits with `NeedHelp`. Persist precedes NeedHelp so a daemon restart skips the Stalled Plan.

Operator-recovery path: a `Stalled` Plan transitions back to `Active` via `loopr plan override <plan-id> --to active`, and `daemon/runner.rs:resume` starts its waiting Works and its runner at once.

**Phase 2 follow-ups (Item 3): `loopr director status <plan-id>`.** `docs/design/2026-05-12-director-phase-2-followups.md` adds a fourth surface: `DaemonContext::director_statuses: Arc<std::sync::RwLock<HashMap<PlanId, agents::DirectorStatusSnapshot>>>`. The Director task writes a snapshot at the end of every iteration (mode, no-progress streak, same-action streak, last action kind/target/ts, unread-note count, `needs_operator_iters`); the IPC verb `director.status` (`Method::DirectorStatus`, wire form `director.status`) reads the entry under a brief sync `read()` and returns it. Sidecar entries are inserted on first write and removed on Director task exit — same RAII pattern as `operator_notifies`. The CLI body lives in `crates/loopr/src/commands/director.rs::status`; output rendering is parallel to the `director chat` verb. Snapshot absence (Stalled / Complete / pre-spawn / waiting for the budget) renders as `director: not running (plan is <status>)`.

## IPC and daemon-startup timeouts

Every wait that could hang on a peer or on disk is bounded. Defaults live on `TransportSection::default()` in `crates/loopr/src/config.rs`; operators override per-target via `.loopr/config.yml`:

```yaml
transport:
  client-request-secs: 10    # IpcClient::request_impl wall-clock cap, but for plan.amend
  server-idle-secs: 15       # handle_client read silence (pinned Sleep, not reset on broadcasts)
  server-write-secs: 10      # framed.send response + broadcast paths
  daemon-startup-secs: 60    # build_context (Store::open + worktree::reconcile)
```

When a budget elapses, the relevant call returns an error and the path logs a `warn!` with the breached duration. Operator grep patterns:

- `request timed out after` — client-side `LooprError::ClientIo` from `request_impl`
- `server idle timeout exceeded` — server-side read-idle in `handle_client`
- `server write timeout exceeded` — server-side stuck-send in `handle_client` (response or event)
- `exceeded Ns startup budget` — `LooprError::DaemonStartup` from the `bound_startup` wrapper around `build_context`

Design doc: [`docs/design/2026-05-09-ipc-timeouts.md`](../../docs/design/2026-05-09-ipc-timeouts.md).

## The trace

Each daemon process writes `trace.jsonl` into its run directory: every model call (`llm`), every handoff between stages (`llm::StageRun`), every check, and every tool call and file of an attempt (`agents`). `DaemonContext` holds the writer and builds the `CallContext` of each role (`daemon/context/calls.rs`).

`loopr logs trace [--run <process-id>] [--work <id> [--attempt <n>]] [--full]` reads it. `telemetry` finds and parses the trace; `logs/trace.rs` renders the timeline as a pure function of the lines. A terminal, or `-o text`, gets the timeline; a pipe, or `-o json`, gets the lines unchanged; `-o yaml` gets them as YAML documents. Without `--run` it takes the newest run of the target that has a trace, because client commands make run directories without one.

**System-prompt elision via Anthropic prompt caching:** the system block now ships with `cache_control: { "type": "ephemeral" }`. Cache-creation tokens land on the first call; cache-read tokens on subsequent matching calls. Both surfaces (`llm.anthropic` and `llm.anthropic.free` spans, plus the `llm.anthropic.cache` debug event) record `cache_creation_input_tokens`, `cache_read_input_tokens`, and `cache_hit_ratio`. Below-threshold prompts no-op silently — Anthropic charges and reads the cache only above 1024 tokens (Haiku) / 2048 tokens (Sonnet+Opus 4.x).

## Summary generators

Per-record markdown digests live under `<target>/.loopr/records/<kind>/<id>/summary.md`. The renderers in `crates/loopr/src/summary/` are pure (input record + extra context = `String`); the writers atomic (write-to-temp + rename). Renderers covered: `render_bundle`, `render_work`, `render_plan(plan, &[Work], audits)`. Each has a unit test asserting required sections + post-write file existence.

A failed write logs a `warn!` in `SummaryFanout`; FSM transitions never propagate a summary error.

**Wiring status:** `WorkUpdateSink` and `PlanUpdateSink` ship alongside `BundleUpdateSink`. The `SummaryFanout<S>` decorator (in `crates/loopr/src/daemon/summary_fanout.rs`) implements all three sink traits and writes the matching `summary.md` after every successful inner update. Per option (c-extended) the Work-update path also re-renders the parent Plan summary so child-Work transitions are reflected without waiting on a Plan-level FSM change. `DaemonContext` constructs the fanout in `new()` and threads `&*self.summary_fanout` into every `transition_and_persist_*` call site plus the `IntegratorDeps::bundle_sink` and `ReviewerDeps::store` injections.

**Process / session digests** ship in `crates/telemetry/src/digest/`. `ProcessSnapshot` accumulates per-process counters (records, Bundle/Tick lifecycle, LLM calls + tokens + cost via `MeteredLlmClient<L>`, escalations, corruption_count). `serve_core` writes `runs/<pid>/summary.md` at graceful exit; `loopr sessions end` aggregates every per-process digest under the session and writes `sessions/<sid>/summary.md`. Both renderers emit YAML frontmatter (machine-parseable for the session aggregator) plus a markdown body. Abnormal-exit handling (panic hook + SIGQUIT) is a follow-up; the graceful-exit path is wired.

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): architectural shape
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
