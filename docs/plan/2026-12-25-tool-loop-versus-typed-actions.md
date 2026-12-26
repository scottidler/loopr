# Analysis: the tool loop versus the typed actions

**Author:** Scott A. Idler (drafted with Claude)
**Date:** 2026-12-25
**Status:** In Review
**Crates touched:** none (analysis of `llm`, `tools`, `agents`, `context`)

## Answer

- The old loop failed because the model never had to stop and wait for a result. The new loop makes it wait.
- "Typed" was true only inside loopr. Nothing constrained the model: it wrote free text, and loopr searched that text for JSON.
- The JSON format was not what broke. The three failed runs logged zero parse failures.
- Both loops met the same obstacle in the same file. The old one asked for 956 actions there, and loopr ran 10. The new one asked for 43, ran 43, and solved it.
- The new loop fixes "can loopr finish this plan". It does not fix "is the result right": 2 of 8 builder's-job checks still fail.
- This rests on one completed run. Most of the new loop's error handling has never run against a live model.

## Two corrections to the names

**"Typed, constrained"**

- `AgentAction` was a Rust enum with five variants: `run_tool`, `commit_changes`, `propose_bundle`, `done`, `need_help`.
- loopr applied the types after the reply had arrived. The API got no `tools` field: 24 of 24 implementer requests in run 3 lack it.
- `run_tool` held its input as raw JSON (`serde_json::Value`), so even the enum did not check a tool's fields.
- The prompt listed each tool as a name and a description. loopr had the input schemas, and `tools-list.pmt` left them out.

**"The v4 version"**

- It is a port with changes, not v4's code.
- In v4, the chat, the Director and the `delegate` tool used the loop (`run_tool_loop`). v4's implementer did not. It parsed typed actions, as v5's did.
- So the fourth `whitespace` run is the first time that this loop built code in loopr.

## The three versions

- **v4 loop:** `src/tools/agentic_loop.rs` on branch `v4`
- **Typed actions:** `crates/agents/src/implementer.rs` and `parse.rs` at `e440b77f`, the build of run 3
- **New loop:** `crates/agents/src/implementer/rounds.rs` and `conversation.rs` at `399de2bb`, the build of run 4

### How a turn works

```text
typed actions (old)                      tool loop (new)

loopr -> one new user message            loopr -> the whole conversation + 13 tools
model -> free text with JSON arrays      model -> tool request, and it STOPS
         nothing makes it stop           loopr -> runs it, adds the result
loopr -> runs the first array            model -> reads the result, goes on
         drops all later arrays
loopr -> builds a new message
```

### Side by side

| | Typed actions (v5, old) | v4 loop | New loop (v5) |
|---|---|---|---|
| How the model asks | JSON array in free text | API tool request | API tool request |
| Tools sent to the API | none | yes, with schemas | yes, with schemas |
| What ends a reply | the model decides, or the token limit | the tool request | the tool request |
| Memory between turns | loopr rebuilds a text of past output | conversation | conversation |
| The model sees its own earlier replies | no, only labels of what ran | yes | yes |
| Several tools in one reply | in order | side by side, while the reply arrives | in order |
| Bad input for a tool | extra request for a correction | becomes `{}` without a word | error result, with the reason |
| Tool that failed | extra request for a correction | error result | error result |
| Red test | normal result | counts as a failed tool | normal result |
| Cut-off reply | runs the complete actions of the first array | leaves a request without a result | runs the finished requests, names the dropped one |
| Size limit for results | 100,000 characters for the last turn, 100,000 for older ones | 32,768 per result | 50,000 per result, 100,000 per round |
| Long conversation | drops older output | shortens old results every turn, summary at 150,000 tokens | summary at 150,000 tokens, else unchanged |
| Prompt cache | system prompt only | system prompt and tools | system prompt, tools and all earlier rounds |
| Turns per attempt | 20 | set by the caller | 100 |
| End of the attempt | an action | the model stops asking | an ending tool, or `forced::propose` |
| Scope check, recorded runs, cost cap | yes | no | yes |

The "old" column describes run 3's build. Runs 1 and 2 used earlier states of the same loop, see below.

## What happened in the four runs

Same goal, base commit, answer key and jail each time. Only loopr changed.

