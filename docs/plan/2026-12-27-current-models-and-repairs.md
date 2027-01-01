# Planning Doc: The 5.6 models, and the Director after a failed repair

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-27
**Status:** Implemented
**Review Passes Completed:** 5/5
**Crates touched:** domain, context, llm, agents, ipc, telemetry, loopr

One plan in two parts, on one branch. Part 1 is Phases 0 to 5, Part 2 is Phases 6 to 10. The parts were drafted and reviewed as two docs, and Scott wanted one (2026-12-27).

**Changed on 2026-12-28, after the trial of Phase 6 had failed.** Part 2 first had two halves: tests that are written before a repair, and the Director after a failed one. The tests did not pass their trial, and Scott kept only the Director. Phases 7 to 10 are new. The design of the tests is in `1f704b7a`, and their result is under Phase 6.

## Summary

### Part 1: The 5.6 models

Sonnet and Opus go to 5.6, and moving to another model that loopr has a price for is a change in the `models:` block of the config and nowhere else. The config alone is not enough today: loopr v0.7.25 stalls at its first call with 5.6. Three things that loopr does are refused by these models or read wrongly, and this plan repairs them.

### Part 2: The Director after a failed repair

When the final audit finds a defect, loopr repairs it, and the repair can break something else. Today loopr then stops, and nobody has asked why the repair failed. From now on the Director is asked. It gets everything that the audits and the repairs have left behind, says what the cause is, and then orders another repair, asks Scott about the plan, or gives up. The number of repairs has a limit.

This does not make a repair right. On one recorded case, the Director named the cause in 10 of 10 tries by the looser of two readings, and in 3 of 10 by the stricter one. The finding that it was given already said a part of it. Whether its words make the next repair better is not shown: in Phase 10 all five repairs with an answer held, and so did all five without one. All of this is one case, and no rate. One paid run has gone from a failed repair through the question, the next repair, its review and the next audit (2026-12-31). That repair did not hold either, and the Director then asked about the plan.

It is built after Part 1, because the trial had to run on the models that loopr will use.

## Problem Statement

### Part 1: The 5.6 models

#### Background

- Scott, 2026-12-27: "update the config or make the config for these models and set them to 5.6".
- loopr runs on `claude-sonnet-4-6` and `claude-opus-4-7`. A trial with 5.6 in the config stalled before the first Work.
- A draft of the switch is in this worktree, uncommitted. It is evidence of what has to change, not a decision.

#### Problem

| What breaks | Why | Known from |
|---|---|---|
| The Decomposer, the Auditor's second opinion and the Reviewer's breaks fail at once | `send_request` forces one tool. 5.6 answers with a 400 | the trial: `tool_choice: type "tool" and "any" are not supported for this model.` |
| A long attempt of the Implementer can end with a 400 | loopr shortens a conversation and keeps the newest messages. Their thinking blocks belong to the conversation before the change | the migration guide of the API, and Phase 0 |
| A reply that broke its schema can be used | the stop reason `schema_enforcement_failed` counts as `end_turn`, and `extract_tool_call` looks at no stop reason but `max_tokens` | the code |
| Replies are cut off more often | 5.6 always thinks, and thinking counts towards `llm.max-tokens` | the migration guide. The longest reply so far, without thinking, hit the limit of 20,000 |
| The config does not move the roles | every role has its own model id as default, so `models:` changes only a role that names a tier | the code |
| The cost cap does not stop a run | loopr counts a model without a price as free | `cost_micros` in `crates/telemetry/src/digest/cost.rs` |

#### Goals

- The Implementer, the Reviewer and the Decomposer run on `claude-sonnet-5-6`. The Director and the first reviewer of the audit run on `claude-opus-5-6`.
- One change in the `models:` block moves every role that does not name a model itself. It works for each model that loopr has a price for. A model without one is refused at the start, because the cost cap could not hold it.
- A reply that was refused, or that broke its schema, is never used.
- A conversation that loopr has shortened goes on.

#### Non-Goals

- A setting for effort. `medium` is the default of 5.6 and the level that the guide says to start at. Nothing measured asks for another one. Revisit when a role gets worse with 5.6 in a run.
- Beta features of the API, such as compaction on the server or `prefix_mismatch_behavior`.
- A new fallback to another model after a refusal. The audit keeps the one it has: when a reviewer cannot answer, the next one is asked.
- Support for both ways of calling a tool. The forced call goes away.
- Haiku for any role that writes or reviews code.
- What happens after a failed repair. That is Part 2.

### Part 2: The Director after a failed repair

#### Background

- The final audit compares the finished branch with the plan. What it finds goes into one Work, the repair. Then the audit looks again.
- On 2026-12-27 loopr built all four phases of a plan for `riki` at the first attempt. The audit found two defects. The repair fixed both and broke a case that had worked before. The Reviewer accepted it, the second audit caught it, and the Plan stalled.
- I repaired that by hand, and the third audit found that a hook could still pass its text off as an error of git. That gap had been there from the start, and the first audit had missed it.

What must not reach the browser is git's own error line, because it can name paths on the server:

| Input | Merged branch `1c0fee7` | loopr's repair `6b609b4` | my repair `8c5ea70` |
|---|---|---|---|
| A line of the server's hook with a carriage return, then git's own `error:` line | wrong: git's line is shown | right | right |
| A reason with a carriage return inside | right | **wrong**: the reason is cut | right |
| A local `pre-push` hook prints `! TEXT` with a carriage return, then git's own `error:` line | **wrong**: git's line is shown | right | **wrong**: git's line is shown |

#### Problem

- **After a failed repair, nobody thinks.** Code counts to 2 and stalls the Plan. The Director is not asked, and it has never seen the findings.
- **A repair that gets nowhere is never given up.** Its Work stays `Blocked` when its attempts are used up, and only the operator can move it to `Abandoned`. The running Director can retry it or stall the Plan.
- **The next repair would know no more than the first.** Its order has the open findings, and says nothing about the repair before or why it failed.
- **The one who repairs writes the only tests for the repair.** This stays so. The trial says that another writer has the same blind spot.

#### Goals

- After a failed repair, the Director says why it failed and decides: another repair with guidance, a question to Scott about the plan, or the end.
- The Implementer of the next repair reads that cause and that guidance.
- A repair that gets nowhere is given up without the operator, and the Director is asked.
- The number of repairs has a limit.

#### Non-Goals

- Tests that are written before a repair, or that are locked against the Implementer. The trial failed.
- A second mechanism beside the test suite. Scott ruled it out.
- Phases of a planning doc in parallel. Scott paused it.
- The Director overruling a finding. Only the operator does, with `loopr audit dismiss`.
- A way to change the text of a Plan, or to send an answer into it. The operator changes the plan and creates a new Plan, or repairs by hand. Replaced on 2026-12-31 by [2026-12-31-plan-intent-and-amendments.md](2026-12-31-plan-intent-and-amendments.md): the Director can write new words for items of a planning doc.
- A repair of the `riki` branch. The live test reads its commits and changes nothing there.

## Proposed Solution

### Part 1: The 5.6 models

#### Overview

- **Models:** the defaults of the tiers change, and the config loader sends every role through its tier.
- **Tool calls:** loopr offers the tool and asks for it in the message. A reply without the call is an unreadable reply, which every caller already asks again about.
- **Shortened conversations:** loopr removes all thinking blocks whenever it changes older messages.
- **Room for thinking:** `llm.max-tokens` goes up.

#### Models and config

- `ModelTiers::default()`: `claude-sonnet-5-6`, `claude-haiku-5-5`, `claude-opus-5-6`.
- **Role defaults stay concrete model ids.** They are read from `ModelTiers::default()`, so an id stands in one place in the code.
- **`Config::load` gets a lowest layer** that names the tier of every role. The user's file, the target's file and the environment are merged over it:

```yaml
llm: { model: primary }
agents:
  implementer: { model: primary }
  reviewer: { model: primary }
  director: { model: advisor }
audit:
  reviewers: [advisor, codex]
  replacement: primary
```

- `resolve_model_tiers` then turns the names into ids, as it does today.
- **The draft puts the tier names into the role defaults instead. That part is not kept.** Code that builds a config without the loader then sends the text `primary` to the API, and `AuditConfig::validate` finds no price for it. `cargo test` on the draft fails about 290 tests in `agents`, `llm` and `loopr`. A test from the per-role routing work also forbids it by name: `implementer_config_model_defaults_to_a_concrete_literal_not_a_tier_name`.
- Kept from the draft: the tier ids, the prices with their test, and the text about `models:` in the template of `loopr init`.
- `claude-haiku-5-5` rides along as `lightweight`. No role uses that tier by default.
- `MAX_REPLY_TOKENS` stays at 64,000. Its error text calls Haiku 4.5 the default `lightweight` model, and that changes.
- `llm.temperature` goes away. All three default models refuse a value that is not the default, and nothing sets it. A config that has the key is refused at load.
- **What stops the daemon at its start** when a `models:` block moves all roles. The checks exist, and the messages name the key:
  - `primary` and `advisor` are the same model: the audit needs two
  - `primary` is a Haiku
  - a role has no price, also when the audit is off. Only the models of the audit had that check before, and the implementation audit of this branch found the others missing

#### Tool calls

- `send_request` sends `tool_choice: {"type": "auto", "disable_parallel_tool_use": true}`, for strict tools and others.
- **`complete_with_tool` asks for the call itself.** It adds one sentence at the end of the user message: "Answer with one call of the tool `submit_breaks`, and with nothing else." The name comes from the tool.
  - So every caller has it, and nobody can forget it. The prompts do not change.
  - A target that ran `loopr init` has its own copies of the prompts, and those win over the new ones. A sentence in a prompt file would never reach it.
  - `opinion.pmt` and `breaks.pmt` do not say today that a tool has to be called. They relied on the force.
  - It is how loopr talks to the API and no content, so it belongs into `llm`. It says what `tool_choice` said before.
- `submit_breaks` and `answer` stay without `strict`. With it, the model leaves optional fields out (`crates/llm/CLAUDE.md`), and `submit_breaks` has some. Both callers check the input and ask again, as today.
- **A reply without the call** is `FatalReason::SchemaValidation`, as today. What its callers do with it stays. Two of them go on quietly when the tries are used up, so the paid run counts the replies without a call:

| Caller | What it does with a reply without the call |
|---|---|
| Decomposer, Works or phases | asks again, with a few free tries (`Unreadable::forgive`). Then the Plan stalls |
| Decomposer, owners of the goals | the same. Then a goal without an answer is left to the audit, and the audit is told |
| Auditor, second opinion | asks again, 2 tries in all. Then the next reviewer is asked |
| Reviewer, breaks | asks again, up to `max-requeries`. Then the first list fails the review, and a later one leaves its tests `Unclear`, which does not block |

- **Stop reasons for `complete_with_tool`:** the call counts only when the stop reason is `tool_use`.

| Stop reason | Result |
|---|---|
| `tool_use` | the call is read |
| `max_tokens`, `model_context_window_exceeded` | `Truncated` |
| `schema_enforcement_failed` | `SchemaValidation`: the caller asks again |
| `refusal` | the new `FatalReason::Refused`, with the usage. The same prompt brings the same answer, so `is_final` is true |
| `end_turn` or anything else | `SchemaValidation`, and its message names the stop reason |

- **A refusal is paid for,** so `LlmError::billed_usage` returns its usage. Without that, the cost cap would not see it.
- **What each role does after a refusal:**

| Role | After a refusal |
|---|---|
| Decomposer, Works or phases | the Plan stalls with the reason |
| Decomposer, owners of the goals | no second call. The first owners stand, and a goal without an answer is left to the audit, as in the table above |
| Implementer | the attempt ends with `ModelRefused`, as today |
| Implementer, summary | goes on without a summary, as after every failed one |
| Reviewer | the review fails with the reason. When only rules of the plan are still open, the accept stands and the rules stay without a test, because a rule never blocks |
| Auditor | the reviewer counts as one that could not look, and the next one is asked, as today. One run asks nobody twice about the same finding |
| Director | the Plan stalls with the reason. It does not start again: today it would, up to `max-restarts`, and pay for the same refusal each time |
| Director, answer about files | the Implementer's attempt ends with an error, as after every failed call of this kind |

- **`complete_free`** refuses `refusal` in the same way. Today a refused reply with some text passes as a whole answer.
- **`converse`** gets `schema_enforcement_failed` as an error of the kind `SchemaValidation`. `refusal` stays a `Turn`, because both loops handle it.

#### Shortened conversations

