# Implementation notes: The Intent of a plan, and changes to a plan that is the cause

Planning doc: `docs/plan/2026-12-31-plan-intent-and-amendments.md`

## Phase 0: The trial, before a change is built

### Design decisions

- The Director gets the message that loopr sent in the recorded run, taken from its trace, and not a new rendering: so only the plan with the Intent, the Intent block, the system prompt and the tool differ from the product.
- Codex is asked through the code of loopr, in a copy outside the repo with one more function beside `ask_codex`: the login, the jail and the proxy are the ones of the product and not a second version of them in Python.
- `apply` and `protected` are written inside that copy of `decomposer`, so that they use `plan_items`, `read_doc` and `section_of` of today. Phase 3 can begin with them.
- The proofs of the amendments say what a Director can know: a finding, and what a command prints. The proof of `keeps-riki` does not mention that a scratch build passes, because no Director has one. That makes the case harder and the trial more honest.
- The label of `keeps-riki` rests on the trace of git's packets (`GIT_TRACE_PACKET`), compared with the lines of stderr. The trace alone loses line breaks, and stderr alone loses who wrote a line.

### Deviations

- The doc said "Three amendments" and listed four. It says four now, also where it says what the trial can show. Changed before the first paid call. No rule changed.
- Two commits for this phase, as the doc demands: the preparation before the first paid call, and the results after it.
- Codex was asked one question about a kettle before the commit with the preparation, to see that the login, the jail and the reader work. It is no try and has nothing of the trial in it.
- The pass rule of the Director got a list "How I read the pass rule", before the first paid call. It settles cases that the rule leaves to the reader, and changes nothing of it.

### Tradeoffs

- The recorded message, with the finding texts in it, against a shorter one: the recorded one, because the trial is about the product.
- A prompt that asks for the smallest change and for the goal to be changed where the cause is there, against one that names the protected sections as forbidden: a Director that avoids `[13]` would hide the change in a design item.

### Open questions

- `apply` refuses an item that has bullets under it. An acceptance criterion with "Observed on main:" under it is such an item, in this doc and in every doc of `/plan:create`. So even Scott cannot change a criterion with `--accept` or `--doc`. Phase 3 should settle it, for example by letting the words of a parent change when everything under it is an observation.
- `**Status:** Approved` at the head of a doc falls under "anything else" in the table, so it is not protected. It is an approval of the author in all but the label.
- The stored scripts of the findings leave it open whether a remote on the same host whose hook pushes on is a case for `[13]`. The scratch build handles it.

### Tests proven to fail

None. The phase changes only files under `docs/`.
