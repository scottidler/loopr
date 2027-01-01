# Roles and States

**Author:** Scott A. Idler
**Date:** 2026-04-20 (Reactor rename: 2026-04-30)
**Status:** Reference (canonical, not a design doc)

This doc is the single source of truth for what each Role in v5 is, what
code actually performs it, and which FSM edges it is allowed to take.
It is a reference, not a proposal: every decision here is locked by
[`docs/vision.md`](vision.md) and the domain-crate FSM tables. If you
find a contradiction between this doc and either of those sources, the
source wins; fix this doc.

## Summary

v5 has **seven named Roles** and **two FSMs** that reference them. Roles
are not all the same kind of thing: some are LLM agents running Ralph
loops, one is an LLM agent without a loop, some are deterministic Rust
code, one is the daemon itself. Lumping them together as "agents" is a v4 habit
that confuses architectural discussion; this doc untangles it.

A Role is an **agent** when a model in it writes prose or makes a
judgment that another Role acts on. It needs neither a loop nor tools.

Three properties define what a Role actually is:

1. **Kind.** LLM Ralph loop, LLM calls without a loop, deterministic
   code, or daemon-internal.
2. **Owner.** The crate that holds the code performing the Role.
3. **FSM authority.** Which transition edges the Role appears on in
   `PlanStatus` and `WorkStatus`.

The canonical decision-resolving exchange around the `Reviewer` role
lives in the "How Reviews Flow" section below, so it never has to be
re-litigated.

## The Seven Roles

Defined in `crates/domain/src/role.rs`:

```rust
pub enum Role {
    Reactor,
    Integrator,
    Implementer,
    Reviewer,
    Researcher,
    Decomposer,
    Director,
}
```

Grouped by what actually performs them at runtime:

| Role        | Kind                      | Owner crate     | In First Gate? |
|-------------|---------------------------|-----------------|----------------|
| Reactor     | Daemon-internal routing   | `loopr`         | Yes            |
| Integrator  | Deterministic Rust code   | `integrator`    | Yes            |
| Decomposer  | LLM calls, no loop        | `decomposer`    | Yes            |
| Implementer | LLM Ralph loop            | `agents`        | Yes            |
| Reviewer    | LLM Ralph loop            | `agents`        | Yes            |
| Researcher  | LLM Ralph loop            | `agents`        | No (deferred)  |
| Director    | LLM loop with a history   | `agents`        | No (built since) |