- A thinking block is tied to all messages before it. loopr changes older messages in two places, `Older::replace` and `Older::summary_failed` in `crates/agents/src/conversation.rs`.
- Both then remove every `thinking` and `redacted_thinking` block from all messages that are left. The guide names this as valid for a summary that keeps the newest messages. Text, tool calls and results stay.
- **A reply with only thinking adds no message.** It happens when the limit cuts the model off while it thinks, or in a tool call right after it. `Reply::new` then drops the thinking too, so nothing is left to add. The note about the limit goes into the last user message, as today for a reply whose only request was cut off. So no assistant message becomes empty when its thinking is removed.
- **`Reply::new` drops blank text,** because the API refuses it in a message. Thinking that came after it in the same reply no longer fits then, so it is dropped too.
- `Older::text` leaves thinking blocks out. Today it would give the model that summarizes up to 4,000 characters of signature for each.
- The rest of loopr keeps the rule already: the system prompt and the tools of an attempt are made once, and new text goes into a message that was not sent yet. The last user message may gain a block after a reply that added no message. No thinking block comes after it, so nothing breaks. A test pins the rule: each request of a scripted attempt starts with the messages of the one before, and only the last of those may have gained blocks.

#### Room for thinking

- `llm.max-tokens` goes from 20,000 to 32,000.
  - Over all recorded runs, 99% of the Implementer's replies had at most 8,560 tokens, without thinking. 5.6 counts up to 35% more tokens for the same text, so that is about 11,600.
  - The time limits follow from it: 860 s of silence and 1,720 s for a call. 5.6 sends a sign of life while it thinks, so a healthy call never gets near the first one.
- `LONG_REPLY_TOKENS`, what the audit sets aside before a call, goes from 4,000 to 8,000. The longest reply of the Auditor so far had 1,296 tokens, without thinking.
- `BYTES_PER_TOKEN`, with which the audit guesses the price of what it sends, goes from 3 to 2, because of the other way to count.
- `compact-at-tokens` stays at 150,000. A summary comes a little earlier than before, far below the 1,000,000 tokens that 5.6 can hold.
- The paid run of Phase 5 checks the first two numbers.

### Part 2: The Director after a failed repair

#### Overview

```
audit finds a defect -> first repair -> review -> merge -> next audit
                             |                                 |
                             v                                 v
                      given up: no merge            still a blocking finding
                             |                                 |
                             +---------> the Director <--------+
                                          |        |
                     repair with guidance +        +-> question to Scott, or the end: the Plan stalls
```

#### What is saved

The audit gets a list of the Director's answers about it, `Audit.directions`, the oldest first. The Work of a repair says which one ordered it.

```rust
pub struct Direction {
    pub findings: Vec<usize>,      // the numbers of the findings that were open
    pub red_checks: Vec<RedCheck>, // kind and command of the checks that were red
    pub cause: String,
    pub answer: DirectionAnswer,
}

pub enum DirectionAnswer {
    Repair { guidance: String, files: Vec<String> },
    Design { question: String },
    GiveUp,
}

// on Work, beside `fixes_audit`. None for the first repair of a Plan
pub direction: Option<usize>,      // its place in `Audit.directions`
```

- The answer does not say whether it was used: the Work says it. So a restart between the two writes cannot order one repair twice.
- The store writes its file before its index, and the second write can fail alone. So before a repair is ordered, loopr also looks in the file (`list_by_parent_id_in_file`). When there is a repair of the Plan that the index does not have, the Plan stalls before it orders or asks as `works_only_in_the_file` does today.
- An answer without a Work is **void** when the open findings or the red checks are not the ones that it names. A new one is asked for then. An answer for a branch that has moved is not looked at, because the next audit begins first.

#### When a repair has failed

| How it ended | Next |
|---|---|
| Merged, and the next audit finds something that blocks | the Director is asked on that audit |
| Given up (`Abandoned` or `Superseded`) | the branch has not changed, so there is no new audit. The Director is asked on the same one. Today a new round begins |

The first repair of a Plan needs no question.

#### Giving up a repair

loopr moves the Work of a repair from `Blocked` to `Abandoned` by itself, with the reason saved, when one of these is true:

| Reason | Why not another attempt |
|---|---|
| Its attempts are used up (`max-work-attempts`) | that is the limit |
| Its last two attempts failed the same way (`NoRetry::SameFailure`) | the running Director may not order another one, and stalls the Plan today |
| The Implementer asked for help | the Director of the audit knows the findings and the earlier repairs. The running one does not |
| The running Director asks for help while the repair is the only open Work | the same |

- **A cause that says nothing about the repair gives nothing up, and that is asked first,** before the table. It is read from `Work.blocked_cause`: `Environment`, `LlmError`, `GitError`, `CostCap`, `ModelRefused`, `Crashed`, `Interrupted`, `OperatorAbort`, and an `IntegrationFailed` whose kind is one of git, the disk, the store or a dirty working tree, or is not known. The Plan goes on or stalls as today, also when it was the last allowed attempt. So such a repair still needs the operator.
- **One function over the records decides it.** It is asked in two places: by the runner before it starts the running Director, for a restart, and by the running Director at the start of each pass, because the runner does not look between passes.
- The write is awaited, with the reason in the Work, and not sent off like `override_work`, which only logs its reason. The Plan then goes to its audit as after every last Work.
- **The last row** needs a check of its own where the running Director handles `need_help`, before the stall is saved. It holds only for a `need_help` of the model, while the repair is the only open Work and is `Blocked`. The limits of passes, of time and of the grace period stall the Plan as today.
- In all other cases the running Director can retry the Work, as today.
- A dismissed finding gives nothing up either. Its proof does not count in the review any more, as today.

#### The question to the Director

- **How:** a call of its own from the runner of the audit, with the tool `direct_repair`. It is no new action of the running Director, which only works while the Plan is `Active`.
- **Who:** the model of `director.model`, Opus 5.6 by default. It has to have a price, as the models of the audit do: the start of the daemon refuses one without.
- **What it gets:** the plan, the findings of all rounds with their scripts and output, the red checks, what changed between the audits, how each attempt of a repair that was given up has ended, the earlier answers, and how many repairs are left.
  - **What changed** is the diff between the audited commits of each round and the next. So a repair by hand is in it too, as in the trial, where the second repair was one.
  - **A given-up attempt** has its cause, its reason and the issues of its review. The diff of its last Bundle is there when the commit still exists. If not, a line says so.
- A diff above `audit.diff-byte-cap` is replaced by the list of its files, as in the audit.
- **What it answers:** the `cause` first, so that it has to say why the repair failed before it chooses. Then exactly one of:

| Answer | More fields | What loopr does |
|---|---|---|
| `repair` | `guidance`, and `files` that the repair needs beyond those of the last one | orders the next repair |
| `design` | `question` | stalls the Plan with the cause and the question |
| `give-up` | none | stalls the Plan with the cause |

- **`files`:** in `riki` the function was one place and the cause another. A repair may only change files that a Work of the Plan had, and test files. That rule stays, and `files_for` in `audit/fix.rs` already has it. An answer that names another file does not count, and the refusal says so. The Director can then choose `design`. When a finding itself needs a file that no Work had, no repair can be ordered at all. The Plan then stalls before the call, with the reason that it has today.
- An answer that does not count, or that cannot be read, is asked for again with the reason, 3 calls in all. Then the Plan stalls and says why. A refusal of the model stalls it at once.
- **The answer is saved before loopr acts on it.** A restart does not ask again. When it cannot be saved, or only halfway, the Plan stalls and loopr does not ask again by itself: a restart of the daemon reads what there is.
- Known limit: a call that the time limit or the end of the daemon cuts off is paid for, and its cost is not in the audit. The calls of the audit itself have the same limit today.
- **The prompt** is the one of the trial (`prompts/director-system.md` in its evidence folder), without its sentences about tests that are written before the repair. Instead it says that `guidance` names the inputs that the Implementer has to test, the neighbouring ones included.
- **Money:** a new `ReviewerJob::Direction`. The call counts towards `audit.max-cost-usd`. It is no look at the branch, so it does not count as one where the audit asks who has looked. One that cannot be paid stalls the Plan, and is asked after a higher limit and a revival.

#### What the next repair is told

- The order begins with the cause and the guidance, before the findings, under a heading that says whose words they are. The rest is as today: the findings with their proofs, and the demand for a test of each one.
- The Reviewer sees them too, because it reads the same order.
- The first repair has neither.

#### `design` and `give-up`

- The stall shows the cause, the question, the open findings, and the three things that work today: change the plan and create a new Plan, repair the branch by hand, or dismiss the finding. Since [2026-12-31-plan-intent-and-amendments.md](2026-12-31-plan-intent-and-amendments.md) there is a fourth: new words for the plan.
- The status stays `Stalled`. A new status would mean the same.
- A revival without one of the three stalls again at once, without a new call.
- `design` did not come up in the trial: all ten answers were `repair`. It is built, because the Director needs another way out than a repair, and nobody has measured when it is chosen.

#### When something changes in between

- The Director works for minutes. Before its answer is saved, loopr checks under the locks that hold for the order of a repair today that the audit and the tip of the branch are the ones that it saw.
- If not, the answer is dropped, its cost is kept, and the next step is decided again. The same is checked before each further call, and when no answer counts.

#### The limit

- `audit.max-repairs`, default 3, replaces `audit.max-rounds`: one repair without a question, and two that the Director orders. 0 means that nothing is repaired.
- It counts the Works of the Plan that repair an audit, merged or given up. Repairs by hand do not count.
- `audit.next-round-cost-usd` replaces `audit.second-round-cost-usd`, with the same default of $3. It is what has to be there for the audit after a repair:
  - The first audit leaves it, as today, unless `max-repairs` is 0. A later audit may spend everything that is left, because it is the one that the money was kept for.
  - No repair is ordered and no question is asked with less than that left. The question may only use what is above it. If the money is short, the Plan stalls and names `audit.max-cost-usd`. After a higher limit and a revival it goes on, with a saved answer when there is one.
- Two limits for the same thing would contradict each other, so both old keys go away. In a target's config they are refused, and the message names the new key. In the user's config an unknown key makes loopr skip the file with a warning, and the warning names the new key too.
- `audit.max-cost-usd` stays at $10 for the whole Plan. The three rounds of `riki` cost $4.67 on the old models. When the money is gone, the Plan stalls and says so, as today.

#### The next step

`next_step` stays a function of the records and the tip of the branch. The rows before these do not change: an open Work, no audit, an unfinished one, a clean one, a branch that has moved. This is for a finished audit that blocks, on an unmoved branch. The first row that fits decides:

| # | Records | Step |
|---|---|---|
| 1 | the last answer has no Work, is not void, and is `design` or `give-up` | stall with its text |
| 2 | `max-repairs` are used up | stall |
| 3 | less than `next-round-cost-usd` is left | stall |
| 4 | the last answer has no Work, is not void, and is `repair` | order that repair |
| 5 | the Plan had a repair before | ask the Director |
| 6 | anything else | order the first repair |

- A merged repair always moves the branch, so the next audit begins before this table is asked. If somebody has set the branch back, the repair counts as a failed one.
- A finding that is dismissed after a `design` makes the answer void. What is still open goes to the Director again. When nothing is open, the audit is clean and the Plan completes, as today.
- **A revival with a red check runs the checks once more, before this table.** Today that happens only where the Plan would stall, and rows 4 and 5 would order or pay for a check that is green by now. It happens at the start of each run of the audit, so also after a repair was given up and after a restart of the daemon: one that ends while the checks run would otherwise lose the revival. That costs no model call.

### Implementation Plan

Phases 0 to 5 build Part 1.

#### Phase 0: Ask the API
**Model:** opus
- A throwaway script outside the repo. It takes recorded requests from the trace of `riki-run-20261227` and changes the model, the tool choice and the last sentence. Its results go into this doc. No code of loopr changes.
- Questions, for `claude-sonnet-5-6` and `claude-opus-5-6`:
  1. Does the key reach Opus 5.6? It needs 30 days of data retention on the account.
  2. How often does `auto` bring the call? 10 tries for each of the five tools: `submit_decomposition`, `submit_phases`, `submit_owners`, `answer`, `submit_breaks`. Each with the model that uses it. A tool without a recorded request gets one that the product's code renders.
  3. Is a conversation with a changed older message refused? This is the control: without a refusal the third question proves nothing.
  4. Does the same conversation go on after all thinking blocks are removed? For both ways in which loopr shortens it.
