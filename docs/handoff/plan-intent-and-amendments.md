# Handoff: plan the Intent section and the plan amendments

Branch: main

Written 2026-12-31. Nothing of this is built, and no planning doc exists for it.

Scott's order, word for word: "create a plan to do what you suggested. no changes to intent or goals, those bubble up to the human".

## Next action

Write **one planning doc** with `Skill(plan:create)`: `docs/plan/<date>-plan-intent-and-amendments.md`, in `~/repos/scottidler/loopr`. Then `Skill(plan:review)`. Stop there and show Scott. Do not build.

## What the plan has to cover

1. **Intent in the plan.** A short section: why, what matters more than what, and what does not matter. loopr reads it and shows it to the Director and to the auditors.
2. **Amendments.** When the Director finds that the plan is the cause, it writes the exact change and its proof, and no longer only a question. A model of another vendor checks the change against the Intent.
3. **Going on after an amendment.** loopr keeps the finished phases that the change does not touch, builds the others again, and audits the whole branch again. Today Scott has to edit the doc and start a new Plan, which builds every phase again.

## Scott's rule, and what it leaves open

- **Fixed:** no agent changes the Intent or the Goals. Such a change goes up to Scott, and the Plan waits. Code has to enforce it, and not only a prompt (`docs/intent.md`: "Rust enforces, the LLM proposes").
- **Settle these in the doc, and name them as questions for Scott when they stay open:**
  - **Non-goals and acceptance criteria.** Scott named only the Intent and the Goals. I had suggested that these two go to him as well, because dropping a criterion is the easiest way to hide a failure.
  - **Design and phases.** I had suggested that he approves these too at first, and that an agent may do it alone once he has accepted enough of its changes as they were. His sentence can also mean that an agent may change them from the start.
  - **A goal that hides in the design.** In `riki`, the Architecture section and the table of API texts repeat a goal. Who decides that a change there is not a change of the goal?
  - How he answers: a command, or an edited doc that loopr reads again. There is no way today.

## Read first, in this order

1. `docs/intent.md`, all of it. "How to decide" says that work that does not get a Plan through on an owned repo waits. The doc has to answer that: `riki` stalled because of its plan.
2. `docs/plan/2026-12-27-current-models-and-repairs.md`: "Part 2: The Director after a failed repair", and "The whole repair loop with paid models" with its result. Its non-goals exclude a change to the text of a Plan, so the new doc has to say that it replaces that. `docs/plan/2026-12-26-plan-to-trusted-branch.md` says the same under its non-goals: "Only I change the plan."
3. The case: `~/.local/share/loopr/evidence/riki-loop-20261231`. The question of the Director is `stalled_reason` in the last line of `target/.loopr/taskstore/plans.jsonl`, and both answers are under `directions` in `audits.jsonl`. Read only.
4. The plan that failed: `~/repos/scottidler/riki/.wt/rust-hardening/docs/plan/2026-12-27-git-output-and-hidden-characters.md`.
5. `docs/deferred-roadmap.md`, 2.2 "Re-decomposition vocabulary": what a doc about this has to define.
6. `docs/adr/0001-v5-executes-plans-does-not-coalesce-them.md`: writing a plan is not loopr's job. An amendment touches that line.

## Where the code is

- Reading a doc: `crates/decomposer/src/doc.rs`, `frame.rs`, `goals.rs` and `binding.rs` (`binding_sentences`). I did not check what loopr does today with a heading called "Intent". Find out first.
- The answer `design`: `DirectionAnswer::Design`, `crates/loopr/src/daemon/runner/audit/step.rs` (`next_step`), `direct.rs`, and the prompt `crates/context/prompts/agents/director/direction.pmt`.
- States: `crates/domain/src/plan.rs` and `work.rs`. `Superseded` exists in both. Nobody has checked that a finished Work can be replaced.
- The plan template: `plugins/plan/skills/create/template.md` in `tatari-tv/tatari-skills`. That is a repo of the company, with its own PRs, and other people use the template. So loopr should accept an Intent and not demand one until that is settled.

## What was found out already

- **v3 and v4** (branches `v3`, `v4`; read them with `git show v4:<path>`):
  - Four levels, Plan -> Spec -> Phase -> Work. The Plan had the "what", the Spec the "how": `resources/decompose/spec/template.md`.
  - Going upward: `docs/design/2026-03-30-semantic-bubble-up-wiring.md`. It stops at the Plan ("can't revise above Plan") and asks for help. The reason of the failure goes into the next prompt, and the number of times is limited.
  - The Director's actions `revise-work` and `re-decompose`: `src/agents/director/actions.rs`. `Superseded` against `Abandoned`: `docs/design/2026-04-14-superseded-state-and-goal-complete.md`.
  - **Keep:** what against how, the limit, the reason in the next prompt, `Superseded`. **Leave:** the four levels, and a Director that rewrites acceptance criteria.
  - One end-to-end success is recorded for v4, on a toy. I found no run that a redo had rescued. One bug split a plan forever (`028314a4`).
- **The rule of `/plan:build`:** a criterion may be amended only when it is a defect of the doc, with the reason and the output that proves it, and never to match the code. Search for "doc defect" in `plugins/plan/skills/build/SKILL.md` of `tatari-skills`.
- **Flaws in the plan cost a lot:** `docs/plan/2026-12-25-whitespace-comparison-run.md` has a row "Plan's-fault failures, of 7" in its result tables. The builders failed all seven, loopr and `/plan:build` alike.
- **From the vault** (opinions, no measurements), by `mcp__oracle__note_read`:
  - `notes/claude-codes-new-intent-md-what-is-it.md`, and its source https://claude.com/blog/the-ai-native-sdlc-playbook: problem, outcome, affected users, constraints, open questions. The owner approves it.
  - `notes/the-ai-failure-mode-nobody-warned-you-about-and-how-to-prevent-it-from-happening.md`: priorities, trade-offs and failure conditions apart from the prompt.
  - `notes/structured-prompt-driven-development-spdd.md`: fix the spec first and then the code. Only a person can say whether it still fits the need.
- Nothing that I found shows that an agent can safely change its own plan. So the doc needs a trial, with its rules fixed before the first paid call. The `riki` case is recorded and can be used. It is one case.

## State

- `main` is at `f62aabbe`, one commit ahead of `origin/main` (docs only, not pushed). v0.7.26 is released and installed. Probe: `git status -sb; loopr --version`.
- **Scott has not answered the question about `riki`** (A: paths with line breaks are out of scope; B: never show what the remote says; C: a new design). I recommended A, and the Director did too. Do not take it as decided. It does not block this plan.
- I had also suggested to repair the `riki` plan by hand first and to give it the first Intent. Scott has not said yes or no to that order.
- Other work, not part of this: the networks that `docker compose` leaves behind (`docs/2026-09-18-wk-image-accumulation-cleanup.md`), and the unpushed config commit `72dd1a3` in `~/repos/scottidler/dotfiles`, which sits on top of seven commits that are not mine.
- No daemon, agent or background job of mine is running.

## Traps

- `bump release` is the push on this repo. Do not push `main` by hand.
- `plan-cleanup` keeps branches here that were merged without a PR.
- Paid runs up to $20 each are approved in `CLAUDE.md`, rule 6. The doc needs the `Approved by author:` line for each.

## Suggested skills

- `plan:create`, then `plan:review`
- `handoff` in resume mode
- `claude-api` only when a question is about how the API behaves