"First Gate" tracks [vision.md §First Gate](vision.md#first-gate) and
[§Explicitly Not in First Gate](vision.md#explicitly-not-in-first-gate).
The Researcher exists as a `Role` variant and has no running code yet.
The Auditor has running code and is no `Role` variant, because it
authorizes no FSM edge. It has its own section below.

### Reactor

The **daemon itself**. Not an LLM agent, not a sub-agent, not a Ralph
loop. When `loopr` is running as a daemon, the reactive event loop in
`crates/loopr` holds the `Reactor` role and uses it to authorize
the deterministic, forward-moving edges in both FSMs.

- Examples of Reactor-authorized moves:
  - All dependencies satisfied → `Work: Pending -> Ready`
  - Implementer returned a Bundle → `Work: InProgress -> InReview`
  - Reviewer returned `Verdict::Reject` → `Work: InReview -> InProgress`
  - No active sessions remain on an Integrated Work → `Work: Integrated -> Done`
  - All child Works ended → `Plan: Active -> Auditing`
  - The audit has no open blocking finding → `Plan: Auditing -> Complete`
  - A parent Plan goes Superseded → cascade child Works to `Superseded`
- Why it shows up as a `Role` variant at all: `#[derive(Fsm)]`
  requires every edge to be authorized by a `Role`. Giving the daemon
  its own Role lets the deterministic routing layer fire transitions
  through the same type-checked API as any LLM-backed actor, instead
  of a "FSM bypass" escape hatch.
- It is **never** an LLM agent. If you catch yourself reasoning about
  "what the Reactor would decide," you are asking the wrong
  question. Reactor decisions are mechanical consequences of
  TaskStore state, not an LLM's opinion. The name change from
  `Coordinator` (ADR-0002) was specifically to remove the
  agent-flavored connotation.

### Integrator

A **deterministic Rust crate** (`crates/integrator`). Not an LLM agent.
Its Cargo manifest mechanically forbids an `llm` dependency.
[vision.md §integrator](vision.md#integrator) makes this an
architectural property, not a convention.

- What it does: takes accepted Bundles, merges onto the per-Plan
  integration branch, runs validation, and on success publishes a
  `Tick` record.
- FSM edges it authorizes:
  - `Work: InReview -> Integrated` (Reviewer approved, Bundle merged)
- `Integrated -> Done` is **not** an Integrator edge. Session state
  lives in `agents` + the daemon loop, so the "no active sessions"
  guard on that edge is a Reactor-only concern; Integrator has
  no visibility into it.
- Same code, same inputs, same base commit → same Tick SHA or the
  same typed `IntegrationError`. No LLM opinions involved.

### Decomposer

An **LLM agent without a loop**. It writes the brief that each
Implementer builds from, so its prose decides what gets built. For a
goal it also chooses the Works, their dependencies and their criteria.
For a planning doc, code takes those from the phases. It has no tools,
and code checks every reply. Defined in `crates/decomposer` with two
entry points:

```rust
fn plan(goal: &Goal, ctx: &mut Context) -> Result<Plan>;
fn decompose(plan: &Plan, ctx: &mut Context) -> Result<WorkDag>;
```

- FSM edges it authorizes: **none.** The Reactor completes a Plan, and
  only after its audit.
- Until 2026-12-27 this doc said "a function, not an agent". That was
  about its shape, and the shape stays: v4 ran it through the agent
  harness, and that added nothing. A future `Strategy` trait pluggable
  by config is the escape valve, not an agent loop.

### Implementer

An **LLM Ralph loop** in `crates/agents`:

```rust
fn run_implementer(work: &Work, deps: &Deps<...>) -> Result<Bundle>;
```

- Writes code in a sibling worktree, iterates until it produces a
  Bundle it is willing to submit, or hits a retry-strategy exhaustion.
- FSM edges it authorizes:
  - `Work: InProgress -> Blocked` *(shared with Reactor)*: "I am
    stuck and need intervention"
  - `Work: InProgress -> InReview`: "I am done; please review"
- The Implementer does **not** return itself to `Ready`
  mid-flight. If stuck, it goes `Blocked` (with a reason, once Stage 7
  adds `blocked_reason`); only the `Reactor` can reset via the
  override table. This is deliberate: `Blocked` with a reason is more
  informative than silently re-queuing.

### Reviewer

An **LLM Ralph loop** in `crates/agents`:

```rust
fn run_reviewer(bundle: &Bundle, deps: &Deps<...>) -> Result<Verdict>;
```

- Inspects a Bundle and returns a typed `Verdict` (approve / reject,
  with rationale). It is a **pure inspector**.
- FSM edges it authorizes: **none.** The Reviewer does not
  transition Work state directly.
- See "How Reviews Flow" below for why this role is structured this
  way and why an `Approved` state was rejected.

### Researcher

An **LLM Ralph loop** in `crates/agents`:

```rust
fn run_researcher(query: &Query, deps: &Deps<...>) -> Result<Finding>;
```

- Answers a typed question about the target repo (usually: "does a
  tool exist for X," or "which module already handles Y"); returns a
  `Finding` record that a caller can attach to a Plan, Spec, or Work.
- FSM edges it authorizes: **none.** Researcher emits artifacts, not
  state changes.
- Deferred from First Gate. No current run requires it; a stuck
  Implementer can escalate to the advisor retry strategy instead.

### Director

An **LLM agent** in `crates/agents` (`run_director`), one per live Plan.
It polls the store, and on each pass it sees the state of its Plan and
answers with typed orders (`DirectorAction`). It keeps a history between
passes, so it is no strict Ralph loop.

- What it does:
  - orders the next attempt of a Blocked Work, with guidance for the
    Implementer, after it has read the log of a failed one if it wants to
  - accepts Reviewed Bundles that wait for a decision
  - assigns a Ready Work that the Reactor has missed
  - answers a phase that asks for a file outside its list
  - gives up when it cannot go on, and the Plan becomes `Stalled`
- What it does not do: split a Plan again, or supersede or abandon
  anything. The FSM grants the edges, and no `DirectorAction` uses them.
- FSM edges it authorizes: see the tables below. The daemon also runs
  the operator's overrides (`loopr plan override`, `loopr work override`)
  under this Role.

### Auditor

The **LLM agents of the final audit**, in `crates/agents` (`auditor.rs`).
They run when every Work of a Plan has ended and compare the merged
branch with the plan. Not a variant of `Role`.

- Who looks: one model goes through the plan sentence by sentence, and
  another one looks at the whole branch in one go. The user can switch on
  Codex for the second look. When Codex cannot run then, the other model
  takes its place, and the audit is degraded.
- What comes out: a saved `Audit`. A finding needs a proof, a script that
  loopr runs on the code from before the Plan and on the merged branch.
- One of them also checks the new words that the Director can give an item
  of a planning doc: whether the plan still keeps its promises. Loopr
  applies them only when everybody who was asked says so.
- FSM edges it authorizes: **none.** The Reactor reads the `Audit` and
  completes the Plan, orders a Work that repairs it, or stalls the Plan.
- With `audit.enabled: false` nobody looks, and the record says so. After a change to the plan that no reviewer has seen, the Plan stalls instead.

## The Two FSMs

`PlanStatus` and `WorkStatus` are the two that name Roles most. The
tables below are copies: the `#[fsm(...)]` attribute in the source wins.

### `PlanStatus`

Eight variants, terminal set `{Complete, Superseded, Abandoned}`.
Canonical source: `crates/domain/src/plan.rs`.

**Transitions:**

| From     | To         | By                |
|----------|------------|-------------------|
| Draft    | Pending    | Reactor           |
| Draft    | Active     | Reactor           |
| Draft    | Superseded | Reactor, Director |
| Draft    | Abandoned  | Reactor, Director |
| Pending  | Active     | Reactor           |
| Pending  | Superseded | Reactor, Director |
| Pending  | Abandoned  | Reactor, Director |
| Active   | Auditing   | Reactor           |
| Active   | Stalled    | Director, Reactor |
| Active   | Superseded | Reactor, Director |
| Active   | Abandoned  | Reactor, Director |
| Auditing | Complete   | Reactor           |
| Auditing | Active     | Reactor           |
| Auditing | Stalled    | Director, Reactor |
| Auditing | Abandoned  | Reactor, Director |

**Overrides:**

| From    | To        | By       |
|---------|-----------|----------|
| Active  | Draft     | Director |
| Pending | Draft     | Director |
| Stalled | Active    | Director |
| Stalled | Abandoned | Director |

### `WorkStatus`

Ten variants, terminal set `{Done, Superseded, Abandoned}`. Canonical
source: `crates/domain/src/work.rs`.

**Transitions** (see `hierarchy.md` for full per-edge rationale):

| From       | To         | By                   |
|------------|------------|----------------------|
| Draft      | Pending    | Reactor              |
| Draft      | Ready      | Reactor              |
| Draft      | Superseded | Reactor, Director    |
| Draft      | Abandoned  | Reactor, Director    |
| Pending    | Ready      | Reactor              |
| Pending    | Blocked    | Reactor              |
| Pending    | Superseded | Reactor, Director    |
| Pending    | Abandoned  | Reactor, Director    |
| Ready      | InProgress | Reactor              |
| Ready      | Blocked    | Reactor              |
| Ready      | Superseded | Reactor, Director    |
| Ready      | Abandoned  | Reactor, Director    |
| InProgress | Blocked    | Reactor, Implementer |
| InProgress | InReview   | Implementer          |
| InProgress | Superseded | Reactor, Director    |
| InProgress | Abandoned  | Reactor, Director    |
| Blocked    | Ready      | Reactor, Director    |
| Blocked    | Superseded | Reactor, Director    |
| Blocked    | Abandoned  | Reactor, Director    |
| InReview   | InProgress | Reactor              |
| InReview   | Integrated | Integrator           |
| InReview   | Superseded | Reactor, Director    |
| InReview   | Abandoned  | Reactor, Director    |
| Integrated | Done       | Reactor, Director    |
| Integrated | Superseded | Reactor, Director    |
| Integrated | Abandoned  | Reactor, Director    |

**Overrides:**

| From       | To       | By       |
|------------|----------|----------|
| Ready      | Done     | Reactor  |
| InProgress | Ready    | Reactor  |
| InProgress | InReview | Reactor  |
| InReview   | Ready    | Reactor  |
| InReview   | Blocked  | Reactor  |
| InProgress | Blocked  | Director |

Notable edges explained:

- `Ready -> Done` (Reactor, *override only*): the "no-op Work"
  bypass. Exists for (a) Works whose AC was already satisfied by
  concurrent commits before they started; (b) test/recovery
  bootstrap. Lives in the overrides table rather than transitions,
  so callers must use `Work::override_status(Done, Reactor)`
  explicitly; a stray `Work::transition(Done, Reactor)` from
  `Ready` is a typed error. Structural enforcement of "no AC
  skipping on the normal path."
- `Integrated -> Superseded`: present so a cascade from a superseded
  parent `Plan` does not fail mid-integration with
  `FsmError::NoTransition`. Every non-terminal state has a path to
  every terminal state.
- `InProgress -> InReview by Implementer` is the **only** Implementer-
  authored transition; the "submit" action is the Implementer's single
  state-changing authority.

## How Reviews Flow

The review pipeline has three actors, not one. This is the design
point most likely to be re-proposed ("why doesn't Reviewer just
transition the Work?"), so the resolution lives here.

**Flow:**

1. Implementer produces a `Bundle` and fires
   `Work: InProgress -> InReview`.
2. Reactor (daemon) notices the `InReview` state and kicks off
   `run_reviewer(bundle, ...)`.
3. Reviewer returns `Result<Verdict>`. The `Verdict` is a typed
   artifact persisted to the TaskStore; it is **not** an FSM edge.
4. Reactor reads the `Verdict`:
   - `Verdict::Reject` → Reactor fires
     `Work: InReview -> InProgress`.
   - `Verdict::Approve` → Reactor hands the Bundle to the
     `integrator` crate.
5. Integrator performs the merge and, on success, fires
   `Work: InReview -> Integrated`.
6. Reactor fires `Work: Integrated -> Done` once the
   post-integration guard (no active sessions) is satisfied.

**Why Reviewer has no FSM edges:**

- Separation of concerns. Reviewer is an LLM doing semantic analysis
  ("is this code good?"). Integrator is deterministic Rust doing a
  mechanical operation ("does this merge cleanly and pass validation?").
  These failure modes are different and so are the recovery paths.
- Artifacts over state. The `Verdict` is a persisted record with
  rationale; `Approved` as a state would carry no information beyond
  "run_reviewer returned Ok(Verdict::Approve)" and would be duplicated
  in the Verdict record anyway.
- Routing layer stays deterministic. Keeping the Reactor as the
  sole router between LLM opinion and mechanical action means the
  state machine advances in one place, not two.

**Why no `Approved` state between `InReview` and `Integrated`:**

Considered and rejected. An `Approved` state would exist only for the
milliseconds between "run_reviewer returned Approve" and "Integrator
picked up the Bundle." It adds an 11th variant, an extra matrix of
FSM tests, and a micro-state that persists no information the Verdict
record does not already carry. If the "approved but not yet merged"
window grows big enough to need its own state (e.g. Stage 8's
merge-conflict-resolution queue), earn it then with a design doc that
actually needs it.

## Why Reactor and Director are Both Roles

This question recurs because v3 had only one top role (named
`Coordinator` then), v4 split off Director as a new judgment-plane
agent and demoted the original Coordinator variant to mean "the
daemon's mechanical edges only," and v5 has now renamed that
daemon-only variant to `Reactor` (ADR-0002) so the agent-flavored
name does not invite re-confusion. The short answer: Reactor and
Director serve disjoint purposes.

- **Reactor** is the deterministic routing layer. Every edge it
  authorizes is a mechanical consequence of TaskStore state plus agent
  outputs. No LLM judgment is ever involved in whether a Reactor
  transition fires.
- **Director** is the escalation layer, and is an LLM agent. Its job
  only exists when routine progress has broken down: a Plan needs to
  be re-decomposed, a Work is irrecoverably stuck, an entire objective
  needs to be abandoned. These are judgments, not mechanical
  consequences.
- Several edges appear in both Role lists (e.g.
  `Plan: Active -> Abandoned by (Reactor, Director)`). That is not
  redundancy: Reactor fires the edge in the routine cascade case
  ("parent Plan marked Abandoned, mechanically cascade to child
  Works"); Director fires the same edge in the escalation case ("this
  Plan is not recoverable, abandon it"). The FSM grants them both
  because either actor can legitimately reach that state; the calling
  context determines which actor does so in practice.

The alternative, collapsing Director into Reactor (or letting one
name authorize both deterministic and LLM-driven edges), was rejected
because it would force the daemon to hold LLM-agent identity for the
escalation edges. The current split keeps the daemon's routing logic
free of LLM opinions and confines LLM-driven state resets to a named,
observable actor.

## Adding a Role or a State

Additions are cheap if they respect the existing categorization.
Guidelines for future stages:

- **A new Role** should have a clear `Kind` from the taxonomy above
  (LLM Ralph loop, LLM calls without a loop, deterministic code,
  daemon-internal). If
  it does not fit, the taxonomy needs revisiting before the Role is
  added. Do not invent a fifth Kind silently.
- **A new status variant** must have at least one "in" edge and,
  unless terminal, a path to every terminal state. This invariant is
  what keeps cascade transitions from dying mid-flight with
  `FsmError::NoTransition`.
- **A new FSM edge** must pick an authorizing Role from the seven.
  Do not add new Role variants just to author a new edge; prefer
  reusing an existing Role unless the new one represents a genuinely
  different actor kind.
- **A new record kind's FSM** follows the `PlanStatus` / `WorkStatus`
  pattern: `#[derive(Fsm)]` with `role = crate::Role`, a `terminal`
  set, a `transitions(...)` block, and an `overrides(...)` block.
  Document rationale in a per-record design doc under
  `crates/domain/docs/design/`, not in this reference.

## See also

- [vision.md](vision.md): architectural shape; canonical for the
  distinction between LLM-calling and non-LLM crates.
- [`docs/adr/0002-rename-role-coordinator-to-reactor.md`](adr/0002-rename-role-coordinator-to-reactor.md):
  rationale for the `Coordinator` → `Reactor` rename.
- [`crates/domain/CLAUDE.md`](../crates/domain/CLAUDE.md): scope
  rules for the crate where the FSMs live.
- [`crates/domain/docs/design/2026-04-20-hierarchy.md`](design/2026-04-20-hierarchy.md):
  `WorkStatus` design, the source for the 10-state table above.
- [`crates/domain/docs/design/2026-04-20-fsm-macro.md`](design/2026-04-20-fsm-macro.md):
  `#[derive(Fsm)]` contract.
- [`crates/domain/src/role.rs`](../crates/domain/src/role.rs):
  canonical `Role` enum.
- [`crates/domain/src/plan.rs`](../crates/domain/src/plan.rs):
  shipped `PlanStatus` FSM.