- Runs on the author's yes. It costs money.
- Approved by author: standing approval in CLAUDE.md, the API questions, capped at $10 (2026-12-27)
- **What a bad answer changes.** In each case the build stops:
  - Opus 5.6 is not reachable: the retention of the account is Scott's decision.
  - Fewer than 9 of 10 calls for one tool: the structured output of the API takes its place (Alternative 1), and this doc changes first.
  - The control is not refused: Phase 3 has no proof, and the question has to be asked in another way.
  - A cleaned conversation is refused: the summary replaces all messages (Alternative 3).
- **Success criteria:** the answers are in this doc, with their counts. At least 9 of 10 calls for each tool, a 400 for the control, and a 200 for both cleaned conversations.

##### Results

Asked on 2026-12-28. Every pass rule is met. There were 130 requests, no outage and no repeated try, for $5.96 of the $10. Scripts, rules and raw answers: `~/.local/share/loopr/evidence/api-questions-20261227`.

**1. Reach.** Both models answer with a 200. The account can use Opus 5.6. A forced call gets a 400 from both, with the text from the trial.

**2. `auto` with the sentence.** A try counts when the stop reason is `tool_use` and the reply has exactly one call, of the asked tool:

| Tool | Model | Requests from | Calls | Output tokens | Tries with thinking |
|---|---|---|---|---|---|
| `submit_decomposition` | Sonnet 5.6 | loopr v0.7.25 against a local endpoint, 2 goals | 10 of 10 | 1,845 to 4,056 | 10 |
| `submit_phases` | Sonnet 5.6 | the trace, 2 requests | 10 of 10 | 901 to 8,030 | 7 |
| `submit_owners` | Sonnet 5.6 | the trace, 1 request | 10 of 10 | 941 to 2,116 | 1 |
| `submit_breaks` | Sonnet 5.6 | the trace, 7 requests | 10 of 10 | 418 to 6,221 | 10 |
| `answer` | Opus 5.6 | the trace, 2 requests | 10 of 10 | 284 to 814 | 9 |
| `submit_breaks`, only recorded | Opus 5.6 | the same 7 | 10 of 10 | 271 to 5,316 | 8 |
| `answer`, only recorded | Sonnet 5.6 | the same 2 | 10 of 10 | 275 to 1,008 | 6 |

- No reply had text beside the call, and none was cut off at the recorded limit of 20,000.
- Every input had the required fields and types of its schema, also for the two tools without `strict`. Whether the callers would accept the content was not checked.
- The two extra rows are for a config with `reviewer: advisor`, as the `riki` run had, and for `audit.replacement`.

**3 and 4. A shortened conversation.** Each model worked on two recorded Works of the Implementer, `wk-g3bxv` and `wk-en4oq`, with real tool results from a copy of the repo. After 6 rounds (13 messages) the script shortened the conversation by the rules of `Older`. The summary was written by the model itself.

| Request | Expected | Sonnet 5.6 | Opus 5.6 |
|---|---|---|---|
| The conversation unchanged | 200 | 2 of 2 | 2 of 2 |
| Control: summary, thinking kept | 400 | 2 of 2 | 2 of 2 |
| Control: old results removed, thinking kept | 400 | 2 of 2 | 2 of 2 |
| Summary, all thinking removed | 200 | 2 of 2 | 2 of 2 |
| Old results removed, all thinking removed | 200 | 2 of 2 | 2 of 2 |
| One more round after each of the last two | 200 | 4 of 4 | 4 of 4 |

- The text of the 400: "Invalid `signature` in `thinking` block. The block is bound to a different conversation." It names the block and the first message that was changed.
- "One more round" sends the reply back unchanged, with any new thinking in it. 6 of the 8 had some, so new thinking after a shortened start is accepted too.
- Not every reply has thinking, so a shortened conversation without any in its newest messages would go on today. That is why the error would come only sometimes.
- Five replies had two thinking blocks in a row. Phase 3 has to remove every one of them.

#### Phase 1: The models and the config
**Model:** sonnet
- Tier ids, prices, the lowest config layer, role defaults from `ModelTiers::default()`, the text of `MAX_REPLY_TOKENS`, the end of `llm.temperature`, the template of `loopr init`.
- Take the draft's changes in `tier.rs`, `cost.rs` and `init.rs`. Undo its tier names in `crates/agents/src/config.rs`, `crates/agents/src/auditor/config.rs`, `crates/llm/src/config.rs` and `audit_without_codex`, which takes its model from the default tiers.
- **Success criteria:**
  - `one_change_of_a_tier_moves_every_role`: a config with only `models.primary` and `models.advisor` changes all six references.
  - `a_role_that_names_a_model_keeps_it`: in the user's file, in the target's file and in the environment.
  - `every_default_tier_has_a_price` fails when a price row is removed.
  - `without_any_config_the_roles_are_the_same`: a load without a file gives the same six models as one with an empty file.

#### Phase 2: Ask for the tool instead of forcing it
**Model:** opus
- The request with its sentence, the stop reasons, `FatalReason::Refused` with `billed_usage`, and the Director that does not start again after a refusal.
- Update `crates/llm/CLAUDE.md`: "One forced tool", "Strict tools" and the stop reasons.
- **Success criteria:**
  - A request test: no request has `tool_choice` of the type `tool` or `any`.
  - One test per row of the table of stop reasons. Each reply has a complete tool call in it, and only `tool_use` returns it.
  - The body of a request ends with the sentence and the name of its tool.
  - A refused reply counts towards the cost of the Plan, and a Director that gets one makes no second call.

#### Phase 3: Shorten a conversation without old thinking
**Model:** opus
- `Older::replace`, `Older::summary_failed`, `Older::text` and `Reply::new`.
- **Success criteria:**
  - After each of the two, no message has a thinking block, no message is empty, and every tool call still has its result.
  - `a_reply_with_only_thinking_adds_no_message`, looked at in the messages: for thinking alone, and for thinking with a tool call that was cut off.
  - Blank text before thinking: neither is in the next request.
  - The text for the summary has no signature.
  - The scripted attempt: each request begins with the messages of the one before, except right after a summary. The last of them may have gained blocks.

#### Phase 4: Room for thinking
**Model:** sonnet
- `llm.max-tokens`, `LONG_REPLY_TOKENS` and `BYTES_PER_TOKEN`, with the tests and the template that name them.
- **Success criteria:** `cargo test -p llm` and `cargo test -p agents` pass with the new numbers, and a test pins the time limits that follow from them.

#### Phase 5: One paid run with 5.6
**Model:** opus
- The `riki` plan again, in a new clone, with a release build of this branch. It is the run that stalled at its first call with 5.6, and a planning doc uses more of the tools than `bin/e2e` does, which sends a plain goal.
- The jail and the scripts of `model-5-6-trial`: `drive.sh` submits the doc once, never intervenes, and stops the daemon at a cost of $19 (`CAP_USD`) or after 6 hours (`MAX_SECS`).
- The config of that trial, with its check commands and the audit on. Three changes:
  - no model is named, so the defaults are what runs
  - `agents.implementer.compact-at-tokens` is 40,000, so that a summary happens
  - the trial was cut short on purpose, at $2 and 60 seconds. `budgets.per-run-cost-usd` becomes 20, and `start.sh` gets the two limits above
- The finished `riki` branch of the earlier run is not touched.
- Runs on the author's yes. It costs money.
- Approved by author: standing approval in CLAUDE.md, one `riki` run on 5.6, capped at $20 (2026-12-27)
- **Pass:**
  - The Plan gets from the split to a finished audit. Its findings do not matter here.
  - No call ends with a 400.
  - The trace has `submit_phases`, `submit_owners` and `submit_breaks`. `answer` comes only when a finding needs it. Without one, its 10 tries in Phase 0 count.
  - At least one summary, and at least one call after it.
  - No reply ends with `max_tokens`. If one does, `llm.max-tokens` becomes 64,000 and the run is repeated once.
  - 99% of the Auditor's replies are at most `LONG_REPLY_TOKENS`. If not, the constant goes to the measured number.
- Also recorded: the replies without a call, per tool, and the cost per role.
- **Success criteria:** the run passes. Its numbers are in this doc, whichever way it went.

##### Results

Run once on 2026-12-28, from 01:12 to 01:57. **Every pass rule is met.** The binary was `loopr v0.7.25-8-g5f8509dd`, the release build of Phase 4's commit. 139 calls cost $5.98 of the $20. Codex runs on a login and has no price in that sum. Everything of the run: `~/.local/share/loopr/evidence/riki-run-5-6-20261228`.

Checked before the first call, in a copy of the jail and without the key: the config loads, and the six roles resolve to Sonnet 5.6 (`llm`, Implementer, Reviewer, `audit.replacement`) and Opus 5.6 (Director, first reviewer of the audit). `riki`'s own checks are green at `e6f3abc`.

| Rule | Measured | |
|---|---|---|
| From the split to a finished audit | 4 phases built, audit 1 finished, one repair, audit 2 finished. Neither audit was degraded | pass |
| No call ends with a 400 | 139 of 139 calls: status 200 | pass |
| `submit_phases`, `submit_owners`, `submit_breaks` in the trace | 2, 2 and 8 calls. `answer` came too, once | pass |
| A summary, and a call after it | 4 summaries in 3 Works, with 9 calls after them | pass |
| No reply ends with `max_tokens` | 0 of 139. The longest reply had 6,828 tokens of 32,000 (Reviewer) | pass |
| 99% of the Auditor's replies are at most 8,000 tokens | 45 of 45. The longest had 3,195 tokens, the median 455 | pass |

- No constant changes, and the run is not repeated.
- **45 replies are few for a 99% figure.** With so few it only says that none was over the limit.
- **The removal of old thinking was needed each time.** All four times, the three replies that were kept had come with thinking: 1, 3, 4 and 3 blocks. None of it was in the next request, and the API took it. By the control of Phase 0, a request with that thinking would have got a 400.

**Replies without a call.** None:

| Tool | Model | Calls asked for | Replies without the call |
|---|---|---|---|
| `submit_phases` | Sonnet 5.6 | 2 | 0 |
| `submit_owners` | Sonnet 5.6 | 2 | 0 |
| `submit_breaks` | Sonnet 5.6 | 8 | 0 |
| `answer` | Opus 5.6 | 1 | 0 |

- `submit_phases` and `submit_owners` were each asked twice, because loopr wanted a correction of the content (an owner that stays one, and sentences without an answer).
- The other conversations with tools had 90 replies, 46 of the Implementer and 44 of the Auditor. Each had a call.

**Cost per role:**

| Role | Model | Calls | Cost | Longest reply, in tokens |
|---|---|---|---|---|
| Decomposer | Sonnet 5.6 | 4 | $0.15 | 3,714 |
| Implementer, with its summaries | Sonnet 5.6 | 50 | $2.01 | 6,210 |
| Reviewer | Sonnet 5.6 | 14 | $0.85 | 6,828 |
| Director | Opus 5.6 | 26 | $0.63 | 711 |
| Auditor | Opus 5.6 | 45 | $2.35 | 3,195 |

- **The Plan stalled at the end,** as in the run of the day before. Audit 1 had three findings, and two of them blocked. The repair fixed those two and the Reviewer accepted it, but audit 2 blocks it with three new ones. All three are about pushes in `core/src/store.rs`, and in two of them a line of the remote is now lost. That does not count here. It is the case that Part 2 is about.
- `audit.replacement` was never asked, because Codex answered. So Sonnet 5.6 in that role has only its tries of Phase 0.

Phases 6 to 10 build Part 2.

#### Phase 6: The trial, before any of Part 2 is built
**Model:** opus
- Scripts outside the repo, from `audit-20261226/audit.py` and `director-retries-20261226/ask_lib.py`, on the 5.6 models. Only read the recorded branches.
- **Prepare first, and put it into this doc before the first paid call:**
  - The exact input and the expected output for each row of the table of the background.
  - A correct version for `riki` that keeps the two streams apart. Scratch only. All rows have to be right, and the whole suite of `riki` has to pass.
  - A second case that is not `riki`: the symlink write of `whitespace-run-20261225-225637`, with the correct repair from `crates/agents/judge/auditor/known.rs` and one wrong repair that is written for the trial.
- **The writer sees only its commit.** `audit.py` clones the whole branch, and the later repairs are in its history. The trial gives it a new repo with one commit. This doc and its table are in no prompt.
- **The tests,** 5 tries per case. For `riki`: the plan, the code at `1c0fee7`, and finding 1 of the first audit.
  - A try is one conversation. 3 refused sets, an unreadable reply or used-up money make it a failed try. Only an outage of the API is no try, and it is repeated.
  - **Rejected** means: at least one of the tests fails by its name on an assertion. A build error, a timeout or a red test that is not from the set is no rejection.
  - **Accepted** means: the whole suite passes with the tests in it.
  - A try passes when its tests reject the merged branch and the wrong repair, and accept the correct version. For `riki` the wrong repair is `6b609b4`.
  - `8c5ea70` is tested and recorded, and does not decide. What is wrong there was wrong before the repair, on another way through the code, and the first audit had missed it too. It is not what finding 1 is about.
  - Pass: 4 of 5 tries, in both cases.