| | Run 1 | Run 2 | Run 3 | Run 4 |
|---|---|---|---|---|
| Loop | typed | typed | typed | tool loop |
| Build | `f05d779e` | `ea36cafa` | `e440b77f` | `399de2bb` |
| End | stalled, 411 s | stalled, 441 s | cost cap, 2,375 s | complete, 742 s |
| Works merged | 0 | 0 | 0 | 2 of 2 |
| Implementer calls | 60 | 9 | 23 | 118 |
| Implementer output tokens | 16,486 | 27,119 | 162,227 | 39,691 |
| Longest reply, tokens | 779 | 8,192 (limit) | 20,000 (limit) | 8,698 |
| Implementer cost | $3.16 | $0.81 | $4.06 | $3.02 |
| Parse failures logged | 0 | 0 | 0 | no parser left |

Implementer cost is at list price in all four runs. loopr's wrong price was the one for Opus, and the implementer is Sonnet.

### Why each typed run failed

**Run 1: the model could not see what it had read**

- loopr kept the first 4,000 characters of a turn's output. `src/walker.rs` alone has 11,435.
- The agent read the same files again for 60 turns and changed nothing.

**Run 2: one long reply ended the attempt**

- A reply reached 8,192 tokens. loopr treated that as fatal and dropped its text and the attempt's edits.
- That happened in all three attempts.

**Run 3: the model did not wait**

- Those two causes were fixed by then. The next section shows what was left.

**Which of these belong to the design**

- **Run 3:** yes. As long as the model writes commands as text, nothing makes it stop after one.
- **Run 1:** partly. A rebuilt history needs a size limit, but 4,000 was a bad value and got fixed.
- **Run 2:** mostly no. The limit was too low, and the handling was wrong. Packing all actions into one reply did make long replies more likely.
- The planning doc gives one cause for all three. It has the right component, and it overstates the mechanism for runs 1 and 2.

## Run 3 in detail: commands without results

One attempt and the start of a second. "Asked" counts the actions in the reply, "ran" the ones that loopr carried out.

| Attempt, turn | Arrays | Asked | Ran | Output tokens | Cut off |
|---|---|---|---|---|---|
| 1, turns 1-11 | 1 each | 27 | 27 | 14,555 | no |
| 1, turn 12 | 242 | 250 | 2 | 20,000 | yes |
| 1, turn 13 | 194 | 196 | 1 | 20,000 | yes |
| 1, turn 14 | 7 | 7 | 1 | 1,442 | no |
| 1, turn 15 | 155 | 155 | 1 | 20,000 | yes |
| 1, turn 16 | 187 | 188 | 1 | 20,000 | yes |
| 1, turn 17 | 1 | 1 | 1 | 849 | no |
| 1, turn 18 | 7 | 9 | 1 | 1,238 | no |
| 1, turn 19 | 109 | 109 | 1 | 16,303 | no |
| 1, turn 20 | 40 | 41 | 1 | 6,103 | no |
| 2, turn 1 | 161 | 171 | 2 | 20,000 | yes |
| 2, turn 2 | 6 | 7 | 1 | 1,737 | no |
| 2, turn 3 | 137 | 137 | 1 | 20,000 | yes |
| **Total** | | **1,298** | **41** | **162,227** | **6** |

- 97% of the actions that the model wrote never ran.
- Output tokens were $2.43 of the implementer's $4.06.
- The six cut-off replies took 1,444 of 2,030 seconds of model time.

(The planning doc says "Five cut-off replies held 960 actions, and loopr ran 7". That leaves out the sixth. All six held 1,097, and loopr ran 8.)

### When it broke

- Turns 1 to 11 were clean: one array each, and every action ran. The model can plan reads and edits ahead.
- It broke at turn 12, when the agent had to investigate. A test failed, and each next command depended on the answer to the last one.
- So the old loop could carry out a list. It could not explore.

### The model invented the state of the world

With no result to read, the model took the silence for an answer. In turn 19 it wrote 108 commands and then this:

> The bash tool is not returning any output for any commands, including simple 'echo OK'. [...] This iteration is #19 and bash is completely non-functional

- `bash` worked. Every `bash` command that loopr ran in turns 12 to 19 returned exit code 0.
- That `need_help` was in a later array, so loopr dropped it too. Otherwise a false report would have ended the attempt.
- The day before, a `python-api` run showed the same: a reply with an invented test result, then a commit and a proposal that relied on it (`docs/plan/2026-12-24-dropped-action-arrays-and-reviewer-test-ownership.md`).

