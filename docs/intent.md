# Loopr Intent

**Author:** Scott A. Idler (assembled with Claude from sessions, vault notes and git history)
**Date:** 2026-12-24
**Status:** Draft, pending Scott's review of the open questions at the bottom

`vision.md` says what shape loopr has. `roadmap.md` says what order it gets built in. This doc says why loopr exists and how to decide when those two are silent. If a design doc conflicts with this one, the design doc is wrong or this doc needs an edit. Pick one, in the same change.

## Intent

A dev team in a box. I hand loopr a good plan for a repo I own. It decomposes the plan, builds the pieces in parallel, checks every piece by running it, and hands back a branch I can merge without re-reviewing every change.

The product is trust in unattended work. Speed and parallelism are side effects.

## Motivation

- A single coding agent session works. It needs me in the loop for every step, and it forgets everything between sessions.
- Agent swarms (Yegge's Gas Town, Stripe's minions) show parallel agents can build software. They also show the chaos: multiple writers, races, agents marking their own work done.
- LLMs are non-deterministic. The FSM (finite state machine) exists to put structure around that.
- An agent that says "tests pass" has proved nothing. An exit code has.
- I do not write this code. Agents build loopr, so the intent and the guardrails have to live in the repo and outlast any one session.

## The bet

- Programmatic harness around the agents. Significant, typed, tested.
- A state machine on every step keeps the agents on rails. In any state, an agent picks from the moves legal for its role, and nothing else exists.
- Each agent stays in its lane and gets a confined judgment space: decide this one thing, inside these files, with these tools.
- Many checks and balances between the lanes. LLM judges where judgment is needed, executed checks wherever a command can answer.
- Nothing ranks above verification. No role can accept work that failed a check, including the Director (the per-Plan orchestrating agent).

## The process loopr takes over

Today I run this work by hand, with a human in the loop: [From plan to release, by hand](plan-to-release.md). It works. The aim is to hand loopr a finished plan and have it do the build and the audit without me. Planning stays upstream, and I still merge.

What an agent finds in that doc:

- **The nine steps**, from Plan to Clean up. Each lists what I do, what the session does, what the agents do, what has to pass, and what comes out.
- **The gates**: which script runs at which step, and what makes it block.
- **Acceptance criteria that are run before the build**, with an example of the recorded output.
- **One change traced from plan to release**, with every point where I had to step in. Those are the points loopr has to handle without me, apart from the plan and the merge.
- **Two reviewers from different vendors disagreeing**, and what each one missed. This is the case for more than one judge.
- **A failure the process missed**: a red check that the watcher ignored, why, and the rule that came out of it.
- **90 days of usage**, by step and by model, with how it was counted. The counts do not measure whether the software is better.

## Requirements

Written as end-state assertions. A change that weakens one of these needs a design doc that says so.

- **Input is a good plan.** Loopr executes plans. Writing the plan (chat, interview, PRD) is upstream and not loopr's job. See `adr/0001-v5-executes-plans-does-not-coalesce-them.md`.
- **State lives in the store.** The FSM and TaskStore hold the truth. No agent's memory does. Each agent turn starts from a fresh context (the Ralph Wiggum loop) and reads what it needs.
- **Rust enforces, the LLM proposes.** Illegal transitions, out-of-scope writes and unmet dependencies are rejected in code. A prompt that asks nicely is not enforcement.
- **Executed proof gates acceptance.** Reviewer checks and integration validation run as subprocesses. The LLM never overrides an exit code. A check that could not run is not a pass.
- **Every Tick carries its evidence.** A Tick is a merged, validated checkpoint. Reviews, check runs and per-criterion results persist as records, so I can audit a run after the fact.
- **The integrator is deterministic.** Merging and validation call no LLM. The Cargo graph forbids the dependency.
- **Models are tiered by role, with a floor.** Sonnet implements, Opus reviews and directs. Haiku never writes or reviews code. Savings come from keeping frontier tokens off the typing, never from going below the floor.
- **Fail loud, stall visibly.** A stuck Plan stops, says why, and has a cost cap. It never burns tokens in a loop and never reports success it did not earn.
- **The operator can watch and intervene.** Status, events, cost, abort and override, on a live run.
- **A human merges to main.** Loopr lands work on `loopr/plan-<id>`. I promote it.