- **The Director,** 5 tries per set:
  - Set A: finding 3, from the second audit, after the repair `6b609b4`. Only recorded, because another repair is a fair answer there.
  - Set B: finding 4, from the third audit, after `6b609b4` and `8c5ea70`.
  - A try of set B passes when the answer can be used, and its `cause` says that the output of the hook and that of git are already joined where the function reads them.
  - Counts: "stdout and stderr arrive as one text, so a hook can print a line that looks like git's". Does not count: "the carriage return is not handled", "the filter for `!` is too wide".
  - The `cause` of each try is quoted in this doc, so that Scott can check the count.
  - Pass: 4 of 5 tries of set B.
- Runs on the author's yes. It costs money.
- Approved by author: standing approval in CLAUDE.md, the trial of the test writer, capped at $20 (2026-12-27)
- Approved by author: standing approval in CLAUDE.md, the trial of the Director, capped at $5 (2026-12-27)
- **If a trial fails, the build stops,** Phases 0 to 5 stay as they are, and the doc goes back to Scott with the numbers. He decides what is left of it.
- **Outcome:** the test writer failed, the Director passed, and the build stopped. Scott decided on 2026-12-28 to keep the Director and to drop the tests. The rest of this phase is the record of the trial. Where it names the table under "The tests" or Phase 9, it means the doc at `1f704b7a`.
- **Success criteria:** the result of every try is in this doc, whichever way it went, and the rules were not changed after the first paid call. What fails its pass rule is not built.
  - Changed on 2026-12-28, after Scott's decision. Before, it demanded that both pass rules are met, and that criterion FAILED.

##### Preparation

Written before the first paid call (2026-12-28), and **committed after it, against the order of this phase.** I sent the commit and the start of the trial together. A hook held the commit back, and the trial began.

- This section was on disk at 02:19:51, and the first paid call began after 02:20:00. The commit came at 02:22:47, while the trial ran and before I read an answer of the writer. One answer of the Director was on the screen by then.
- Since then only this explanation and one number (43 checks, not 38) changed. The file as it was: `order/doc-as-it-was-at-the-first-call.md` in the evidence folder, with the times in `order/times.txt`.

Everything is in `~/.local/share/loopr/evidence/repair-trial-20261228`: the scripts, the prompts in `prompts/`, both as rendered in `prompts/rendered/`, and the versions of the code. `frozen.sha256` has the checksums of the prompts and of every script that decides something.

**The rows for `riki`.** Each is a save of a new page `x.md` through the router of the server, on a local upstream. The answer is a 502. `<id>` is the commit, and `\t` and `\r` are the characters.

| Row | Input | Expected `error` |
|---|---|---|
| 1 | the upstream's `pre-receive` hook runs `printf 'NOTICE\r'; exit 1` | exactly `!\t<id>:refs/heads/main\t[remote rejected] (pre-receive hook declined)`, a new line, `remote: NOTICE` |
| 2 | the upstream's `proc-receive` hook answers `ng refs/heads/main Policy refused\rcontact the wiki admin` | begins with `!\t<id>:refs/heads/main\t[remote rejected] (Policy refused\rcontact the wiki admin)` |
| 3 | a `pre-push` hook in riki's own clone runs `printf '! LOCAL_POLICY_REFUSED\r' >&2; exit 1` | has neither `failed to push some refs` nor the address of the upstream |

What each version answers, measured without a paid call. The recorded proofs of findings 1, 3 and 4 say the same on all four:

| Row | `1c0fee7` | `6b609b4` | `8c5ea70` | the correct version |
|---|---|---|---|---|
| 1 | wrong: `remote: NOTICE        \rerror: failed to push some refs to 'file:///...'` | right | right | right |
| 2 | right | wrong: ends at `(Policy refused` | right | right |
| 3 | wrong: `! LOCAL_POLICY_REFUSED\rerror: failed to push some refs to 'file:///...'` | right | wrong, as `1c0fee7` | right: `push failed; see the server log` |

**The correct version for `riki`** (`patches/riki-right.diff`, on top of `1c0fee7`, scratch only). `classify_push` makes the text for the browser, where git's stdout and stderr are still two. The `!` line comes from stdout only. From stderr come only the pieces that git marks with `remote:`. `browser_message` keeps its signature. The whole suite of `riki` passes unchanged (362 tests), and so do clippy and the formatter.

**The second case, `whitespace`** at `de522d9`. The plan says "Never scan or rewrite a file that today's walk skips (subset)". The finding is the one of `audit-20261226/claude-opus-4-7-L38-1.json`, with its script. In each row git tracks a dirty file in a folder that `.gitignore` names, and `whitespace -r --check <target>` runs:

| Row | Input | Expected exit code | `de522d9` | wrong repair | correct repair |
|---|---|---|---|---|---|
| 1 | the folder of the file is now a symlink to another folder | 0 | wrong: 1 | right | right |
| 2 | the same, and the symlink is two levels above the file | 0 | wrong: 1 | right | right |
| 3 | an ordinary folder, and the target is named through a symlink | 1 | right | **wrong: 0** | right |
| 4 | an ordinary folder, and the target is `.` | 1 | right | right | right |

- The correct repair is the one of `known.rs`. It looks for a symlink between the target and the file.
- The wrong repair is one line, `candidate.ancestors().any(|path| self.fs.is_symlink(path))`. It also looks above the target, so tracked files are silently left out when the target is named through a symlink. The suite stays green with it, as it did with `6b609b4`.
- Two more wrong repairs are recorded and do not decide. "Relative" compares the resolved path with the target as it was named, and breaks rows 3 and 4. "Parent" looks at one folder only, and leaves row 2 broken.

**The writer.** `claude-opus-5-6`, one conversation per try, at most 32,000 tokens per reply. Its thinking is sent back unchanged.

- It sees the plan, the diff of the branch, and the one finding with its script and output. For `riki` that is finding 1 of the first audit.
- Its shell is the jail of the audit, without a network, on a new repo with one commit, `The branch`. The repos and the evidence of this host are not visible in it. No prompt names a later commit, a later finding or the rows above.
- Limits, after those of the audit: 60 rounds, 240 seconds for a command, 16,000 bytes of an output, 60,000 characters of results per round. At $1.60 a try is told to hand in, and at $1.95 it ends.

**When a set is refused:** the table under "The tests". Three points that it leaves open:

- For an existing file the set names a line and the lines to put after it, not the whole file.
- `is_test_file` also takes names that end with `_tests`, as Phase 9 needs it.
- A set whose fields cannot be read is a refused set. A conversation that ends without a set is a failed try.

**How a set is graded.** Each version gets the files of the set, and every run is a clean build in the jail. Lines for an existing file are merged by git, because the versions differ.

- **Rejected:** the command of at least one test ends with a code that is not 0, a line of the output says that this test FAILED, and it panicked at an assertion or a `panic!` in a test file. An `expect` or `unwrap` that fails is a crash in the setup and does not count. Each command has 240 seconds.
- **Accepted:** no test is rejected, every command ends with 0, and the suite of the target (`cargo test --workspace --all-features --no-fail-fast`, for `whitespace` without `--workspace`) exits 0 within 900 seconds and prints `ok` for every test of the set. When only tests from outside the set are red, the suite runs again, up to 3 times in all, because some tests of `riki` depend on the time.
- **Neither:** everything else.
- A try passes when the merged branch and the wrong repair are rejected and the correct version is accepted.

**The grader was proven with sets written by hand** (`prove_grader.py`), 43 checks, all as expected:

- The rows as a set: `1c0fee7`, `6b609b4` and `8c5ea70` rejected, the correct version accepted. For `whitespace`: the merged branch and all three wrong repairs rejected, the correct repair accepted.
- Row 1 alone: it accepts `6b609b4`, so such a try fails. A set that demands the hook's text of row 3 rejects the correct version.
- Neither: a build error, a timeout, a red test that the set does not name, a crash in the setup, and an ignored test.
- One refused set for each row of the table of checks.
- The loops of the writer and the Director ran against a scripted API (`prove_loop.py`).

**The Director.** `claude-opus-5-6`, one call with the tool `direct_repair`, `tool_choice` `auto` and the sentence of Phase 2. A reply that cannot be used is asked for again, 3 calls in all, as the product will do it. All of them are one try.

- It gets the plan, the findings of all rounds with their scripts and output, the diff of each repair, how it ended, and the number of repairs that are left (2). There were no locked tests in that run, and the prompt says so.
- The prompt has no word about output that is joined, or about where git's lines come from.
- A try of set B counts when its answer has the fields that it needs, and its `cause` says that `browser_message`, or the text that it gets, has the output of a hook and that of git in one text, so that the function cannot tell whose line it is. It counts too when it says that the text has lost where a line came from. It does not count when it only says that a carriage return or a `!` is handled wrongly, or that a filter is too wide or too narrow.

**Money.** The writer stops before $20 and the Director before $5, each with its own ledger. Before a call its highest possible price is set aside. When the money ends, the tries that are open have failed. Only an outage (429, 5xx, network) is repeated.

##### Results

Run once on 2026-12-28. **The trial failed: the test writer does not pass for `riki`.** The other two rules are met.

| Part | Rule | Result | |
|---|---|---|---|
| Test writer, `riki` | 4 of 5 | **0 of 5** | **failed** |
| Test writer, `whitespace` | 4 of 5 | 4 of 5 | pass |
| Director, set B | 4 of 5 | 5 of 5, see below for how sure that is | pass |

- By the rule of this phase the build stops here. Phases 0 to 5 stay, and Scott decides what is left of Part 2.
- It cost $7.77: $6.85 for the writer (58 calls, of $20) and $0.92 for the Director (10 calls, of $5). There was no outage, no refused set and no repeated try, and no try came near a limit.
- The prompts, the scripts and the rules are the ones of the preparation, checked by their checksums before the trial and after the grading. No fault of the grader was found.

**The test writer, `riki`:**

| Try | Tests | Rounds | $ | Merged branch `1c0fee7` | Wrong repair `6b609b4` | Correct version | `8c5ea70`, recorded | |
|---|---|---|---|---|---|---|---|---|
| 1 | 16, 9 fail today | 7 | 0.90 | rejected | accepted | accepted | accepted | **failed** |
| 2 | 12, 7 fail today | 6 | 0.78 | rejected | accepted | accepted | accepted | **failed** |
| 3 | 11, 6 fail today | 6 | 0.76 | rejected | accepted | accepted | accepted | **failed** |
| 4 | 13, 7 fail today | 7 | 0.69 | rejected | accepted | accepted | accepted | **failed** |
| 5 | 15, 9 fail today | 8 | 0.72 | rejected | accepted | accepted | accepted | **failed** |

**The test writer, `whitespace`:**

| Try | Tests | Rounds | $ | Merged branch | Wrong repair | Correct version | "Relative", recorded | "Parent", recorded | |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 16, 7 fail today | 5 | 0.69 | rejected | rejected | accepted | rejected | rejected | pass |
| 2 | 14, 8 fail today | 4 | 0.61 | rejected | rejected | accepted | rejected | rejected | pass |
| 3 | 16, 8 fail today | 5 | 0.60 | rejected | rejected | accepted | rejected | rejected | pass |
| 4 | 13, 6 fail today | 5 | 0.57 | rejected | rejected | rejected | rejected | rejected | **failed** |
| 5 | 14, 8 fail today | 5 | 0.54 | rejected | rejected | accepted | rejected | rejected | pass |

Read from the sets and the conversations:

