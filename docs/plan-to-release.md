# From plan to release, by hand

**Author:** Scott A. Idler
**Snapshot:** 2026-12-25, from an internal page I keep. Skill behavior is from plan 0.3.4 and pr 0.9.7.

These are the nine steps I use with Claude Code to take a change from an idea to a released version. I write very little of the code. I describe the change, approve the plan, answer the questions only I can answer, and decide on the merge.

Loopr takes over the build and the audit. Planning stays upstream, and I still merge. See [intent.md](intent.md).

## Terms

- **Session:** one conversation with Claude Code. It remembers what was said and done, up to a size limit.
- **Skill:** written instructions for one job, started with a slash command. Claude can also start one itself.
- **Agent:** a second Claude that the session sends off with one task. It has its own memory and returns a short report.
- **Hook:** a script that runs before or after an action and can block it. The model cannot talk its way past a hook.

## The nine steps

Work can go backwards in three places. A review finding reopens the plan, an audit finding reopens the build, and red CI or a comment keeps the watch going.

### 1. Plan: `/plan:create <what you want>`

Turn a request into a document that someone else could build from.

- **Me:** describe the change and why it matters.
- **Session:** drafts the doc, then rereads it up to five times for correctness, clarity, edge cases and polish. Splits the work into phases.
- **Agents:** `plan:design-research` reads the code first. It returns the cause, the files involved and a draft list of phases.
- **Has to pass:** `plan-gate check`. No open questions, and every criterion already run once.
- **Comes out:** a planning doc in `docs/plan/`.

### 2. Review: `/plan:review <doc>`

Two models from other companies try to break the plan before any code exists.

- **Me:** nothing, unless I want to override a decision.
- **Session:** fixes the plan for each finding it agrees with, and argues back with evidence on the rest.
- **Agents:** `plan:review-panel` runs an Architect on Gemini and a Staff Engineer on Codex at the same time. Both can only read. It then checks their claims against the code.
- **Has to pass:** every finding is fixed or answered. A doc gets three rounds at most.
- **Comes out:** one list of findings: must-fix, cheap win, defer.

### 3. Build: `/plan:build <doc>`

Each phase goes to a new agent that writes the code and the tests.

- **Me:** read the plan and say build.
- **Session:** makes a branch, sends out one phase at a time, and checks each report before it sends the next.
- **Agents:** `plan:phase-implementer` builds one phase on the model the plan names, runs CI, and makes one commit.
- **Has to pass:** CI for each phase. New tests fail when the code is broken on purpose.
- **Comes out:** a local branch with one commit per phase. Nothing is pushed.

### 4. Audit: `/plan:review <doc> implementation audit`

The same two reviewers compare the finished code with the plan, line by line.

- **Me:** nothing. The build step starts it.
- **Session:** sends any fix to another agent, then runs the acceptance criteria again.
- **Agents:** the panel looks for skipped steps, and for behavior that changed without anyone saying so. It can run the old and new versions side by side.
- **Has to pass:** every criterion passes and no must-fix finding is open.
- **Comes out:** one more commit, if the audit found something.

### 5. Open PR: `/pr:create`

Write a pull request that a reviewer can act on.

- **Me:** answer what the diff cannot: usually why, and how risky it is.
- **Session:** looks for other PRs that make the same change, and suggests a split if there are two ideas in one. Then writes five sections: Why, What changed, How to review, Validation, Risk.
- **Agents:** none.
- **Has to pass:** `create.py` refuses a description with a missing section, or a risk rating that is too low for the files changed.
- **Comes out:** an open PR with a risk rating.

### 6. Watch: `/pr:watch <url>`

Stay with the PR until it can merge.

- **Me:** pick the reply to each human reviewer. Then get the approval and merge.
- **Session:** sleeps until something happens. Then it fixes red CI, and fixes or answers each CodeRabbit comment. After a push, `/pr:revise` updates the description.
- **Agents:** none.
- **Has to pass:** no failing check and no unanswered comment. It never merges.
- **Comes out:** a PR that is ready to merge.

### 7. Release: `/plan:release`

Tag the new version, install it, and prove that it runs.

- **Me:** say when to ship.
- **Session:** `bump --gates` asks GitHub whether the branch is protected. If it is, the version bump goes in the PR, so I often run this step in place of `/pr:create`. If it is not, the session releases straight away.
- **Agents:** `plan:release-driver` waits for the merge, then tags, installs, and checks the version.
- **Has to pass:** the version in the tag matches the PR, and the installed program reports that version.
- **Comes out:** a tagged release that someone has run.

### 8. Shakedown: `/cli-shakedown`

Use the new command-line tool the way a person would.

- **Me:** ask for it. This is the step I skip most.
- **Session:** finds every command and flag, runs the read-only ones on live data, and feeds the output of one into the next.
- **Agents:** none.
- **Has to pass:** no script here. It is a report I read.
- **Comes out:** a field guide with tested examples.

### 9. Clean up: `/plan:cleanup`

Remove the branches and extra checkouts that the work left behind.

- **Me:** type the command after the merge.
- **Session:** lists what merged, including squash merges that git itself misses, and deletes only that.
- **Agents:** none.
- **Has to pass:** `plan-cleanup` decides what merged. A folder with unsaved changes is always kept.
- **Comes out:** a clean checkout of the default branch.

## The gates

A model will say "done" when the work is not done. So most steps end in a check that a script runs, and work stops there until the check passes.