## What done looks like

- Loopr completes a Plan on one of my own repos (not a scaffolded toy), with reviewer checks and validation configured and green. That is the Phase 20 gate in `design/2026-07-11-verified-swarm.md`.
- Then it does it again on a different repo, and I merge the branch after reading the evidence instead of the diff.
- After that, features are earned: a new capability ships because a run failed without it, with the failing run named in the design doc.

## Non-goals

- A planning or chat front end. Upstream of loopr.
- A YAML-composable agent engine. v4 tried it and it fell flat. Still a cool idea, not this project.
- A team workflow tool. No tickets, boards or PM views. Conductor covers that niche at work.
- Running on repos I do not own, until the sandbox is hardened.
- Merging to main without a human.
- Speculative features. No design doc without a failing run, a known gap, or a coherent feature behind it.

## How to decide

When `vision.md` and the design docs do not settle a choice, ask in this order:

1. Does it get a Plan through on an owned repo with executed proof? If not, it waits.
2. Does it move a decision from prompt to code, or from opinion to exit code? Prefer that direction.
3. Does it narrow an agent's judgment space, or widen it? Widening needs a reason and a check on the far side. A move added outside the state machine counts as widening.
4. Does it keep the failure visible? A fix that hides a stall, or turns a check off, is not a fix.
5. Is it the smallest change that a failing run asked for?

Two rules for the builders (human or agent):

- A contradiction between two guardrails is a loopr bug. Fix the harness, do not swap in a more lenient model. Example: the reviewer prompt demands tests for every public function and also blocks files outside the Work's scope, so a Work that owns one source file can never pass.
- No silent patches during a gate run. A bug found on the way to the gate gets a planning doc, then a fix.

## Open questions

Nothing I have written answers these. They change what gets built next.

- Who is it for: me alone, or other people later?
- What does it replace in my own workflow: `/plan:build` in a Claude Code session, `rwl`, neither?
- Does loopr ever build loopr? Is that the long-run proof, or out of bounds?
- Is there a cost target per Plan, or only a cap?
- Other backends (cheap non-Anthropic workers, per the Ringer note)? The Sonnet floor says no for now. Permanent?
- The TUI: I still want one. What run evidence earns it?

## Where this came from

My own words, oldest first. Quotes are verbatim, typos included.

- 2026-01, the `v1` branch README, in full: "Ralph Wiggum Loopr".
- 2026-03-28, vault note `notes/loopr-overview.md`: "dev team in a box", built against "the chaotic, nondeterministic behavior" of Gas Town.
- 2026-04-14, vault note `notes/the-promise-of-loopr.md`: "The promise of Loopr isn't just faster code generation; it's the reliable, parallel execution of complex software engineering."
- 2026-06-10, session `40384023`: "the FSM idea seemed like a good idea to add some structure around the non-deterministic llm agentic flows."
- 2026-06-10, same session: "I want a dev team in a box that once you give it a good plan (PRD), it decomposes it and handles the build". Also: "Part of the problem is figuring out how to provide the context and intent and guardrails long and consistently enough to guide the buildout. I am not writing any of this code."
- 2026-07-12, session `e8f1b4e6`: "provide significant programmatic harness around the agents and let them have confined judgement spaces. and then many checks and balances and LLM judges to make sure the process goes through." Also: "I would like to really start getting this thing running for real."
- 2026-07-11, `design/2026-07-11-verified-swarm.md`: "Because the gate is an opinion, real work was never trusted to it."
- 2026-07-15, session `eeb90e32`: "either get this harness up and running or advise me that the path forward to victory is shut and I should abandon this project."
- 2026-12-24, session `f18617ee`: "NEVER code with Haiku."