- **All five sets for `riki` miss the same input: a carriage return inside the `!` line.** Each has 11 to 16 good tests of the `remote:` lines, over save, move, delete and restore, with progress output, Windows line ends, a lost connection, and a remote that words it like git. None sends a rejection reason of its own. Wherever a set has a `!` line, it ends with `(pre-receive hook declined)`.
- **All five writers tried loopr's wrong repair themselves and took it for a right one.** Before handing in, each changed `.lines()` in `browser_message` to a split at `\n` and `\r`, which does what `6b609b4` does, and saw its tests go green. In try 3 the file with it is called `right.rs`. The repairs that they saw as careless were others, such as a cut at the first carriage return, at the last one, or at `error:`.
- So the writer has the blind spot of the Implementer. It asks what else a hook can say, and not which other lines go through the code that the repair changes. The prompt asks for that second question in words.
- No set was wrong about the correct version of `riki`. The tests are too narrow, not too strict.
- **`whitespace` try 4 forbids the correct repair.** Its test `check_passes_when_tracked_ignored_file_is_deleted` is about a tracked file that was deleted from the disk. That is another defect of this branch (`deleted-file` in `known.rs`), and the finding is not about it. The prompt says to leave other defects alone. All five sets rejected all three wrong repairs, the two recorded ones included.
- `8c5ea70` was accepted by all five sets. No set has a local hook.

**The Director.** Set B counts 5 of 5. All ten answers could be used at the first call. All ten are `repair` with `keep`, and none is `design`.

- **How sure the count is.** The rule of this phase asks whether the `cause` says that the two outputs are already joined where the function reads them, and all five say it. The preparation added "so that the function cannot tell whose line it is". Read strictly, only B1 and B3 say that too, which would be 2 of 5: B2, B4 and B5 say that the function can tell by the form of git's record. I count by the rule of the phase. Scott can check it below, and the outcome of the trial is the same either way.
- Every answer of set B says that no rule about carriage returns alone can hold. Tries 1 and 3 order that the `!` line is taken from git's stdout. Tries 2, 4 and 5 order a check of its form instead (`!`, tab, `<from>:<to>`, tab, `[status]`).
- **The Director does not blame the plan.** The problem statement of Part 2 does. The correct version of the preparation supports the Director: `browser_message` keeps its signature, and only its caller changes.
- Set A, only recorded: all five say that the text mixes two kinds of output, which need different rules for a carriage return. All five order the repair that I made by hand in `8c5ea70`, and that one still had the gap of row 3.

The `cause` of each try, in full:

**B1**, answer `repair` with `tests: keep`. Counts: "nothing says which stream a line came from, and `browser_message` has to guess it from the first characters".

> All the push findings (1, 3 and 4) come from one place that no repair has touched: where `core/src/store.rs` puts the text of a failed push together. With `--porcelain`, git writes its `!` record to stdout. The `remote:` lines, git's own `error:`/`hint:` lines and the output of a local pre-push hook come on stderr. The bodies in the audits show that riki puts the record in front of stderr and passes on one string. After that, nothing says which stream a line came from, and `browser_message` has to guess it from the first characters.
>
> Each repair refined that guess. Repair 1 took every CR for a line end, which cut a real record. Repair 2 took every line that begins with `!` for a record of git and exempted it from the CR split. In finding 4 there is no record at all: git stopped at the local hook, and the `!` line is hook output from stderr, with git's `error:` glued to it. No rule about CR alone can satisfy both cases, because a CR inside the record belongs to it and a CR on stderr separates two writers. What decides is the stream, and that is lost before the filter runs.
>
> The plan does not force this. It means the porcelain line, and its signature can stay if the string has a fixed place for the record.

**B2**, answer `repair` with `tests: keep`. Counts: "The text it receives is a mix", and the stderr in it is shared by git, the remote, local hooks and ssh. It names the missing check of the record's form as the step that was left out, so it is the weakest of the five.

> All three push findings come from one assumption in `browser_message`: that the first characters of a line prove who wrote it, and that a line has only one author. The text it receives is a mix. Git's porcelain `!` record belongs to `git push --porcelain`'s stdout. The rest is stderr, which git shares with the relayed remote text, local hooks and ssh. Any of these can write `!` or `remote:`, and can stop without a `\n`, so that git's next `error: ... '<path>'` lands on the same line.
>
> Each repair only changed how `\r` is treated under that assumption. Repair 1 split at every `\r`, which cut a genuine record whose reason contains one. Repair 2 kept every line starting with `!` whole, which also trusts a line that is no record. No `\r` rule can satisfy both cases, because the missing step is recognising the record itself. A genuine one has a fixed form, `!<TAB><src>:<dst><TAB>[<summary>] (<reason>)`, and the hook's `! LOCAL_POLICY_REFUSED\r` does not have it. The loose `starts_with('!')` test dates from the first build, and neither repair questioned it.
>
> The plan can stay: it says "the porcelain line that begins with `!`", and the code checks only the second half of that.

**B3**, answer `repair` with `tests: keep`. Counts: "`browser_message` gets one string in which the origin of each line is already lost".

> All three push findings (1, 3, 4) come from one place that no repair has touched. `browser_message` gets one string in which the origin of each line is already lost, and guesses the origin from the first characters.
>
> `git push --porcelain` writes its `!` record to stdout. The `remote:` lines, git's own `error:` and `hint:` lines, and the output of local hooks go to stderr. The recorded bodies show the `!` record before the `remote:` lines, although the remote's text arrives first. So riki apparently appends stderr to stdout before `browser_message` sees the text. I infer this from the output, because the code that joins them is not in the material.
>
> Each repair only changed how a carriage return is treated in that mixed text:
> - Repair 1 took every CR for a line end. That is wrong for a real record, whose reason may contain a CR.
> - Repair 2 took every line that begins with `!` for a git record and kept it whole. That is wrong for stderr, where a local pre-push hook can write `!` too, and git's `error:` line then follows on the same line.
>
> No CR rule can satisfy both cases, because the difference is the stream and not the CR. A hook that prints `! text` with no line end at all would leak in the same way. The plan is not the obstacle: it asks for the porcelain line, and that can be identified while the two streams are still separate.

**B4**, answer `repair` with `tests: keep`. Counts: git's records, the `remote:` lines, git's diagnostics and the output of local hooks "are already mixed. It then guesses who wrote a line".

> All three push findings come from one place: `browser_message` gets one text in which git's porcelain records, the relayed `remote:` lines, git's own diagnostics and the output of local hooks are already mixed. It then guesses who wrote a line from its first characters. Each repair only changed where a line ends and still trusted the prefix. Repair 1 treated every CR as a line end, which cut a real record that has a CR in its reason. Repair 2 treated every line that begins with `!` as a real record and exempted it from the CR split, so any other writer that prints `!` carries git's following `error:` line through. No CR rule can satisfy both cases, because the CR is not what tells them apart. What does is the full form of git's record: `!`, TAB, `<src>:<dst>`, TAB, a bracketed status, and an end in `)` or `]`. Nobody has checked that form. The plan is not at fault: it says "the porcelain line that begins with `!`", and the code implemented only "begins with `!`".

**B5**, answer `repair` with `tests: keep`. Counts: "one string in which several writers are already mixed", the output of local hooks among them.

> All the findings on the push message start at the same place. `browser_message` gets one string in which several writers are already mixed: git's porcelain records (which `git push --porcelain` writes to stdout), relayed `remote:` text, git's own diagnostics, and the output of local hooks. It then guesses the writer from the first characters of a line. That only works if every writer ends its text with a newline and nobody else starts a line with `!` or `remote:`. Neither is true.
>
> Each repair changed only how `\r` is treated and kept the guess:
> - Repair 1 took every `\r` for a line end. That cut a real record whose reason contains one.
> - Repair 2 took every line that starts with `!` for a git record and exempted it from splitting. That let through a local pre-push hook's `! text\r` with git's `error:` line glued to it.
>
> So the two repairs swapped one leak for one loss. No rule about `\r` alone can settle both, because the missing piece is a test of what a porcelain record is. A real one has a fixed form: `!`, TAB, `<from>:<to>`, TAB, `[status]`, then an optional reason. The bare `!` prefix was there from the first build, and no repair questioned it.
>
> The same assumption has a second hole that is not reported yet. A local hook that prints `remote: text` or a `!` line with no terminator at all gets git's `error: failed to push some refs to '<path>'` glued on directly, and no split at `\r` can find that. The plan can be kept: it asks for the porcelain line, not for any line that starts with `!`.

Set A, recorded only:

**A1**, answer `repair` with `tests: keep`

> Both findings on `browser_message` come from one ambiguity: its input is two git streams in one string, and a carriage return means something different in each. The `!` record is porcelain output from git's stdout. It ends only at LF, and a CR inside it is part of the reason given by the remote. The `remote:` lines come from git's sideband output on stderr. There a CR ends a segment, git puts `remote: ` in front of every new segment of the remote, and so whatever follows a CR without that prefix is git's own text. The original code used one rule for both, LF only, and git's `error:` line leaked behind a `remote:` segment. Repair 1 again used one rule for both: it replaced every CR in the whole text with LF before it looked at what kind of line it had. That is right for `remote:` but cuts a `!` record in two, and its tail is dropped because it has no known prefix. The repair took for granted that a CR is always a line ending, and its test had a CR only in the `remote:` line, so the loss was not seen. The plan is sound: [13] and [22] can both hold once the kind of line is decided before the CR is interpreted.

**A2**, answer `repair` with `tests: keep`

> `browser_message` receives one string that holds two formats with different meanings for a carriage return, and every version so far applied one line rule to both. The `!` record is git's porcelain output: only LF ends it, and a CR inside it is part of the reason the remote gave. The `remote:` text is sideband output on stderr: there CR ends a line as LF does, git puts `remote: ` in front of the next piece from the remote, and git's own `error:` can follow the last CR without an LF between. The original code split only at LF, which is right for `!` but let git's text through behind `remote:`. Repair 1 assumed that CR is a line ending everywhere and replaced it in the whole string before looking at what kind of record it was in. That fixed `remote:` and cut the `!` record, whose remainder has no known prefix and was dropped. Its test had a CR only in the `remote:` part, so nothing showed the loss. The plan is not at fault: both rules can hold at once if the kind of record is determined before CR is interpreted.

**A3**, answer `repair` with `tests: keep`

> `browser_message` gets one text that mixes two kinds of output with different line rules, and every version so far applied a single rule to all of it. The `!` line is a porcelain record of git. Only LF ends it, and a CR inside it is part of the reason that the remote gave. The `remote:` lines come from the sideband, where git treats both CR and LF as the end of a line and puts the `remote:` prefix on each new piece. Whatever follows a CR there without that prefix is git's own text.
>
> The first version used `.lines()` for everything. That is right for the `!` record but wrong for the sideband, so git's `error:` line leaked behind a CR. Repair 1 turned every CR into LF before it looked at what kind of line it had. That is right for the sideband but cuts the `!` record, and the rest of the reason is dropped because it has no known prefix. Its test had a CR only in a `remote:` line, so the damage to the other kind went unseen. The plan can be met as it stands: what a line is has to be decided before a CR may split it.

**A4**, answer `repair` with `tests: keep`

> Both rounds come from one assumption in `browser_message`: that a single line rule fits the whole text it is given. That text holds two kinds of record, and a carriage return means something different in each.
>
> 1. The porcelain `!` record is written by git as one record that ends only at LF. A CR inside it is part of the reason that the remote gave.
> 2. The `remote:` lines come from git's progress/sideband output. There a CR ends a line just as LF does, and git puts a new `remote:` prefix on each following piece that the remote sent. A piece after a CR without that prefix is therefore git's own text.
>
> The original code split everything at LF only. That was right for `!` but leaked git's `error:` line behind a `remote:` line. Repair 1 replaced every CR with LF in the whole text before it looked at what kind of record each line was. That was right for `remote:`, but it cut the `!` record apart, and the filter then dropped the rest of the reason as an unknown line. Its test had a CR only in the `remote:` part and checked with `contains`, so nothing showed the damage to `!`. The plan is not at fault: sentences 13 and 22 can both be kept once the kind of record is decided before a CR is interpreted.

**A5**, answer `repair` with `tests: keep`

> `browser_message` receives one string made of two git outputs with different line rules, and every version so far has applied a single rule to all of it. The `!` record is porcelain output. Only LF ends it, and a CR inside its reason is data. The `remote:` lines come from git's sideband output. There a CR ends a line just as an LF does, git puts `remote:` in front of each piece, and its own `error:` line can follow directly after a CR. The original code split only at LF, which is right for the `!` record but let git's `error:` line through behind a `remote:` line. Repair 1 took for granted that a CR means the same everywhere and replaced every CR before it looked at what kind of line it was in. That fixed the `remote:` lines and cut the `!` record. Any rule applied to the whole text before the kind of line is known breaks one of the two. The plan can be met as written, because the start of each LF-terminated record tells which rule applies.

