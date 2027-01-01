# Telemetry grep cookbook

Common questions an operator asks of `events.log` and the grep that
answers them. The instrumentation behind each pattern is the
comprehensive-telemetry sweep:
[2026-05-09-comprehensive-telemetry.md](design/2026-05-09-comprehensive-telemetry.md).

The events file lives at:

```
~/.local/share/loopr/sessions/<session-id>/targets/<target-slug>/runs/<process-id>/events.log
```

It is line-oriented JSONL; pipe through `jq` to project specific fields.

## The trace

For what a run did (model calls, stages, tools, files), read the trace, not
`events.log`. It does not depend on the log level, and nothing in it is cut.

```
loopr -C <target> logs trace                        # timeline of the newest run that has a trace
loopr -C <target> logs trace --work <work-id>        # one Work
loopr -C <target> logs trace --work <work-id> --attempt 2   # one attempt of it
loopr -C <target> logs trace --full                  # with prompts, replies and outputs
loopr -C <target> logs trace --run <process-id>      # an earlier run
loopr -C <target> -o text logs trace | less          # the timeline through a pipe
```

Piped without `-o text`, it prints the lines of `trace.jsonl` unchanged, one
JSON object each, with `ts`, `kind`, the ids (`plan`, `work`, `attempt`,
`bundle`, `role`, `iteration`) and `data`. The kinds are `call`, `stage`,
`check`, `break`, `tool`, `turn`, `attempt` and `lost`.

A `check` line is one configured check of a review. A `break` line is one run of
the checks on code that the review broke on purpose, to see whether a new test
fails. A failed check is the wanted result there, so it has no `check` line: its
checks are in `data.checks`.

A request line with `messages_from` belongs to a conversation with tools: every
call of the implementer except the one for a summary. A `turn` line is one round
of it, that is one reply and the results of its tools. Its
`body.messages` holds only the messages that are new, and `messages_from` is the
position of the first. To put the conversation together, go through the lines of
one attempt: keep the messages before `messages_from`, drop the rest, add the
line's own.

**Which tests stayed green without their behaviour?**

```
loopr -C <target> logs trace \
  | jq 'select(.kind == "break" and .data.outcome == "weak")
        | {work, attempt, test: .data.test, file: .data.file, old: .data.old, new: .data.new}'
```

**What did the model reply when it was cut off?**

```
loopr -C <target> logs trace \
  | jq 'select(.kind == "call" and .data.stop_reason == "max_tokens") | .data.body.content'
```

**Which files did each attempt change or create?**

```
loopr -C <target> logs trace \
  | jq 'select(.kind == "attempt")
        | {work, attempt, changed: .data.changed, created: .data.created, deleted: .data.deleted}'
```

**What was a retry told?**

```
loopr -C <target> logs trace --work <work-id> \
  | jq 'select(.kind == "stage" and .data.stage == "implement" and .data.event == "input") | .data.input'
```

**What did an attempt of the implementer say and see, in order?**

```
loopr -C <target> logs trace --work <work-id> --full
```

Each call shows only the messages that are new, so the output reads as the
conversation.

**How much of each tool result was the implementer shown?**

```
loopr -C <target> logs trace --work <work-id> \
  | jq -c 'select(.kind == "turn" and .data.shown != null)
           | {attempt, round: .iteration, shown: .data.shown}'
```

`shown` has one `{shown, of}` per tool of the round, in the order of its `tool`
lines, in characters. The `tool` line has the whole result. `shown` is `null`
when the attempt ended before the model could read the results, and it is
missing in a trace from before the field. The timeline has it only with
`--full`.

**How big was the conversation at each round?**

```
loopr -C <target> logs trace --work <work-id> \
  | jq -c 'select(.kind == "call" and .role == "implementer" and .data.event == "reply")
           | .data.body.usage as $u
           | {attempt, iteration, stop: .data.stop_reason,
              input: ($u.input_tokens + ($u.cache_creation_input_tokens // 0) + ($u.cache_read_input_tokens // 0)),
              output: $u.output_tokens}'
```

Over `agents.implementer.compact-at-tokens`, a summary replaces the older
messages before the next round.

**When were older messages summarized, and what was left of them?**

```
loopr -C <target> logs trace \
  | jq -r 'select(.kind == "call" and .role == "implementer" and .data.event == "request")
           | select(.data.body.system | tostring | contains("context compactor"))
           | "\(.work) attempt \(.attempt) round \(.iteration)"'
```