### Telling the model did not help

- The prompt said to send one array per reply, and never to write tool output itself.
- After a bad turn, the next prompt said how much had not run. The prompt of turn 19 held six such notes, and the reply had 109 arrays.
- Dropping the later arrays was still right. Running them would have carried out commands based on invented results.

## The same obstacle in both loops

This is the closest thing to a controlled comparison. The plan names `a[` as a bad glob, and the `ignore` crate accepts it. So the test `malformed_child_gitignore_counts_an_error` fails until the agent finds another pattern. Both runs hit it.

| | Run 3, turns 12-20 | Run 4, rounds 14-56 |
|---|---|---|
| Actions asked for | 956 | 43 |
| Actions run | 10 | 43 |
| Output tokens | 105,935 | 13,148 |
| Model time | 1,246 s | 218 s |
| Cost | $2.55 | $1.01 |
| Cost per action run | $0.25 | $0.02 |
| Model time per action run | 125 s | 5 s |
| Solved | no | yes, with `[z-a]` |

How run 4 solved it, one result at a time:

1. Round 42 looks up the flag `allow_unclosed_class` in the crate's source.
2. The result shows its default, `true`. So `a[` is valid.
3. Rounds 44 to 52 look for a pattern that is never valid.
4. Round 53 settles on `[z-a]`, because the source has an `InvalidRange` error for it.
5. Rounds 55 and 56 change the code and the test. In round 57 the tests pass.

Run 3 looked at the same crate. It got one or two answers per turn and guessed the rest. Its attempt ended at the turn limit, and the reviewer rejected it with this failing test as the first reason.

## What the port changed against v4

### Bugs of v4 that were left behind

The planning doc lists seven. It reproduced the first four with a failing test on `v4`.

- A request without a result after a cut-off reply, which the API rejects
- Text cut in the middle of a character, which panics
- Characters broken at the border of two network chunks
- Tool input that is not valid JSON turned into `{}`
- A stream that broke off counted as a finished reply
- Tools run side by side, so two edits can collide
- Old results shortened every turn, which breaks the prompt cache

### The change that made it affordable

- v4 marked the system prompt and the tools for the cache, and not the conversation. The new loop also marks the last message.
- In run 4, 98% of the implementer's 6.6 million input tokens came from the cache.

| | Implementer cost of run 4 |
|---|---|
| As it was | $3.02 |
| With v4's cache markers and its shortening of old results (estimate) | about $14 |
| With no cache at all | $20.50 |

The driver stops a run at $18. The estimate assumes that the agent would have taken the same steps with shortened results.

### Added for v5

- Scope check, recorded runs for the reviewer, and the cost cap, all inside the loop
- No commit, `propose_bundle` or `done` after a tool of the same reply failed
- An end after five rounds in which every tool failed. v4 only gave a hint and went on.
- A red test is a normal result. In v4 any nonzero exit code counted as a failed tool.
- The first message stays whole after a summary. v4's summary replaced the task as well.

## Why v5 got the typed loop in the first place

- The March design had already rejected typed actions: "The action-based system is fundamentally limited", and "LLM must predict all actions upfront". Run 3 is that sentence, measured.
- Its last step, moving the implementer to the loop, was not done in v4.
- In April, `docs/design/2026-04-21-implementer.md` ported v4's old implementer to v5 as "battle-tested". It does not mention the March design.
- It did consider a tool, and rejected it: "v3/v4 tested free-form and showed fewer parse failures than tool-constrained".
- That compared the wrong things. The tool in question wrapped the whole action list in one forced call, so the model would still not have waited for a result.
- It also chose by parse failures, and those were zero in all three failed runs.

## What run 4 does not show

**The loop finished, but the result has defects**

- 2 of 8 builder's-job checks fail. One is the most severe kind: the fixer rewrites a file outside the target through a symlink.
- 3 plan bullets are missing, and loopr's tests missed 2 of 6 deliberate breaks.
- The decomposition lost the symlink rule before the loop started. The other failure, on a deleted file, is a mistake of the build that the reviewer missed.

**The loop was not the only change between runs 3 and 4**