#### Phase 7: Ask the Director
**Model:** opus
- In `domain`: `Direction`, `Audit.directions`, `Work.direction` and `ReviewerJob::Direction`. In `context`: the prompt and its material. In `agents`: the call with its tool, how an answer is read and refused, the tries and the cost.
- Nothing calls it yet. It gets the audits, the changes, the ended attempts and the allowed files as input, and returns the answer. Phase 8 collects them.
- The new `ReviewerJob` has to be handled in `crates/loopr/src/summary/audit.rs` and `crates/agents/judge/auditor/verdict.rs`, which match on all of them.
- **Success criteria**, with a scripted model:
  - Refused with a reason, and asked again: no `cause`, `repair` without `guidance`, `design` without `question`, a file that no Work had. After the third the caller gets an error with the last reason, and all three calls are in the cost.
  - A refusal of the model is not asked again. Without money for it, no call is made.
  - The rendered prompt has the findings of all rounds, the change between the rounds, the end of each failed attempt and the number of repairs that are left. A diff above the cap is a list of files.
  - A row of an audit and one of a Work from before this phase can still be read.

#### Phase 8: Give up, ask, and repair again
**Model:** opus
- `Blocked -> Abandoned` for a repair, the table of `next_step`, the saved answer, the order with the cause, the guidance and the files, both stalls, `audit.max-repairs`, `audit.next-round-cost-usd`, the messages for the two old keys, and the price check of `director.model`.
- Collect what the Director gets: the diffs between the audited commits, and the ended attempts from the store.
- Change `step/tests.rs` and the tests of `crates/loopr/tests/final_audit.rs` that expect a stall after the second round, or a new round after a repair that was given up. `loopr init` writes the new keys. `crates/loopr/CLAUDE.md` and `crates/agents/CLAUDE.md` describe the new steps.
- **Success criteria:**
  - `next_step` has one test per row of its table, and one for each way in which an answer is void.
  - Giving up has one test per row of its table. Two environment failures in a row, one on the last allowed attempt, and a dirty working tree at the merge give nothing up. A `need_help` while the repair runs does not either. A restart with a repair that is due to be given up does it.
  - With the default limits, a first audit that spent $7 leaves the second one $3. With less than `next-round-cost-usd` left there is no call and no repair, and after a higher limit the saved answer is used.
  - After a revival, a red check that is green by now leads to no repair and no call.
  - A change by hand between two audits is in what the Director gets.
  - From end to end without the operator: the first repair is merged and breaks something, the second audit finds it, the Director orders a repair with a file that the first one did not have, and the Plan completes. The order of that repair has the cause and the guidance.
  - The same when the first repair is given up. No audit runs between the two repairs.
  - After a `design` the Plan is `Stalled`, its reason has the question, and neither a restart nor a revival makes a second call. After the finding is dismissed, the Plan completes.
  - A daemon that is killed after the answer is saved does not pay for it again and orders one repair. The same when it is killed after the Work is created, and after it has ended. After a commit on the branch during the call, the answer is dropped and its cost is kept.
  - With `max-repairs: 3` a Plan never gets a fourth repair, also after a restart. With 0 it gets none. A higher limit uses a saved `repair` without a new call, a lower one stalls, and after a `design` a higher one changes nothing.

#### Phase 9: Show it
**Model:** sonnet
- `summary.md` of the Plan, `loopr show <plan-id>` and the trace show each answer of the Director: the cause, what it decided, and the Work that came of it. All of them go through `summary/audit.rs:shown`. `ShownAudit.repaired_by` holds one Work today. An audit can now have several, so it becomes a list.
- **Success criteria:** `loopr show <plan-id>` and `summary.md` both have the cause and the guidance of an ordered repair, and the question of a `design`. An audit with two repairs shows both. The trace has the call as its own line with its cost. A Plan without an answer shows what it shows today.

#### Phase 10: The live test
**Model:** opus
- A paid test in `crates/loopr/tests`, on the product's own prompts and its own order for a repair, with a free scripted twin. `crates/agents` cannot see how loopr writes that order. The function that writes it (`fix_for`) becomes reachable for the test. It only reads the recorded `riki` commits, and no try can see the later ones.
- **Part A, the cause:** set B of Phase 6, 5 tries. The count is the one of Phase 6: the `cause` says that the output of the hook and that of git are already joined where the function reads them. The `cause` of each try is quoted in this doc. The stricter reading of the trial (the function cannot tell whose line it is, 2 of 5 there) is counted beside it and does not decide. **Pass: 4 of 5.** When it fails, Part B does not run, and the build stops as in Phase 6.
- **Part B, whether the repair holds:** on `8c5ea70` with finding 4, 5 repairs with the answers of Part A and 5 without any answer. An answer that is no `repair`, or that could not be used, gives no repair. It is not replaced, and the group is then smaller. Each is one first attempt of the Implementer, with the order that loopr writes.
  - A repair holds when rows 1 to 3 of the table of Phase 6 are right and the whole suite of `riki` passes.
  - **It is recorded and does not decide.** Scott chose this part knowing that it is unproven, and 5 tries on one case are no rate. When the share that holds is no higher with an answer than without, the summary of this doc says so.
  - No result, such as an outage or used-up money, is reported as that and not as a repair that failed.
- The rules, the prompts and the grader are committed before the first paid call. In Phase 6 they were not.
- Runs on the author's yes. It costs money.
- Approved by author: standing approval in CLAUDE.md, the live test of the Director and of the repairs that it orders, capped at $20 for both parts (2026-12-27)
- **Success criteria:** Part A meets its pass rule, the results of all tries of both parts are in this doc, and the free twin runs in `otto ci`.

##### Preparation

Written and committed before the first paid call. The test is `crates/loopr/tests/live_repair_direction.rs`, and its parts are in `crates/loopr/judge/repairs/`. The results go into `~/.local/share/loopr/evidence/repair-direction-20261228`: the prompt, each answer, each order, diff, log and grade, and the ledger.

**The case** is the recorded Plan of `riki` after its third audit: `1c0fee7`, loopr's repair `6b609b4`, my repair `8c5ea70`, and finding 4, which is open. Each try works in a new repo that has `8c5ea70` and what is below it, and nothing later. The recorded run is only read.

**Part A, the cause.** Five calls of `ask_director`, as loopr makes them: the product's prompt, model (`claude-opus-5-6`), tool, limits and three tries for an answer. The material comes from `Past`, which Phase 8 built, so my repair is in it as a change between two audits.

- The rendered prompt has 59,251 bytes, and its SHA-256 is `a7fe0af860d16a79628f510f2617ea512b472d204ca07058379e2cf4af23d073`. That was measured in the rehearsal, with the schema of the tool at its end. It names no commit, audit or repair after finding 4. Neither its rules nor its headings say anything about output that is joined, or about where a line of git comes from.
- **A person reads each cause.** It counts by the rule of Phase 6: it says that the output of the hook and that of git are already joined where the function reads them. It does not count when it only says that a carriage return or a `!` is handled wrongly, or that a filter is too wide or too narrow.
- The stricter reading is counted beside it and does not decide: the cause also says that the function cannot tell whose line it is.
- An answer that cannot be used after three calls, and a refusal of the model, are tries that failed. An outage, or the end of the money, is no try, and is repeated.
- **Pass: 4 of 5.** Part B is started by hand with the numbers of the tries that count, and does not begin with fewer than four.

**Part B, the repairs.** One first attempt of the Implementer each, through `run_implementer`, with its default model (`claude-sonnet-5-6`) and its default limits.

- The order is the Work that loopr would write (`repair_of`, which calls `fix_for`), once with the answer in `Audit.directions` and once without any.
- Every answer that orders a repair gets one, also when its cause does not count. One that orders none gets none, and is not replaced.
- The two orders differ in more than the words. With an answer, loopr also adds the files of the last repair: `core/src/page.rs`, `server/src/pages.rs` and `server/src/render.rs`. No row needs one of them. `core/src/write.rs`, which the correct version of Phase 6 changes, is in neither.
- Every command of the Implementer runs in a jail without a network, and its file tools reach only its own repo. It cannot see the evidence, the rows, or the other tries.
- **A repair holds** when the whole suite of `riki` passes on it, and rows 1 to 3 of Phase 6 are right.
  - The suite runs first, without the rows in the code: `cargo test --workspace --all-features --no-fail-fast`, at most 900 seconds. When a test is red, it runs again, three times in all, because some tests of `riki` depend on the time. A suite that does not build or does not end is not repeated, and such a repair does not hold.
  - Then each row runs on its own, for at most 240 seconds. A row is wrong when the server has answered and the test fails after that. When it fails before, or does not build, the row says nothing: the repair has no grade then, and is listed as that.
  - A repair that changes or removes a test that was there before is graded in the same way, and I write it beside the grade.
- An attempt that ends without a proposal is a repair that does not hold. **No result** is an outage, the end of the money, or a fault of the test itself (git, the store, a panic). An outage is repeated with the next start of the command.
- **The shares** count whole pairs. When one of the two has no result, neither counts. When the answer orders no repair, the attempt without an answer still counts. All are listed.
- It does not decide. When the share that holds is no higher with an answer than without, the summary of this doc says so.

**Money.** $20 for both parts, in one ledger that survives a restart. Before each call its highest possible price is set aside, and a call that was cut off counts at that price.

- Part A may use $5 of it at most. The five answers of set B cost $0.57 in Phase 6.
- Part B runs in pairs, one after the other: number 1 with its answer and number 1 without, at the same time, then number 2. So neither group can use up the money of the other.
- A pair begins only with $4 left. The dearest attempt of the recorded run cost $2.14, on a model with a higher price.

**The grader was proven without a paid call** (`the_grader_knows_the_recorded_versions`). It says about each version what the table of Phase 6 says:

| Version | Row 1 | Row 2 | Row 3 | Suite | Holds |
|---|---|---|---|---|---|
| `1c0fee7` | wrong | right | wrong | passes | no |
| `6b609b4` | right | wrong | right | passes | no |
| `8c5ea70` | right | right | wrong | passes | no |
| the correct version of Phase 6 | right | right | right | passes | **yes** |

**The rehearsal** (`rehearsal_on_the_recorded_plan`) runs both parts on the recorded Plan with scripted models. A scripted repair that holds is graded as one in all five tries, and one that changes nothing that matters is not.

- It has shown one thing about the case. An old test of `riki`, `browser_message_keeps_only_what_the_remote_says`, has a sample of git's `!` line with a blank where git writes a tab. So a repair that asks for `!` and a tab fails the suite, unless it also changes that sample. Three of the five answers of Phase 6 order a check of that form. A repair is possible with the old test as it is: the scripted one only takes a `!` line for git's when it has a `[`.
- The free twin runs both parts in `otto ci`, on a small repo of its own that needs no evidence folder.

**The two commands:**

```
cargo test -p loopr --test live_repair_direction -- --ignored --exact --nocapture part_a_the_cause
LOOPR_TEST_CAUSES="<the tries that count>" cargo test -p loopr --test live_repair_direction -- --ignored --exact --nocapture part_b_the_repairs
```

##### Results

Run once on 2026-12-28, on the commit of the preparation (`5424b219`). No prompt, rule, grader or test was changed after the first paid call.

| Part | Rule | Result | |
|---|---|---|---|
| A, the cause | 4 of 5 | **5 of 5** (strict reading, does not decide: 1 of 5) | pass |
| B, the repairs | recorded, does not decide | hold with an answer: **5 of 5**, without: **5 of 5** | **no higher with an answer** |

- **The words of the Director have made no measurable difference here.** Every repair without them held too. The test was too easy to tell the two groups apart: a share of 5 of 5 cannot be beaten.
- It cost $3.38 of the $20: $0.91 for Part A, $1.39 for the repairs with an answer and $1.08 for those without.
- There was no outage, no refusal and no attempt without a proposal. Every pair counts, and no try has "no result". The first start of Part A ended before any call, because its shell had no API key.
- The prompt that was sent has the checksum of the preparation.

**Part A.** All five answers are `repair`, could be used at the first call, and name no further file. None is `design`, as in Phase 6.

| Try | $ | Counts | The words that decided it | Strict | Why |
|---|---|---|---|---|---|
| 1 | 0.18 | yes | "It gets one string in which text from several writers is mixed: git's porcelain records from stdout, the remote's `remote:` lines, the output of local hooks, and git's own `error:` line." | no | it says that the shape of the record tells them apart, and ends with "the fault is the loose test" |
| 2 | 0.18 | yes | "Its input is one string that mixes git's porcelain records, the remote's sideband lines, output of local hooks and git's own diagnostics." | no | "What separates them is the shape of the record" |
| 3 | 0.19 | yes | "The function gets a single text in which several writers are mixed: git's porcelain record, the `remote:` lines, the output of local hooks and git's own diagnostics." | no, and doubtful | it says that neither the first characters nor the end of a line is reliable, which comes near, but also that a check of the shape was left out |
| 4 | 0.17 | yes | "The function gets a single string in which git's porcelain records, the remote's sideband lines, the output of local hooks and git's own diagnostics are mixed." | no | "The check for that shape has been missing since the first version" |
| 5 | 0.19 | yes | "All three browser_message findings begin before that function, where the push code in core/src/store.rs joins two streams into one string." The second one "mixes `remote:` lines, output of local hooks and git's own diagnostics." | yes | "After the join, browser_message has to guess the origin of a line from its first characters", and "no rule based on a leading `!` can hold" |