The next call of the attempt has `messages_from` 0 and holds the summary in its
first message.

## Tools

**Which tools of the implementer failed, and what was the model told?**

```
grep '"message":"implementer: tool failed; the model is told"' events.log \
  | jq -r '"\(.fields.tool): \(.fields.error)"'
```

When the input did not fit, the error stops before it would quote the input. The
whole text is in the trace: `select(.kind == "tool" and .data.result == "error")`.

An attempt ends after five rounds in a row in which every tool failed.

**Which replies of the implementer were cut off?**

```
grep '"message":"implementer: your reply was cut off' events.log \
  | jq '{in_a_row: .fields.in_a_row, dropped: .fields.dropped, ran: .fields.ran}'
```

The fourth in a row ends the attempt. `dropped` is the tool whose request was not
complete, `ran` the number of requests before it.

**Which tool calls did the implementer make on `wk-XXX`?**

```
grep '"name":"tool\.' events.log \
  | jq -r 'select(.spans[]? | (.work_id // "") == "wk-XXX")
           | "\(.span.name) \(.span.path // .span.pattern // .span.command_chars // "-")"'
```

The `tool.<name>` span carries `tool_name`, `lane`, `path`/`pattern`/`command_chars`,
`working_dir`. Each tool call's success path emits a `"tool: ok"` debug event
carrying `elapsed_ms` and a per-tool size metric (`bytes` for
read/write/edit/bash; `match_count` for glob/grep/find; `entry_count` for list/tree).

> **Level note.** `tool.<name>` and `router.spawn` are **DEBUG**-level by design
> (per-tool-call spans are high-frequency; see `2026-04-24-instrumentation-sweep.md`
> level table). At the default `info` run level they do **not** appear in
> `events.log` — only the `info`-level `LaneRouter initialized` line does. To see
> per-tool/lane detail, run at `-l debug` (or read the per-Work fanout log at
> debug). Tool **failures** still surface at the default level via the spans'
> `err` directive, so a failed run is diagnosable without `-l debug`; only the
> verbose success trace requires it. (This is why an `info`-level e2e shows no
> `tool.*` spans — expected, not a gap.)

**Which lane was a bash command routed to, and how long did it take?**

```
grep '"message":"tool: ok"' events.log \
  | jq 'select(.span.name == "tool.bash")
        | {lane: .span.lane, elapsed_ms: .fields.elapsed_ms, exit_code: .fields.exit_code}'
```

**Did the router dispatch a tool through bwrap?**

```
grep '"message":"router: dispatched"' events.log \
  | jq '{lane: .fields.lane, sandbox: .fields.sandbox, timeout_secs: .fields.timeout_secs}'
```

## Lifeguard

**Did the lifeguard fire on action_hash 0xYYY?**

```
grep '"message":"lifeguard: action observed"' events.log \
  | jq -r 'select(.fields.action_hash == "0xYYY") | .fields.action_count' \
  | sort | uniq -c
```

The escalation message itself is at `WARN`/`ERROR` level and embeds
`action_kind=...`, `action_hash=...`, `action_count=...`,
`max_repeat=...` directly in the message string for cross-level
visibility.

**How many passes in a row did the Director go without a usable reply?**

```
grep '"message":"lifeguard: parse failure recorded"' events.log \
  | jq '.fields.consecutive_parse_failures' \
  | sort -n | tail -1
```

## Integrator

**What was the integrator's last phase before failure?**

```
grep '"name":"integrator.integrate"' events.log \
  | grep '"message":"integrator: phase begin"' \
  | jq -r '.fields.phase' \
  | tail -1
```

The phases run `preflight` → `git_sequence` → `validation` → `commit`. A
stalled integration's last visible phase is the answer.

**Which bundles got force-failed in this run?**

```
grep '"message":"integrator: failing all bundles"' events.log \
  | jq '{bundle_count: .fields.bundle_count, error: .fields.error}'
```

## Worktrees

**Which attempt + branch did `wk-XXX` land on?**

```
grep '"message":"worktree: allocated"' events.log \
  | jq 'select(.spans[]? | (.work_id // "") == "wk-XXX")
        | {attempt: .fields.attempt, branch: .fields.branch, base_sha: .fields.base_sha}'
```

## Bundle composition manifest

**What did this implementer change for `bd-ZZZ`?**

```
grep '"message":"implementer produced bundle"' events.log \
  | jq 'select(.fields.bundle_id == "bd-ZZZ")
        | {paths_added, paths_modified, paths_deleted, patch_id, diff_bytes}'
```

