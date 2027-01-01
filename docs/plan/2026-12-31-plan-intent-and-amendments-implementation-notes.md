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

### After the run

- **Result:** the Director passes with 5 of 5. Codex fails by the fixed rule: `keeps-riki` has 0 of 5, and the other three cases have 5 of 5.
- **The fault is in the preparation.** The amendment of `keeps-riki` has a sentence that breaks `[13]` in one case, and all five tries name it. The proof that the phase asks for (the suite and three stored scripts) does not reach that case. The amendment was not repaired and not asked about again, because the rules are fixed after the first paid call.
- **Open question for Scott:** by the doc, Phase 5 is not built. The other way is a new trial of this one case, with an amendment that keeps `[13]` at its word and rules of its own, fixed first. It costs no money of loopr. Nobody has started it.
- **For Phase 3:** `apply` has to refuse a new text that begins with the mark of a bullet, or take the mark away. The Director sent one in 1 of 5 tries, and the scratch `apply` made a list in a list of it.
- **For Phase 4:** the prompt asks for the smallest change, and the five answers change 2, 3, 4, 5 and 7 items. All five change `[13]`, so all would wait for Scott.
- **For a later trial:** a label "keeps every goal" needs a look at each sentence of the amendment against each protected item. Passing tests is not enough.

### Scott's answer, 2026-12-31

- "use the review-panel for the check, then continue the build". The doc is changed for it before Phase 1: Phase 5 is built, and it has a trial of its own with a corrected `keeps-riki`.
- "it would be nice if it worked somewhat well without having to do it. and that was an OPTIONAL setting the user could opt into". So Claude alone is the default for the check and for the final audit, and `codex` and `gemini` are switched on in `audit.reviewers`.
- The two open questions about `apply` and `protected` are settled in the doc: the words of a criterion can change when only its observation is under it, and a label at the head of the doc is protected. A new text that begins with the mark of a bullet is refused.