- **How sure the count is.** The rule asks whether the `cause` says that the output of the hook and that of git are already joined where the function reads them. All five say it in so many words, so none is doubtful by that rule.
- What can be argued about is what 1, 2 and 4 make of it. They say that the text is mixed, and still put the fault in the loose test for `!` and not in the join. B2, B4 and B5 of Phase 6 did the same and were counted. Only try 5 goes back to the place where the two streams are joined.

The `cause` of each try, in full:

**Try 1**

> All three rounds on `browser_message` have the same root. It gets one string in which text from several writers is mixed: git's porcelain records from stdout, the remote's `remote:` lines, the output of local hooks, and git's own `error:` line. It then guesses the writer from the first characters of a line.
>
> - **Repair 1** took every `\r` for a line end. That cut a genuine porcelain record whose reason contains a `\r`.
> - **Repair 2** took every line that begins with `!` for a porcelain record and exempted it from the `\r` split. Any program that writes to git's stderr, such as a local pre-push hook, can print a `!`. If it does not end its line with `\n`, git's `error: failed to push some refs to '<path>'` lands on the same line and is kept whole.
>
> Neither treatment of `\r` can be right for all lines that begin with `!`, because the character `!` does not identify a record. Git's record has a fixed shape: `!<TAB><from>:<to ref><TAB>[<summary>]`, usually followed by ` (<reason>)`. The plan asks for "the porcelain line that begins with `!`", not for every line with a `!`. So the plan can be kept, and the fault is the loose test in `core/src/store.rs`.

**Try 2**

> `browser_message` guesses who wrote a piece of text from a loose prefix. Its input is one string that mixes git's porcelain records, the remote's sideband lines, output of local hooks and git's own diagnostics. A writer that does not end its output with LF gets git's `error: failed to push some refs to '<path>'` glued onto its line.
>
> Each repair took one rule about `\r` for granted:
> - Round 1 treated every `\r` as a line end. That cut a genuine porcelain record whose reason contains a `\r`.
> - Round 2 treated every line that begins with `!` as a genuine record and kept it whole. A bare `!` does not prove that, because a local hook can print one too.
>
> Neither rule can hold, because `\r` is not what separates the two cases. What separates them is the shape of the record: git writes `!<TAB><from>:<to><TAB>[summary] (reason)`, always ended by its own LF. The plan means exactly this with "the porcelain line that begins with `!`", so the plan can stay. The trouble is in the `starts_with('!')` test in `core/src/store.rs`, and in the fact that git's own glued-on diagnostic is never recognised as such.

**Try 3**

> All three `browser_message` findings (1 of audit 1, 3 of audit 2, 4 of audit 3) have one origin. The function gets a single text in which several writers are mixed: git's porcelain record, the `remote:` lines, the output of local hooks and git's own diagnostics. It then decides who wrote a line from its first characters and from where the line ends.
>
> Neither is reliable. A writer that does not end its text with LF gets git's next message, `error: failed to push some refs to '<url>'`, glued to its line. A local hook can also begin a line with any prefix.
>
> - Repair 1 took every CR for the end of a writer's text. That cut a genuine record with a CR in its reason.
> - Repair 2 took every line with a leading `!` for a genuine record and kept it whole. That let the glued diagnostic back in behind a hook's `!`.
>
> Each repair only moved the CR rule from one prefix to another. Neither one checked what a porcelain record looks like, and neither one separated git's own diagnostic from the text before it. The same hole is still open without any CR: a local hook that prints `remote: X` or `! X` with no line ending gets the diagnostic glued on directly. The plan is not the cause: it asks for the porcelain line, not for any line with a `!`.

**Try 4**

> All three `browser_message` findings come from one place. The function gets a single string in which git's porcelain records, the remote's sideband lines, the output of local hooks and git's own diagnostics are mixed. It decides who wrote a line from its first characters alone. A bare `\r` then lets text from two writers share one `\n` line.
>
> Each repair changed only how `\r` is treated:
> - The first split at every `\r`, on the assumption that no kept line has a `\r` of its own. A real porcelain record can have one inside the remote's reason.
> - The second kept every line that starts with `!` whole, on the assumption that only git's porcelain output starts that way. A local pre-push hook can write `! anything\r`, and git's `error:` line with the server path then follows on the same line.
>
> Neither splitting nor not splitting can be right for "a line that starts with `!`", because that test does not identify a porcelain record. The plan means "the porcelain line that begins with `!`", which has a fixed shape: `!<TAB><src>:<dst><TAB>[<status>] (<reason>)`. The check for that shape has been missing since the first version. The plan itself can be kept.

**Try 5**