`patch_id` is a stable identifier from `git patch-id --stable`. Diffs over
1 MiB are recorded as `"oversize"` with `diff_bytes` carrying the byte count
so a runaway implementer is visible without paying the patch-id compute.

## Reviewer

**Which ACs did the reviewer verify on `bd-ZZZ`?**

```
grep '"message":"reviewer: ac evaluated"' events.log \
  | jq 'select(.fields.bundle_id == "bd-ZZZ")
        | {criterion: .fields.criterion, status: .fields.status, evidence: .fields.evidence}'
```

The roll-up is one event per review:

```
grep '"message":"reviewer: ac roll-up"' events.log \
  | jq '{bundle: .fields.bundle_id, count: .fields.ac_count,
         verified: .fields.ac_verified, failed: .fields.ac_failed,
         skipped: .fields.ac_skipped}'
```

On an accept, `evidence` is the run or check the reviewer cited for that
criterion, for example `run 2: uv run pytest -q`. On any other verdict every
criterion is unmet and `evidence` is the verdict's own text.

## Director

**Which Bundles did the Director route through accept?**

```
grep '"name":"director.accept_bundle"' events.log \
  | jq '{plan_id: .span.plan_id, bundle_id: .span.bundle_id}'
```

**How many passes went without a model call?**

A pass is skipped while something runs and the state is still the one that the model answered with `done`. It counts as another `done`. In the trace, the `direct` stage has `call_skipped: true`.

```
grep '"message":"director: model call skipped"' events.log \
  | jq '{plan_id: .fields.plan_id, skipped: .fields.skipped}'
```

`skipped` is the number in a row, 18 at most.

**How many times did the Director restart, and why?**

```
grep '"message":"director restart"' events.log \
  | jq '{restart: .fields.restart, reason: .fields.restart_reason, error: .fields.error}'
```

`restart_reason` is a closed enum: `llm_retryable`, `parse_failure`,
`context_failure`, `store_failure`, `id_failure`, `lifeguard_escalation`,
`need_help`.

**Which Plans are currently in escalation (Conservative or NeedsOperator)?**

```
grep '"message":"director.mode_change"' events.log \
  | jq 'select(.fields.to == "Conservative" or .fields.to == "NeedsOperator")
        | {plan_id: .fields.plan_id, from: .fields.from, to: .fields.to,
           trigger: .fields.trigger, iteration: .fields.iteration}'
```

`trigger` is a closed enum: `same_action`, `no_progress`, `escalation`,
`recovered`, `operator_note`. Recovery to Normal is also a `mode_change`
event with `to == "Normal"`; grep for `to=Normal` to find Plans the
operator pulled out of escalation via `loopr director chat`.

**Which retries did the Director order, and with which guidance?**

```
grep '"message":"the Director orders the next attempt"' events.log \
  | jq '{work_id: .fields.work_id, after_attempt: .fields.attempt,
         start: .fields.start, guidance: .fields.guidance}'
```

**Which replies of the Director could not be used, and why?**

```
grep '"message":"director: the reply cannot be used; asking again"' events.log \
  | jq '{plan_id: .fields.plan_id, iteration: .fields.iteration, why: .fields.why}'
```

`why` is the error of the parser, or which orders did not fit the state that
the Director was shown. Nothing of such a reply is carried out.

**How did the final audit of a Plan go?**

```bash
grep -E '"message":"(plan Active -> Auditing|the audit (begins again|is finished|has blocking findings).*|the Plan has left its audit)"' events.log \
  | jq '{ts: .timestamp, msg: .fields.message, audit: .fields.audit_id, outcome: .fields.outcome, to: .fields.to}'
```

The records are in `<target>/.loopr/taskstore/audits.jsonl`, one line per write, and the last line of an `id` counts.

**Which Plans were Stalled because another attempt would not help?**

```
grep '"message":"director: no further attempt; transitioning Plan -> Stalled"' events.log \
  | jq '{plan_id: .fields.plan_id, work_id: .fields.work_id, why: .fields.why}'
```

`why` says that two attempts failed the same way, that the operator stopped the
Work, or that a Work which it needs was given up.

**Which logs of attempts did the Director open, and which was it refused?**

```
grep -E '"message":"director: log of an attempt (opened|refused)"' events.log \
  | jq '{work_id: .fields.work_id, attempt: .fields.attempt,
         chars: .fields.chars, why: .fields.why}'
```

