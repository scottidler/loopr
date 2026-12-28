# Implementation notes: The 5.6 models, and repairs that hold

## Phase 0: Ask the API

### Design decisions

- What counts as a try and which rows decide was written into `rules.md` in the evidence folder before the first paid call of questions 2 to 4.
- "The model that uses it" follows the new defaults: Sonnet 5.6 for the Decomposer and the Reviewer, Opus 5.6 for `answer`. The other model was asked too for `submit_breaks` and `answer`, because a config with `reviewer: advisor` and `audit.replacement` use them that way. Those two rows do not decide.
- `submit_decomposition` has no recorded request in the `riki` run, because a planning doc does not use it. The installed loopr v0.7.25 rendered two, for a local endpoint that saved the body and answered 400. The code of this branch is the same as v0.7.25.
- The conversations of questions 3 and 4 had to be made new. The recorded ones are from Sonnet 4.6 and have no thinking blocks. Each began with the recorded system prompt, tools and first message of a Work, and its tools ran in a copy of the repo, in a jail without a network.
- Before each call the script set the highest possible price of it aside, and it would have stopped at $9.50.

### Deviations

- The trace sorts the fields of a schema by name. For the strict tools the script put them back into the order of `required`, as `llm` sends them.
- The requests were not streamed, and loopr streams every call. So this phase says nothing about how `anthropic/stream.rs` puts thinking blocks together.
- The table of the problem said "Not tested" about the shortened conversation. It now names Phase 0.

### Tradeoffs

- The 10 tries of a tool spread over all its recorded requests vs. 10 times the same one: more kinds of requests, and fewer tries of each. Requests that ask again after a wrong answer are among them.
- One request per cell for two Works and two models vs. many repeats: the check of the API compares content, so a repeat of the same request says little.

### Open questions

None.

### Tests proven to fail

No test: this phase changes documentation only.