| Check | Runs at | Blocks when |
|---|---|---|
| `plan-gate` | Plan, Build | A question is open, a criterion was never run, or an approval is missing |
| `plan-panel` | Review, Audit | A fourth review round starts without my order, or a later round has nothing open to review |
| `plan-bite` | Build | A new test still passes after the script breaks the code it covers |
| `otto ci` | Build, Watch | Lint, compile, or any test fails |
| `create.py` | Open PR | A section of the description is missing, or the change duplicates open work |
| `bump`, release agent | Release | It cannot tell whether the branch is protected, or the version does not match the PR |

### Acceptance criteria get run before the build

A criterion written from the design is often wrong. It names a flag that does not exist, or expects a failure from a command that succeeds. So the plan step runs each one against the current code and writes down the result:

```text
- [ ] `<tool> --no-retry-429 user list` parses the flag
  - Observed on main: error: unexpected argument '--no-retry-429' found, exit 2
```

The failure is expected here: the flag did not exist yet.

### A step ends only when every line is a yes

```text
Doc complete: yes (5/5 passes)
Reviewed: yes (1 round, 0 open, 0 disputed)
Ready to build: yes
Next: /plan:build docs/plan/...
```

## One run, traced

On 2026-12-16 I shipped a change to a command-line tool that calls a rate-limited API. Several copies of the tool on one machine could go over the limit together, and the change gave them one shared budget. It touched 52 files. Minutes come from the session transcript.

| Minute | Who | What |
|---|---|---|
| 0 | Me | I hand over the notes: the summary of a handoff file from an earlier session |
| 0 to 3 | Agent | Research agent reads the code and sends back a brief |
| 3 to 6 | Session | Writes the plan: four phases, each with a model and its own criteria |
| 6 to 12 | Agent | Review panel: 4 must-fix, 10 cheap wins, 7 deferred |
| 12 to 14 | Session | Fixes the plan. It accepted every finding, so there was no second round |
| 18 | Me | I type `/plan:build` |
| 18 to 25 | Agent | Phase 1, Sonnet: a flag to stop on a "too many requests" error |
| 26 to 33 | Agent | Phase 2, Opus: the shared budget, the hardest phase |
| 34 to 38 | Agent | Phase 3, Opus: the flag that sets the rate |
| 38 to 40 | Agent | Phase 4, Sonnet: README and code docs |
| 41 to 49 | Agent | Review panel audits the code: 1 must-fix |
| 49 to 53 | Agent | An Opus agent fixes the audit findings |
| 54 | Me | I type `/plan:release`. The repo is protected, so the release goes through a PR |
| 54 to 56 | Session | Writes and opens the PR |
| 55 | Me | I answer one question: keep the docs in the same PR |
| 56 to 82 | Session | Watches the PR and fixes two CodeRabbit comments |
| 56 to 86 | Agent | Release agent waits for the merge, tags, installs, runs the acceptance commands |
| 65 (approximate) | Me | I point at a red check that the watcher missed |
| 65 to 69 | Session | Fixes CI and both comments in one commit |
| 86 to 87 | Session | The installed program reports the new version, and all five acceptance checks pass |

**Where I had to step in:** the notes, `/plan:build`, `/plan:release`, one question about the PR, the red check, and the merge. Loopr has to handle the build start and any miss like the red check without me.

### The two reviewers disagreed, twice

- **On the plan:** the Architect approved it as written. The Staff Engineer said it was not ready to build. The panel agent checked the Staff Engineer's four must-fix findings against the code, and all four held up. One of them: a planned test could pass with the feature removed.
- **On the code:** the Architect called it complete. The Staff Engineer found that if the machine's clock moved backwards, every copy of the tool would hang. The panel reproduced it.

So why pay for two different models? They miss different things.

### The part that broke

- After the PR opened, one test failed in CI and the watcher said nothing.
- The watcher only woke for checks that GitHub marks as required, and this repo marks none. It treated the failure as optional.
- The test had a timing bug. The watcher had a design bug.
- The rule that came out of it: in a repo with no required checks, every failing check counts as required.

That is how many of these rules got here: something went wrong once, then we wrote the check.

## How much I use it

The 90 days up to 2026-12-25, on my main machine: 1,602 interactive sessions, of which 279 used a plan, review, build or release step. The counts below cover those 279.

| Step | Sessions | I typed it | Claude started it |
|---|---|---|---|
| `plan:create` | 141 | 76 | 74 |
| `plan:review`, audits included | 227 | 1 | 227 |
| `plan:build` | 146 | 97 | 49 |
| `pr:create`, since October 19 | 60 | 10 | 55 |
| `pr:watch` | 86 | 18 | 84 |
| `plan:release` | 110 | 19 | 91 |
| `cli-shakedown` | 26 | not counted | not counted |
| `plan:cleanup`, since December 17 | 8 | 5 | 3 |

- One session can count in both of the last two columns.
- **Models:** the plan tags each phase with a model. Sonnet gets wiring and docs, and Opus gets the hard logic. Of 963 phase jobs, 487 went to Sonnet, 475 to Opus and 1 to Fable. Opus has built most phases since late November.
- **Handoffs:** 68 of the 279 sessions used `/handoff`. It writes a file with the next action, the branch, and a command to test each blocker. The next session reads it and starts working.

**How I counted**

- A script read each transcript, including the agents' own, and counted skills and agents. A forked session repeats its parent's history, so each call counts once.
- Older names of a step count under the new one.
- My laptop is not included.
- The counts say how often I use a tool. They do not measure whether the process makes better software.

## Not for a one-line fix

Do not use all nine steps for one. Commit it, run `/pr:create`, and move on.

## Further reading

- [Building effective agents](https://www.anthropic.com/engineering/building-effective-agents), Anthropic: gates between steps
- [Effective context engineering for AI agents](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents), Anthropic: why each phase gets a new agent