`chars` is the length of an opened log, `why` the reason of a refusal. After
three replies in one pass that got no log, the next one ends the pass, with
`director: it keeps asking for logs that it cannot have; ending the pass`.

**Which Plans were Stalled by the NeedsOperator grace timeout?**

```
grep '"message":"director: NeedsOperator grace exceeded' events.log \
  | jq '{plan_id: .fields.plan_id, needs_operator_iters: .fields.needs_operator_iters,
         grace: .fields.grace}'
```

**Which operator notes did the Director observe but not act on (idempotent edge)?**

```
grep '"message":"director: operator note observed; mode unchanged' events.log \
  | jq '{plan_id: .fields.plan_id, iteration: .fields.iteration,
         mode: .fields.mode, note_count: .fields.note_count}'
```

**Which Plans have a live Director right now?**

The per-iteration `DirectorStatusSnapshot` sidecar (`docs/design/2026-05-12-director-phase-2-followups.md` Item 3) is the authoritative answer for the running daemon; query it per-Plan via the CLI:

```
loopr director status pl-<plan-id>
```

For an after-the-fact reconstruction from `events.log`, grep `director iteration start` and partition by the highest-numbered iteration per `plan_id` (the highest iteration for each Plan is the freshest evidence of liveness; an old iteration with no successor means the Director task exited):

```
grep '"message":"director iteration start"' events.log \
  | jq -r '"\(.fields.plan_id) \(.fields.iteration)"' \
  | sort -k1,1 -k2,2n \
  | awk '{p=$1; v=$2} END {print p, v}'  # adapt for multi-plan grouping
```

## Per-record summaries

**Why did the attempts of a Work fail, and what did the Director say for each?**

```
less <target>/.loopr/records/works/<work-id>/summary.md
```

The section "Attempts" has the cause, the changed files, the guidance and the
reason of each one, and the command that shows its trace.

**Which files did a phase ask for, and who allowed them?**

The same `summary.md` has them under "Requests for files", with both reasons and
the goals, non-goals and decisions that the Director answered. The summary of the
Plan lists the allowed ones of all phases under "Files added to a phase". While it
happens, `loopr watch` prints the event `work.file_requests`. In the trace, the
question is a call with the role `director` and the id of the Work.

**Why did a Plan stall?**

`<target>/.loopr/records/plans/<plan-id>/summary.md` has it under "Stalled", and
`loopr show <plan-id>` as `stalled_reason`. While it happens, `loopr watch`
prints the event `plan.stalled` with the same `stalled_reason`.

**What did the final audit find, and does something block?**

The same `summary.md` has the verdict of the last audit under the status, and one
section per round with what blocks, what is only recorded, and the command that
overrules a finding. `loopr show <plan-id>` has the same as `audits`, the last round
first. While it runs, `loopr watch` prints `audit.started`, `audit.ended` and
`audit.dismissed`, and `plan.terminal` has the verdict as `final_audit`, or that the
audits cannot be read. In the trace,
an audit is the stage `audit`, and its calls and checks have the role `auditor`.

**Did loopr change the plan, and who agreed?**

The same `summary.md` has "Changes to the plan", with the old and the new words, who
made each change, whether it is applied, waits or is void, and what each reviewer of it
said. `loopr show <plan-id>` has the same as `amendments`. While it happens, `loopr
watch` prints `plan.amendment.waiting` and `plan.amendment.applied`. In the trace, it is
the stage `amend-plan`, and the question is a call with the name `check_change`.

**What was the terminal state and attempt count for every Work in this run?**

```
grep '"message":"work: terminal-state summary"' events.log \
  | jq '{work_id: .fields.work_id, terminal_state: .fields.terminal_state,
         attempts: .fields.attempt_count}'
```

**Did the Plan complete, and what's the breakdown of child Work outcomes?**

```
grep '"message":"plan: terminal-state summary"' events.log \
  | jq '{plan_id: .fields.plan_id, terminal: .fields.terminal_state,
         total: .fields.total_works, done: .fields.works_done,
         failed: .fields.works_failed, blocked: .fields.works_blocked}'
```

## Cross-stage correlation

Every event under a Work-scoped span carries `work_id` somewhere in the
ancestry — either on the immediate `span` or in the `spans[]` array. To
follow one Work through every stage:

```
grep '"work_id":"wk-XXX"' events.log
```

The per-Work fanout file at `<run-dir>/work/wk-XXX.log` materializes the
same data as a pretty-formatted log filtered to that Work; for ad-hoc
queries, prefer the JSON `events.log` plus `jq`.