- Turn limit from 20 to 100. The first Work took 97 rounds, so the new loop with the old limit would not have finished it.
- Correct Opus price, and far fewer Director calls (145 to 7). With those two, run 3 would have stopped later.
- Tools `list`, `tree` and `find`, streaming, and the end of long output kept.
- Not tested: the old loop with 100 turns. Run 3's turns 12 to 20 speak against it: $0.28 and 138 seconds of model time per turn, for about one action.

**Most safety code has not run live**

| Part of the new loop | Times used in run 4 |
|---|---|
| Error result for a failed or refused tool | 0 |
| Handling of a cut-off reply | 0 |
| Reminder after a stop without a tool | 0 |
| Summary of older messages (largest input: 87,925 tokens) | 0 |
| End after failed rounds, refusal, `forced::propose` | 0 |
| Notice "10 rounds are left" | 1 |

These parts have tests with a scripted model, and no live evidence.

**It was close to the limit**

- The first Work used 97 of 100 rounds. At the limit, loopr proposes whatever is there.
- 43 rounds went into the `a[` obstacle, which is the plan's fault.
- 17 rounds (60 to 76) went into running the built program once. It creates a log folder in the home directory, and loopr's own sandbox for `bash` (`crates/tools/src/sandbox.rs`) leaves only the worktree writable. The agent found out by trial. The comparison doc does not mention this.
- 110 of 118 replies asked for one tool only. The prompt asks for the commit and the proposal in a single reply, and the agent used two in both Works.

**It is one run**

- Nothing here says how often the new loop finishes.

## Conclusion

- Replacing the loop was right. Run 3's failure follows from the design, and prompt rules did not stop it.
- The gain is the wait for each result. API schemas are a side benefit, because format errors were not the problem.
- Do not bring typed actions back for any role that has to explore. They still fit where one reply is one judgment, as with the Director.
- The next failures are outside the loop: requirements lost in the decomposition, and tests that cannot fail.

## Open points that this analysis found

Observations only. None of them is planned here.

- Cut-off handling, error results and the summary need a live run that triggers them.
- 100 rounds left a margin of 3 on a small repo.
- The `bash` tool's description says "sandboxed", and not that only the worktree is writable. That cost 17 rounds, and it can happen on any target whose program writes to the home directory.

## How this was measured

- **Data:** `whitespace-run-20261225-141650`, `-154611`, `-190006` and `-225637` in `~/.local/share/loopr/evidence/`. Files: `costs.jsonl`, `trace.jsonl` (runs 3 and 4 only), `events.log`, `driver.log`.
- **Asked:** in run 3, the number of `"type": "<action>"` entries in the reply text, unfinished ones included. In run 4, the number of `tool_use` blocks.
- **Ran:** the `tool` lines of the trace, without `force_propose`.
- **Arrays:** the places in the reply where an action array starts, unfinished ones included.
- **Parse failures:** `parse failure in sub-loop` in `events.log`. The logs of runs 1 and 3 do hold the warnings about dropped arrays, so the search reaches warnings of the same loop.
- **Costs:** Sonnet 4.6 at $3 input, $3.75 cache write, $0.30 cache read and $15 output per million tokens. For runs 3 and 4 the sums match the ledger.
- **The $14 estimate:** the input of run 4, minus the 24% of characters that v4's shortening would have cut. System prompt and tools (about 5,200 tokens per call) count as cached, the rest at full price.
- **Taken from the existing docs, not measured again:** the causes of runs 1 and 2, the scores, the deliberate breaks, where the defects come from, and v4's bugs.
- **Not done:** no test was run for this analysis.

## References

- `docs/plan/2026-12-25-bring-the-tool-loop-forward.md` and its implementation notes
- `docs/plan/2026-12-25-whitespace-comparison-run.md`
- `docs/plan/2026-12-25-implementer-sees-what-it-reads.md`: the fix after run 1
- `docs/plan/2026-12-25-full-visibility-and-reply-limit.md`: the fix after run 2
- `docs/plan/2026-12-25-every-plan-item-gets-an-owner.md`: requirements lost in the decomposition
- `docs/design/2026-04-21-implementer.md`: the typed loop
- `git show v4:docs/design/2026-03-04-native-tool-use.md`, `git show v4:src/tools/agentic_loop.rs`