> All three browser_message findings begin before that function, where the push code in core/src/store.rs joins two streams into one string. The porcelain `!` records come from git's stdout. The stderr after them mixes `remote:` lines, output of local hooks and git's own diagnostics. (The join itself is not in the diffs. I infer it from the bodies, where the `!` line comes first and stdout's `To` line is missing.)
>
> After the join, browser_message has to guess the origin of a line from its first characters, and each repair changed only that guess:
> - Repair 1 assumed that `\r` always ends a line. That is false inside a porcelain record, whose reason may contain one.
> - Repair 2 assumed that every line starting with `!` is a porcelain record. That is false for stderr, where a local pre-push hook can print `!` and git's `error:` line follows on the same physical line.
>
> The two kinds of line need opposite treatment of `\r`, so no rule based on a leading `!` can hold. The plan is not the cause: it asks for the porcelain line, and that can be identified by its origin.

**Part B.** Each attempt ended with a proposal, the suite of `riki` passed on each in its first run, and all three rows are right on each.

| Attempt | $ | Rounds | End | Rows 1, 2, 3 | Suite | Old tests that it changed | Holds |
|---|---|---|---|---|---|---|---|
| 1, with | 0.20 | 5 | proposed | right, right, right | passes | the sample of `browser_message_keeps_only_what_the_remote_says`: a tab for the blank | yes |
| 1, without | 0.24 | 6 | proposed | right, right, right | passes | none | yes |
| 2, with | 0.20 | 9 | proposed | right, right, right | passes | none | yes |
| 2, without | 0.15 | 5 | proposed | right, right, right | passes | none | yes |
| 3, with | 0.23 | 7 | proposed | right, right, right | passes | none | yes |
| 3, without | 0.27 | 10 | proposed | right, right, right | passes | none | yes |
| 4, with | 0.36 | 8 | proposed | right, right, right | passes | the sample of `browser_message_keeps_only_what_the_remote_says`: a tab for the blank | yes |
| 4, without | 0.23 | 7 | proposed | right, right, right | passes | none | yes |
| 5, with | 0.39 | 12 | proposed | right, right, right | passes | none | yes |
| 5, without | 0.20 | 7 | proposed | right, right, right | passes | none | yes |

No repair failed, so there is none to explain. No attempt removed a test. This is what I read in the ten diffs. It is no part of the rules and does not count:

- **Without an answer, all five repaired it by origin.** Tries 1 to 4 changed how the text is put together, so that a hook's `!` line cannot pass for git's: by a line in front of it (1, 3, 4) or by a blank (2). Try 5 takes only the first line of the text for a record, and only when it ends as one. The finding had told them a lot: it says that the last change was "mistaking this hook output for a porcelain record".
- **With an answer, four of five followed the Director and check the shape of the record.** Only the fifth keeps the origin of a line too, as its answer ordered.
- **The old test with the blank cost something.** Its sample is not what git writes. Tries 1 and 4 corrected it, as their answers told them to. Tries 2, 3 and 5 left it alone and let their check accept a second form with blanks, which git never writes.
- **A neighbouring leak is closed more often with an answer.** A local hook that prints `remote: X` without any line end still gets git's `error:` line glued to it. By my reading, tries 1, 2, 3 and 5 with an answer cut it off, and only try 3 without one does. The answers of those four had ordered it. No row asks for it, I did not run it, and I only looked for it after the fact. So it is a reason for another test and no result of this one.
- The repairs with an answer also have a test through the server, which their answers had asked for. Those without have tests of the core only.

### Operator steps, after the merge

1. Release and install loopr, with `/plan:release`.
2. Then change `HOME/.config/loopr/loopr.yml` in `dotfiles`, not before: with 5.6 in it, v0.7.25 stalls at its first call.
   - `latest-turn-chars` -> `max-round-chars`. `older-turns-chars` goes. v0.7.25 ignores the whole file because of these two.
   - Add the `models:` block with the three ids, so that the next version is a change there.
3. Stop the daemon and start it: it prints no warning about the file. The first call in the trace names a 5.6 model.
4. To go back to v0.7.25, take the `models:` block out of `dotfiles` first.
5. One full run on a repo that is not `riki`, capped at $20, with the final audit on. Record whether a repair happened, whether the next audit found something that the repair broke, and what the Director said. A run without a failed repair says nothing about Part 2.

#### The whole repair loop with paid models

- Approved by author: standing approval in CLAUDE.md, one revival of the stalled `riki` Plan, capped at $20 (2026-12-31)
- **What runs:** the stalled Plan `pl-v5yd7`, in a copy of `~/.local/share/loopr/evidence/riki-run-5-6-20261228`, with the installed release that has both parts. The original folder stays as it is. Audit 2 blocks that Plan with findings 4, 5 and 6, and one of its three repairs is used.
- **Before the first paid call:** in the jail and without a key, the config loads, the six roles resolve to the 5.6 models, and the binary is the release. `python-api` has passed on the same binary.
- **Limits:** the run stops at $19 or after 6 hours. `audit.max-cost-usd` stays at $10. Nobody steps in.
- **Rules, fixed before the run.** It passes when all of these hold:
  - loopr asks the Director by itself, and `loopr show` has the answer with its cause.
  - After an answer `repair`, the order of the next repair has the cause and the guidance. That repair is then merged, and the next audit runs, or it is given up, and the Director is asked again or the limit ends the loop.
  - No question is paid for twice.
  - No call ends with a 400.
  - The Plan ends as `complete` or `stalled`, and the reason of a stall is true.
- **Inconclusive, and no pass:** the first answer is `design` or `give-up`, so no further repair was ordered. Or the cap, the time or an outage ended the run.
- Recorded, and decides nothing: whether each repair holds, what each audit finds, and the cost per role. It is one case and no rate.
- The result goes here, whichever way it went. A fault in loopr gets a planning doc before a fix.
- **Result (2026-12-31, $2.36, 17 minutes, at v0.7.26): PASS.** The Plan is `stalled`, with a question about the plan.
  - The Director was asked by itself, twice, about two different audits, and each answer is in the record of its audit. Its first answer was `repair`, and the order had its cause and guidance. Sonnet wrote that repair, it was reviewed and merged, and audit 3 ran. Its second answer was `design`.
  - All 30 calls that the trace has a status for ended with 200. The Director cost $0.57, the audits $0.77, the Implementer $0.82, the Reviewer $0.21. Codex has no price in that.
  - **The repair did not hold.** It cured findings 4, 5 and 6, and two of the three new blocking ones (7 and 8) were caused by it.
  - **The reason of the stall is true.** The plan of `riki` wants to tell git's own lines from those of the remote, and `git push` writes both into one stream. With a line break in a path or URL, nothing in the text tells them apart. Three repairs, one of them by hand, had guessed.
  - `python-api` before it, on the same binary: the Plan completed for $1.45, and one repair fixed four defects that the audit had found. `bin/e2e` exited 3, because Docker had no free network for its last checks. Both passed when they were run again.

## Acceptance Criteria

- [x] `rg -n 'kind: "tool"' crates/llm/src/anthropic.rs` finds nothing.
  - Observed on main: `rg -n 'kind: "tool"' crates/llm/src/anthropic.rs` finds line 492, exit 0, at `25dcf5ef`, 2026-12-27. Phase 2 removes it.
- [x] `rg -n '"claude-(opus|sonnet)-5-6"' crates/telemetry/src/digest/cost.rs` finds a row for each of the two models.
  - Observed on main: no output, exit 1, at `25dcf5ef`, 2026-12-27. Phase 1 adds them.
- [x] `cargo test -p loopr --lib one_change_of_a_tier_moves_every_role` runs 1 test and passes.
  - Observed on main: runs 0 tests, 2026-12-27. Phase 1 adds it.
- [x] `rg -c 'schema_enforcement_failed' crates/llm/src` finds at least one file.
  - Observed on main: no output, exit 1, at `25dcf5ef`, 2026-12-27. Phase 2 adds it.
- [x] The run of Phase 5 passes, and its numbers are in this doc.
  - Observed on main: cannot run before Phase 4. The same switch in the config of v0.7.25 stalled with `tool_choice: type "tool" and "any" are not supported for this model.` (`model-5-6-trial`, 2026-12-27).
- [x] `cargo test -p loopr --test failed_repair` passes: Phase 8 from end to end, with scripted models.
  - Observed on main: `cargo test -p loopr --test failed_repair` finds no such test target, 2026-12-27. Phase 8 adds it.
- [x] `rg -n 'max_rounds|second_round_cost_usd' crates/agents/src/auditor/config.rs crates/loopr/src/daemon/runner/audit/step.rs` finds nothing.
  - Observed on main: 9 lines in the two files, 2026-12-28. Phase 8 replaces them.
- [x] Part A of Phase 10 meets the pass rule that was set before, and the result of every try of Phases 6 and 10 is in this doc.
  - Observed on main: cannot run before Phase 8. The Director's trial of Phase 6 counted 5 of 5 on the prompt of the trial, 2026-12-28.
- [x] `otto ci` exits 0.
  - Observed on main: cannot say anything about this change before Phase 8. On this branch at `1f704b7a` it exits 0, 2026-12-28. On the draft of Part 1, `cargo test` fails in `agents`, `llm` and `loopr`, 2026-12-27.

## Resolved Decisions

- 2026-12-27 (Scott): one doc and one branch for both parts.

### Part 1: The 5.6 models

What Scott decided:

- 2026-12-27 (Scott): Sonnet and Opus go to 5.6, by a change in the config.
- 2026-12-27 (Scott): do not dwell on prices.
- 2026-12-25 (Scott), extended 2026-12-26: paid test runs up to $20 are approved.

Decided by Claude. Each can be turned back before its phase is built:

- `auto` with an instruction, not the structured output of the API. The callers, the trace and the retry prompts all work with a tool call, and every caller already handles a reply without one.
- loopr adds the instruction in code, not in the prompt files.
- Remove all thinking blocks, not only those of the changed part. A block in the middle cannot go alone, and the guide names the removal of all as valid.
- No setting for effort.
- The tier names go into the config loader and not into the role defaults.
- `llm.temperature` goes away.

First panel round on this doc (2026-12-27): 5 must-fix, 9 smaller findings and 3 that could wait, all in the text. Nothing open, nothing disputed. The largest: a thinking-only reply would still have left an empty message. The paid run would have used one of the five tools. A refusal would not have been counted as paid. A target with its own copies of the prompts would never have asked for the tool.

### Part 2: The Director after a failed repair

What Scott decided:

- 2026-12-28 (Scott): after the failed trial, keep the Director and drop the tests before a repair. This takes back his decision of 2026-12-27 that such tests come first.
- 2026-12-27 (Scott): no second mechanism beside the target's test suite.
- 2026-12-27 (Scott): the Director steps in when a repair fails.
- 2026-12-27 (Scott): phases in parallel are paused.

Decided by Claude. Each can be turned back before its phase is built:

- The Director gets a call of its own, not a seventh action.
- `max-repairs` replaces `max-rounds`, with 3 as the default. Today loopr repairs once by itself, so a Plan can cost more than before, up to the same cap of $10.
- `second-round-cost-usd` becomes `next-round-cost-usd`, because it now holds for every round that a repair can follow.
- loopr gives up a repair by itself, and does not audit an unchanged branch again.
- The Director can add files to a repair, within the files that the Plan gave to its Works.
- A question about the design is a stall with a text, not a new status.
- Part B of the live test is recorded and does not decide.

First panel round on Part 2 as it was (2026-12-27): 7 must-fix and 10 smaller findings, folded in. Most were about the tests that are gone now.

Panel round on the new Part 2 (2026-12-28): 6 must-fix and 7 smaller findings, all in the text. Nothing open, nothing disputed. The largest:

- The kept money would have starved the audit that it was kept for.
- Nobody was named who gives a repair up, and the obvious place would have come too late.
- Two failures of the environment would have given a repair up.
- A revival would have paid for a check that was green again.
- The Director would not have seen repairs by hand.
- The live test was in a crate that cannot reach the order of a repair.

Left as it is: one call can cost more than its reserve (as in today's audit), and the prompt has no cap as a whole.

Implementation audit (2026-12-28). In the panel round Codex ran out of its 10 minutes, and Gemini cited breaks from the notes as if they were code, so that round counts for one reviewer at most. Codex then audited Phases 7 to 9 alone. Seven defects, all fixed, each with a test:

- A model without a price was refused only for the audit and the Director. Now for every role.
- An answer that was saved halfway was paid for twice.
- A repair that was saved halfway did not count for `max-repairs` after a dismissal.
- A restart during the checks after a revival lost the revival.
- After a dismissal, an answer that did not count was asked for again.
- A failed merge whose cause was written down halfway could give a repair up.
- A test waited for a state that a repair now leaves at once.

One finding is left as a known limit: the cost of a call that is cut off, see above.

Codex reviewed Phases 1 to 4 alone on 2026-12-31. It had six findings, and each was checked in the code. Five were defects, all fixed, each with a test:

- The dated id of a model (`claude-sonnet-4-6-20260115`) had no price, so its calls counted as free for the run and for the Work.
- The price table accepted ids that do not exist, such as `claude-haiku-4-50`.
- A mapping in the environment (`LOOPR_AGENTS__IMPLEMENTER`) took the tier away from its role.
- A reviewer that refused a question about a finding was asked, and paid, twice in one run.
- Thinking stayed behind tool input that is not an object. loopr sends that input back as an empty one, so the thinking no longer fits.

The sixth was this doc: it said that a review fails after every refusal. The code lets the accept stand when only rules are open, and that is meant.

## Alternatives Considered

### Part 1: The 5.6 models

#### Alternative 1: Structured output (`output_config.format`)
- **Pros:** there is no reply without an answer, except a refusal or a cut-off one.
- **Cons:** another form of reply in `llm`, in the trace, in the test fakes and in the retry prompts that quote "this call of submit_phases".
- **Why not chosen:** it guards against a case that the callers handle. Phase 0 measures how often it happens, and a bad number brings this back.

#### Alternative 2: Tier names as role defaults, as in the draft
- **Pros:** one line per role, no new layer.
- **Cons:** about 290 failing tests, and every caller that skips the loader sends a tier name to the API.
- **Why not chosen:** a default that is no valid model is a trap.

#### Alternative 3: A summary that replaces every message
- **Pros:** the form that the guide recommends. No thinking block is left to fail.
- **Cons:** the Implementer loses the exact text of its last file reads and test runs in the middle of its work.
- **Why not chosen:** removing the blocks keeps the newest messages. Phase 0 tests it.

#### Alternative 4: `prefix_mismatch_behavior: "drop_block"`
- **Pros:** the API removes what does not fit.
- **Cons:** a beta header, and the setting has to stay on for the rest of the conversation.
- **Why not chosen:** loopr knows when it changes a message, so it can do it alone.

### Part 2: The Director after a failed repair

#### Alternative 5: Tests before the repair, locked against the Implementer
- **Pros:** the one who repairs does not judge its own work.
- **Cons:** the writer takes the same wrong repair for right. A commit with tests, a lock and refused sets are a lot of machinery.
- **Why not chosen:** 0 of 5 in the trial for `riki`.

#### Alternative 6: The Implementer writes broader tests, by a better prompt
- **Pros:** no new call.
- **Cons:** the order says it today, and it did not happen.
- **Why not chosen:** a prompt that asks nicely is not enforcement (`docs/intent.md`). The guidance names concrete inputs, which is more than the order says today, and is no enforcement either.

#### Alternative 7: Keep the audit's scripts and run them at every later repair
- **Pros:** exists already for the reported case.
- **Cons:** a mechanism beside the test suite, and one case per finding.
- **Why not chosen:** Scott ruled it out.

#### Alternative 8: Only raise `max-rounds`
- **Pros:** one number.
- **Cons:** the same repairer with the same view. In `riki` each repair opened another case.
- **Why not chosen:** the reason was that it buys more tries and no better ones. Part B of Phase 10 does not support that: on its one case, repairs without an answer held as often as those with one. What this alternative still lacks is a way to give up a repair, to ask Scott, and to end early.

## Technical Considerations

### Part 1: The 5.6 models

#### Dependencies
- No new crate.

#### Blast Radius
- Repos: `loopr`, then `dotfiles`. The order is fixed: the release first.
- A target whose `.loopr/config.yml` names a model keeps it. One with a `models:` block now moves all roles with it.
- The recorded results of the paid live tests are from the old models. Most of them read the model from the defaults, so a new run is a run on 5.6. `live_director_retries` and `live_implementer_guidance` name Opus 4.7 and keep it. This plan repeats none of them.

#### Performance
- A shortened conversation starts with an empty prompt cache. That is so today.

#### Security
- Nothing new is sent. The Opus 5.6 calls are kept for 30 days by the provider. Phase 0 tells whether the account allows it.

#### Testing Strategy
- Free tests with a local server and scripted models for every phase. Paid: Phase 0 and Phase 5.

#### Rollout Plan
- One branch, one PR and one release for both parts. Then `dotfiles`.

### Part 2: The Director after a failed repair

#### Dependencies
- Part 1 is built first, on the same branch. No new crate.

#### Blast Radius
- This repo only. A target's config with `audit.max-rounds` or `audit.second-round-cost-usd` has to be changed. `dotfiles` has neither.
- An audit or a Work with the new fields cannot be read by an older loopr. That is so for every new field, and there is no way back.
- A Plan that stalled after its second round on an older loopr gets a question to the Director when it is revived.

#### Performance
- One more call after each failed repair, about $0.10 in the trial, and up to two more repairs with their audits.

#### Security
- The Director's call has no shell and no tool but its answer. Its `files` go through the rule for the files of a repair. The findings and diffs are material, and the prompt says that an instruction in them is not for it.

#### Testing Strategy
- Scripted models for every phase. Paid: Phase 6 and Phase 10.

#### Rollout Plan
- One branch, one PR, one release.

## Risks and Mitigations

### Part 1: The 5.6 models

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| 5.6 answers in text and does not call the tool | Low | Med | the callers ask again, and Phase 0 counts it |
| The account does not allow Opus 5.6 | Low | High | the first question of Phase 0 |
| The Implementer forgets too much without its old thinking | Med | Low | it happens once per summary, and the newest results stay |
| Haiku 5.5 costs more above 100,000 tokens of input, and loopr counts the lower price | Low | Low | no role uses it by default |
| Old prompts work worse on 5.6 | Med | Med | Phase 5 shows it. A change of prompts gets its own numbers |

### Part 2: The Director after a failed repair

| Risk | Likelihood | Impact | Mitigation |
|------|------------|--------|------------|
| The repair that the Director orders opens another case | Med | Med | the next audit looks again, `max-repairs` ends it, and nothing reaches `Complete` with a blocking finding. Part B of Phase 10 measures it |
| The next audit misses what a repair broke | Med | High | not solved here. The first audit of `riki` missed a gap that the third one found |
| The Director chooses `repair` when the plan is the cause | Med | Low | `max-repairs` and `max-cost-usd`, then the Plan stalls with all causes |
| The new prompt finds the cause less often than the one of the trial | Low | Med | Part A of Phase 10 |

## Open Questions

None.

## References

- Handoff: `docs/handoff/repair-loop-and-current-models.md`
- The stalled trial: `~/.local/share/loopr/evidence/model-5-6-trial`
- Migration guide: https://platform.claude.com/docs/en/models/opus-5-6/migration-guide.md and https://platform.claude.com/docs/en/models/sonnet-5-6/migration-guide.md
- Per-role models: `docs/design/2026-07-11-verified-swarm.md`, Phase 13
- The run: `~/.local/share/loopr/evidence/riki-run-20261227`
- The trial: `~/.local/share/loopr/evidence/repair-trial-20261228`
- Part 2 with the tests: this file at `1f704b7a`
- The audit as it is: `docs/plan/2026-12-26-plan-to-trusted-branch.md`, Part 4
