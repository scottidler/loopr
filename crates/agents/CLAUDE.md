# agents

Ralph Wiggum loops per role. The execute stages of the pipeline. Prompt assembly happens in `context` (a shared crate with `decomposer`); agents consume the assembled Messages and orchestrate the LLM/tool/worktree calls.

## In scope

- `run_implementer(work: &Work, deps: &Deps<...>) -> Result<Bundle>`
- `run_reviewer(bundle: &Bundle, deps: &Deps<...>) -> Result<Verdict>`
- `run_researcher(query: &Query, deps: &Deps<...>) -> Result<Finding>`
- `run_director(event: &Event, deps: &Deps<...>) -> Result<Action>`
- `RetryStrategy`, `EscalationStrategy` traits with named impls selected by config.
- Per-role `Config` sub-structs composed into this crate's `Config`.
- `Deps<L, T, W, S, C>` struct bundling the injected dependencies: `LlmClient`, `ToolExecutor`, `WorktreeManager`, `Store`, `ContextBuilder` (from `context`). See "Dependency injection" below.

## Out of scope

- **Prompt assembly — that's `context`.** Agents call `context::build_for_implementer(work, worktree_path, state)` for the system prompt and the first message; agents do not touch handlebars, `.pmt` files, or the three-layer override chain directly.
- Decomposition (`decomposer`), integration (`integrator`).
- LLM transport (`llm`), tool trait + impls (`tools`), worktree lifecycle (`worktree`), record persistence (`store`).
- Record types and FSM transitions (`domain`); agents transition records but the rules are enforced in `domain`.
- Which role to spawn when (that's the driver in `loopr`).

## Rule

A Ralph loop here takes a typed input, uses injected trait impls for side-effects, and returns a typed output. If a function is making orchestration decisions ("also spawn a reviewer", "escalate to director"), pull that into the driver in `loopr` and emit an event instead.

## No empty Bundle

An empty Bundle becomes the Work's newest one and hides the work of an earlier attempt from the next retry. So:

- `done` returns `ActionResult::Error` when the branch is ahead of its base, when a declared-scope path is dirty, or when a carried path still differs from the base (`dispatch::done_refusal`). Other dirty paths do not count: they can be test artifacts.
- `propose_bundle` returns `ActionResult::Error`, and `force_propose` escalates, when HEAD's tree equals the base's tree.
- Paths come from git with `-z`, so they are raw. Never compare a path against git output that was read without it.

## No finding on the Intent

`auditor/report.rs:read_report` refuses a finding whose sentence is in `AuditedPlan.intent_items`, as it refuses a number that the plan does not have, and the reviewer is told. Whoever builds an `AuditedPlan` that a finding is read against fills the numbers from `decomposer::intent_of`: this crate does not read the plan itself. `AuditedPlan.intent` has the texts of the same items, and they go into the `intent` of every request to `context`: the audit, the question about a finding and the question to the Director.

## What the Reviewer is shown

- `reviewer/syntax.rs` adds the config files that the Bundle broke: those of its paths that do not parse in the head commit, and are new or did parse in the base (`tools::syntax`). The section "Config files that do not parse" is absent without one, and a git that fails leaves it out with a warning.
- For a Bundle without a change, `reviewer/files.rs` reads the files of the Work at the commit that it started from, out of git. Never read them from a checkout: the target can have any branch checked out, and a link in it can lead anywhere. A link is shown as one.
- `run_reviewer` holds the check outcomes as one ordered list (`ExecutedChecks`): `Check N` in the prompt is `outcomes[N - 1]`, and its `CheckRun` id is `run_ids[N - 1]`.
- `Bundle.dropped_paths` holds the paths that `propose_bundle` and `force_propose` left uncommitted as out of scope, without the harness's `.loopr/taskstore/` (`scope::recorded_dropped_paths`).

## Stale runs

`RunLog` holds only the runs made since the last file change. A successful `write` or `edit` empties it. So does everything else that changes an in-scope file: a `bash` call, whose own run is kept, and a commit, because a hook of the target can rewrite what it commits. `Attempt::dispatch` takes a `ScopeSnapshot` (`evidence/snapshot.rs`) before and after `bash`, `commit_changes` and `propose_bundle`, and `forced::propose` around its commit. A change counts also when the action failed. All of them reset the "not shown" count.

- The snapshot covers `git ls-files -co --exclude-standard`, filtered by `scope::partition_by_scope`: content, executable bit and symlink target text. Ignored files do not count. A submodule or nested repository is not read.
- A snapshot that fails counts as a change.
- A new action that commits or runs something of the target needs the snapshot too.
- A Work with no scope is not hashed, and a command left in the background can write after the second snapshot. The reviewer prompt covers the first, nothing covers the second.

## The tool loop of the Implementer

`implementer/rounds.rs` runs one conversation per attempt. A round is one reply and the results of its tools, and a `turn` line of the trace.

- **Files:** `request.rs` has the schemas of the four action tools and turns a request into an `AgentAction`. `forced.rs` proposes what is in the worktree when the model did not end the attempt. `spend.rs` counts the cost of every call, summaries too, and checks the cap of the Work before the caller sees the reply. An error that was billed (`LlmError::billed_usage`) counts too.
- **Order:** tools run one at a time, because evidence depends on the order of edits and runs. Nothing runs after an ending tool that succeeded.
- **A failure is a result.** A tool that fails, a refused `propose_bundle`, an unknown tool, input that does not fit and a git command that failed all go back with `is_error`. Git that could not be started or read (`DispatchError::Io`) ends the attempt. There is no second request for a correction. A command that exited nonzero is not a failure; one that was stopped at its time limit is.
- **No ending on a failure that the model has not seen:** `commit_changes`, `propose_bundle` and `done` are refused when an earlier tool of the same reply failed (`builds_on_the_earlier_tools`). `need_help` always works.
- **What ends an attempt without the model:** the third identical action in a row (`Lifeguard`), four cut-off replies in a row, five rounds in a row in which every tool failed, a refusal, the cost cap, and an LLM error after its retries. Two stops in a row without a tool and the last round lead to `forced::propose`, whose reason goes into the claim and the commit.
- **Every end has a cause** (`domain::FailureCause`): `ImplementerError::cause` and `ReviewerError::cause` have no wildcard, and `EscalationNeeded` cannot be made without one. The limit names the cause: `rounds-used-up` or `no-tool-used`, also when the proposal afterwards trips a guard or finds no commit. `nothing-to-propose` is only for commits that cancel each other out, and `out-of-scope` for commits beyond the Work's files. What loopr itself cannot do (store, prompt, the checkout of a break) is `environment`. Its `check` has no text that changes from attempt to attempt, because two equal causes count as the same failure.
- **The reason is all that the next attempt reads** of this one, so it names the limit or the last error, and it is short.
- **Limits:** `max-result-chars` per result, `max-round-chars` for all of a round. The trace, `RunLog` and `AttemptFiles` keep the whole JSON.
- The warning about a failed tool does not quote what the model wrote as input: `without_input` cuts it off the error. It is in the trace and in the result.
- Paths in a note go through `list_paths`, because no limit cuts a note.

## More files for a running attempt

`request_files` (`implementer/ask.rs`), a tool of the Implementer. It is offered only with `Deps.phase`, which the daemon sets for a phase of a planning doc: there one Work runs at a time.

- **Code answers first,** without a call: a path that is allowed already, a new file that needs no permission (see below), the same path with the same reason after a refusal in this attempt, a path that nobody may change (`tools::path::invalid_file`), and everything over `max-file-requests`. That limit counts the calls that reached the Director, over all attempts of the Work, and never what code or the operator answered.
- **One call of the Director's model** answers the rest of the files together, in the task of the attempt. It goes through `reply::call`, so a shutdown does not end the wait. Its `CallContext` has the role `director`, the id of the Work and a conversation of its own in the trace. `Spend::ask_director` counts it towards the cap of the Work and leaves `Spend.model` alone, because that says who wrote the Bundle.
- **A reply counts as a whole or not at all** (`implementer/ask/answer.rs`). An `allow` cannot stand beside a `forbids: yes` or a quote in `against`, and it names a task or a criterion that the phase has. Every goal, non-goal and decision that names the file or a folder above it needs an answer. Code finds them (`PhaseContext::sentences_about`), so a miss of the model is stored and shown. Everything that is wrong with it is said at once, for every file and every field. A reply that does not count is asked for again, twice at most, and then the attempt ends with `llm-error`. Never repair such a reply, and never store a part of it.
- **A decision is a normal result.** As an error of the tool, five in a row would end the attempt. Only an input that does not fit is one.
- Nothing after `request_files` in the same reply runs.
- No content of a path that the file tools deny reaches the Director, also not in the diff (`Patch::take_of`).
- After a summary, and after one that failed, the loop adds the list as it is now: the first message has the old one, and the answer can be gone.

`Attempt::save_requests` (`implementer/rounds.rs`) is the one way into the store. It takes requests that have their answers, checks each path again, and saves the paths and the entries in one write (`implementer/files.rs`).

- **There is one Work per attempt.** The caller of `run_implementer` owns it and lends it as `&mut`, outside of what catches a panic, and ends the attempt with the same variable. Never clone it for the attempt: the end would be `Stale`, and `finish_attempt` would put an added file back to the base.
- It is replaced only by what the store has. A write in between is tried again once on the fresh record. After a second one the attempt ends with an error of the store, and nothing is allowed. When the attempt is over in the store, nothing is written.
- An `allow` empties the `RunLog`: those runs did not watch the new file.
- An `ask` ends the attempt with `asked-for-help`, and its reason is the question.

## A new file of a phase

`implementer/create.rs`, for a Work with `Deps.phase` alone. A `write` to a path that is not on the list, not in the commit that the attempt started from and not on the disk puts the file on the list. Nobody is asked, and `max-file-requests` does not count it.

- **A new file that `write` was asked for is either on the list or not there.** A `write` whose file no commit would have is refused before it runs, as an error of the tool, so a `propose_bundle` in the same reply does not run either. That holds for a file that is on the list of another phase by its own name (the result says to use `request_files`; a folder is no reason, on either side: one on the own list does not free such a file), for one that git ignores, for `.loopr/`, and for a file that a command has left there. Never let such a `write` run with a note alone: nobody reads the note when the reply ends with the proposal.
- **An existing file is no new one,** also after it was deleted. A `write` to it runs and stays out of the commit, as for every other Work.
- **First the file, then the list.** The entry says that the file was created. When it cannot be saved, the attempt is over, and the file is out of scope like any other.
- `Attempt::unlisted` sorts a path for `write` and for `request_files`. A request for a free path makes no call: code says to create the file.
- The entry is `FileRequest::new_file`: an `allow` of code without a call. Code allows nothing else, so `is_new_file` needs no field of its own.
- The trace has one line for such a `write`, with the result `files_answered`.

## The conversation with tools

`conversation.rs` holds the messages of one attempt and the API's rules for them. It makes no model call and runs no tool.

- `Reply::new` drops a request that was cut off, and blank text. `add_round` adds the reply and its results together, so a request without a result cannot exist. After a reply without requests, call `add_text`.
- `ResultText::of_tool` turns the JSON of a tool into text. It reads the fields of the tools' `Output` types, so a new or changed tool needs a case there. Its notes, such as the exit code or the next `offset`, are never cut and do not count against the limits, so whoever writes one bounds it.
- `older()` offers what a summary may replace, and borrows the conversation until it is used up by `replace` or `summary_failed`. The first message and the newest ones stay as they are. The loop asks for it when a call had more than `compact-at-tokens` of input, cached or not, or filled the context window.
- A changed older message costs a cache write for everything after it. Nothing but these two calls changes one, so never edit a message to keep it short.
- A file that changed after it was read stays in the conversation. `edit` fails on old text, `write` does not, and the prompt has the rule for that.

## A reply that was cut off

A reply that hit `llm.max-tokens` is not an error in any loop, so `?` cannot end an attempt with it.

- **Implementer:** the finished requests run. A request at the end is dropped even when it parses, because its input can be incomplete. The next message names the tool and the limit.
- **Reviewer and Director:** `reply::call` returns `Reply::CutOff`, which they treat as a malformed reply. `ask_again` adds the request to the last user message and does not send the text back.
- A summary that was cut off is used as it is.

## Files and the edits of a failed attempt

`attempt.rs` writes the `tool`, `turn` and `attempt` lines of the trace. `AttemptFiles` compares snapshots of the worktree (`changes.rs`), so what `bash` changed is listed too. The daemon owns the end of an attempt: `finish_attempt` runs on every way out, and without a Bundle it commits the edits in the Work's scope to the attempt's branch (`attempt/keep.rs`). Files out of scope that an earlier commit holds, for example from a hook of the target, one more commit puts back to the base. The patch lacks files over 1 MiB and files whose diff is not UTF-8; the `attempt` line names both. `need_help` commits nothing by itself. The `KeptAttempt` that it returns says what the next attempt can start from; `loopr` decides and saves that (`Work.unfinished_attempt`).

`changes/counted.rs` makes the `ChangedFiles` of the records from the same snapshots: the Work's files only, with line counts, a hash of the content, and whether this attempt edited the file itself or got it carried. `Attempt::save` puts them on every Bundle, together with the daemon run, because the review can end in a later daemon. `KeptAttempt.changed_files` has them for an attempt without a Bundle. A snapshot that fails, and a file whose content is not read, make the whole list `Unknown`.

## Git

Every `git` command starts through `tools::env::scrubbed`: a hook of the target can print its environment and fail, and the error goes to the trace, to the Work and into the next prompt. Never put the `Debug` form of a command into an error, because it lists the names of the removed variables.

## Evidence on accept

`reviewer/citation.rs`, used by `run_reviewer` and nowhere else. An `accept` stands only when every criterion of the Work has exactly one `evidence` entry, and every run or check it cites was shown to the reviewer, exited 0 and did not time out.

- Otherwise the reviewer is asked again, within `max_requeries`, which malformed replies spend too. When the budget is spent and any reply was such an accept, the verdict becomes `ChangeRequested` with one `error` issue per gap, and a Review is written. A budget spent on malformed replies alone escalates, with no Review.
- With a red configured check the citations are not checked: `apply_code_gate` overrides the accept anyway.
- A Work with no criteria has nothing to cite.
- `CriterionResult.evidence` holds the resolved citation. The issues name criteria by text and runs by command, because the numbers of one review mean nothing to the next attempt.
- `decide_accept` (`domain`) does not repeat this check. Never add a bypass for a test: give the fixture a recorded run or a configured check.
- **Limit:** this proves that a cited run exists and passed, not that it is relevant to the criterion. A fake test suite is a green run too. Relevance is the reviewer's judgment.

## The proof of a finding

`proof.rs` runs what a finding of the final audit gives as its proof, a start command and a script, on the code from before the Plan (`Old`) and on the merged branch (`New`). No model is involved.

- `Checkouts::make` checks out and builds both commits once per audit, in `<target>/.loopr/audits/<audit-id>-<unique>`. `prove` then runs a proof twice on each. Dropping the `Checkouts` removes the folder, in a thread.
- **An error is only what loopr cannot do** (`ProofError`: folder, commit, sandbox). Everything about the code or the script is part of the record: a commit that does not build is `ProofRuns.not_run`, with the end of the output.
- **The verdict is computed** (`ProofRuns::verdict`) and not stored. Two runs with 0 hold, two with 10 are broken, all else could not tell. Never add a case that guesses. The verdicts of the two versions stay apart: which of them block is decided elsewhere.
- **The start command comes first,** in every run: it has to end with 0, or listen on a TCP port within `start_timeout`. Else the script does not run, and the run exits 97 or 98. The program goes on while the script runs.
- **A checkout is a repository of its own,** with the history of its commit and no remote. A worktree of the target would have its git directory outside of the jail, and a build that asks git would fail. Tags are not copied.
- **No records of loopr** (`proof/records.rs`). The history of a target can hold `.loopr/taskstore`, which has the reviews of earlier Works: loopr refuses a target that tracks it now, not one that once did. Then no file below `.loopr` is in the checkout or in its git objects, and git shows a note in its place. The rest of the history stays.
- **Packages** (`tools::jail::Packages`): the build has a network and writes what it downloads next to the checkouts, on top of the user's caches. A proof has no network and sees both. The caches of the registries are shown whole. The git repositories and the local builds in them can be private code of other projects, so they are hidden, and only a repository that a lock file of a checkout names is copied in. A target without a committed lock file gets none.
- `build_commands`: the config, or else `cargo build --workspace` and `uv sync` by the files in the root. This side runs outside of the jail, so read no file of a checkout there through a link or without a limit (`start_of`).
- `remove_leftovers` runs at the start of the daemon. A build can close folders even for their owner, so removing opens them first, and never through a link.
- `tests/recorded_proofs.rs` has the recorded symlink write on a small program, and two ignored tests on the recorded repositories.

## The reviewers of the final audit

`auditor.rs` has three. `run_round` (`auditor/round.rs`) says who runs, in which order and for how much money, and `conclude_round` what blocks and what the looks are worth. The daemon and the live test both call these two. The daemon says with `AuditDesk` whether one may go on, and saves the audit after every model call and at every end. `AuditConfig` has the limits.

- `run_auditor`: one conversation per goal and non-goal, and one per group of up to five others of one kind. It looks at the sentences in `Audit.sentences` that have no look of `ReviewerJob::Sentences` yet. A look at the whole branch does not count for it.
- `run_codex`: the whole branch in one go, by the program of Codex, only when `audit.reviewers` has `codex`. See "Codex in the final audit".
- `run_branch_auditor`: the same with a model of loopr, `audit.replacement`. That is the default, and with Codex switched on it is for when Codex cannot. It shares the loop in `look.rs` with the first one, and has a limit on time too.
- **What a look at the whole branch covers** (`Audit::branch_was_seen`): every sentence, when it finished. When it was cut off, only the ones that it reported on.

For the two that are models of loopr:

- **Its shell** is a `proof::Workshop`: a layer of its own on the built checkouts, so no proof ever sees its changes. Every conversation has a new one. Never give a reviewer the path of `Checkouts::built`.
- **What counts as a look** (`auditor/look.rs`): a report that can be read, after at least one command. A reviewer that reached its rounds and reported then has looked, and `AuditLook.cut_off` says so. One that never reported, that refused, or whose money ran out has not looked: `AuditSentence.unseen` says why. When in doubt, it is no look.
- **A finding is in the audit and saved as soon as its proof has run** (`report.rs:Reports`), before the reviewer is asked for anything more. It keeps its place, because `loopr audit dismiss` and the Work of the repair name it by its number: replace a finding in its place, append, and never remove one.
- **Rounds:** the last one is for the report, and one more call follows when it brings none. After that `bash` does not run any more.
- **Money:** `look.rs:can_pay` stands before every paid call, the one for the report and the questions included. `reserve` is what the call can cost: all that is sent, as if nothing of it were in the cache, and a long reply. The reviewer has to report when another call like the last one would leave too little for that. No conversation begins with less than `START_MICROS`. The cost is saved before anybody reads the reply. The price is that of the model that answered, or of the one that was asked when the answer names one without a price.
- **A report** can have findings that cannot be read. The reviewer is told which, and the others count. A finding without a script is legal, and only recorded. A proof that could not tell goes back once, with its number, its output and `REPAIR_ROUNDS`. The next report names that number in `repairs`. A finding that is broken on the new code gives way only to a proof that shows the same there: nobody withdraws it, and `needs_opinion` asks the other reviewer. Code that does not build is no reason to send a proof back.
- **The round after a change to the plan** (`Due::after_a_change`): everything is due, the look at everything at once has the whole branch, and nobody can stand in for it. That look does not count for a goal, a non-goal or a changed item (`SentenceKind::Amended`): each needs one of its own (`AuditSentence::was_audited_alone`), or `conclude_round` names it and the Plan stalls. In the default that look is the one of the model that let the change through.
- A reviewer leaves `blocking` at `false`. `conclude_round` sets it for all findings, and what follows for the Plan is up to `loopr`.
- A later round (`AuditDue::Broken`): the look at everything at once becomes one at the last change (`ReviewerJob::Fix`), with that diff alone, and `run_auditor` takes only the sentences that were broken.
- An error of the model or of the sandbox ends the reviewer as `Failed`, and what it has seen is kept.

## Does the plan demand it

`auditor/opinion.rs`. `ask_model` and `codex/opinion.rs:ask_codex` ask one reviewer about the findings of another one. Whom to ask is decided in `auditor/round/questions.rs`.

- One question holds all open findings, each with its sentence, its proof and what the proof did.
- **An answer counts only with a reason and a quote that code finds in the plan** (`is_quote`): `QUOTE_WORDS` words in a row, or a whole item. The quote of a `no` has to be from the broken item, or from the one that the answer names in `item`. Whether a `no` is wise, no code can tell. Anything else, such as a second answer about the same finding or a reply with two different calls, is asked for once more, and the answers that count are kept.
- What is open after that has no `Opinion`. Never turn that into a no or a yes here.

## What follows a failed repair

`auditor/direction.rs:ask_director` asks the Director about a finished audit that blocks although a repair was made before. It is no part of a round, and no action of the running Director. `loopr` calls it (`daemon/runner/audit/direct.rs`).

- The answer is returned and not written into the audit: the caller first checks that nothing has changed meanwhile. What the calls cost is saved after each of them, on the row of `ReviewerJob::Direction`, which is no look (`ReviewerJob::is_look`).
- **An answer counts only** with a `cause`, with the field that it needs (`guidance` or `question`), and when each of its `files` is a test or a file that a Work of the plan had. Anything else, a reply that cannot be read included, is asked for again with the reason, `TRIES` calls in all. A refusal of the model is final.
- **A `design` can have `changes`,** the new text of items of the plan, and then a `proof`. The reader refuses a number that the plan does not have, one item twice, an empty text, changes without a proof, and a text that begins with what the numbered plan shows in front of the words: `[N]` or a mark (`domain::entry_mark`). Then it asks the caller's `TryChange` whether the plan takes the change, because this crate does not read a plan. Its fault is the reason of a wrong answer like any other, so it costs one of the three tries.
- Only a Plan from a planning doc takes changes. For a goal, there is no `TryChange`, the tool has no `changes` and no `proof`, and the description of `question` says so, because the system prompt is the same for both.
- `NoDirection::OutOfMoney` is apart from `Failed`, because a higher limit can change it.
- `opinion.rs:send` is one paid question, shared with the questions about the plan.

## Does a change to the plan keep its promises

`auditor/amendment.rs:ask`. `loopr` calls it (`daemon/runner/audit/amend.rs`), and decides what follows. It is no part of a round.

- **Who:** `audit.replacement`, and then Codex, when `audit.reviewers` has it and the first one said `keeps`. One after the other, because both write their costs into the same audit. Neither sees the other's answer, and nobody takes the place of one that does not answer. `checkouts` is a future, because only the jail of Codex needs them.
- **`all_keep` is the one place that says yes:** a `keeps` of everybody that `AuditConfig::checkers` names, and no other answer in the list. An empty list is no yes.
- **An answer counts as a whole or not at all** (`read`): one number that the plan does not have makes it unreadable, and so does a field that the schema does not have. An item that is not protected is no slip: the reviewer sees a promise that the code does not know, and its `changes` is an objection. It is asked for once more, in the loops that the question about a finding has (`until_it_counts`, one for a model and one for Codex). After that it is `NoAnswer`, which is no doubt about a promise. Never turn it into `Changes` or `Keeps`. `NotAsked` is for money that does not last for the first question, and for a Codex behind a model that objects.
- This crate does not read a plan: the caller gives the numbers of all protected items (`decomposer::amendment::protected`) and the changes with their old words (`apply`).
- **An answer that counts is written into `Audit.change_checks` before its cost is saved** (`Proposal::keep`), so both are in one write. Whoever has an entry for this answer and this number of changes is not asked again. `NoAnswer` and `NotAsked` have none.
- **Money:** the check and the answers about findings share `audit.answers-cost-usd` (`AuditConfig::allowance_of_an_answer`), and the check leaves `next-round-cost-usd` like a question to the Director. `ReviewerJob::Amendment` has its cost.
- The prompts are `promises.pmt` and `amended.pmt`, in the words of the paid trials in `docs/plan/2026-12-31-plan-intent-and-amendments.md`. A changed word makes their result void.

## The review of a repair

A Work with `fixes_audit` goes through `run_reviewer` like any other, with two additions that do not depend on the reviewer:

- `proof::WithProofs` is its `CheckRunner`: behind the configured checks it runs the proofs of the audit on the commit of the Bundle, built as the audit builds it. A red one turns an accept into `ChangeRequested`. They are `CheckRun` records, because here a nonzero exit is a failure, and the criteria cite them. The breaks do not run them. A proof whose finding the operator has dismissed meanwhile does not run: `CheckOutcome.overruled` and `CheckRun.overruled` say so, with the exit code `-1`. It is not red, and it can be cited for its criterion. Never store it as exit 0.
- `reviewer/fix.rs`: `breaks::gone_tests` compares the tests of both commits, and each one that is gone is an `error` issue. A renamed test is gone. One that moved is not when its code is the same, comments and white space aside: another test with its name can be an unrelated one. Each new test is the place of one deleted test, so two that become one are one lost test. `tests_asked_back` reads the names out of the reason of a failed attempt again, for the stall: change it with the words of the issue. For every other Work only the prompts forbid it.

## Codex in the final audit

`auditor/codex.rs`, with a stand-in for the program in every test. No test may start the real one or read the user's login.

- **One jail per conversation** (`Jail::start`). It goes on while loopr runs the proofs, so that Codex can repair one in the same conversation. `CODEX_HOME` is in its memory, so nothing that Codex writes there reaches the disk.
- **The login** (`codex/login.rs`): Codex replaces its refresh token when it uses it, so a copy that refreshed itself would log the user out. The jail gets a login without that token, and the proxy does not reach the server for it. The user's file is only read. A login that does not last for two tries is a failure that says what renews it.
- **The login is taken out of everything that comes out of the jail,** before it is logged or recorded: `Login::decode` for JSON, after it is decoded and before it is cut, and `Login::hide` for the rest. The report is JSON in JSON, so it goes through `decode` twice. Never read the session in another place, and never parse its text without `decode`. They find the tokens as they are and not in another form, such as base64.
- **The proxy** (`codex/proxy.rs`) is the only way out: `CONNECT` to `CodexConfig.allowed_hosts`. The jail reaches it over a unix socket, with `socat` in between. Never add the host that refreshes a login.
- Codex's own sandbox is off, because it blocks a server on localhost, and so is everything that reaches beyond the checkouts (`codex/program.rs:OFF`). A new version of Codex can bring a new feature that belongs there.
- **Tries:** two. A report that cannot be read, or an empty one without a command, is told to Codex in the same conversation, and that is the second try. A missing program or login and the time limit are final.
- Codex says how many tokens it used per conversation, all runs together. `AuditReviewer.unpriced_tokens` has the sum of its conversations.
- The old code is at `/work/other`, but was built for `/work/checkout`. Codex cannot choose the version per command as the models can, so its prompt warns of that. The proofs do not depend on it.

## The paid test of the final audit

`tests/live_auditor.rs` runs both reviewers on three recorded branches, through `run_round` and `conclude_round`. One run is one branch, and its head comment has the variables.

- `judge/auditor/known.rs` has the known defects, each with an edit that repairs it alone. A proof shows the defect whose repair makes it hold. `judge/auditor/verdict.rs` has the pass conditions, as a pure function of the saved tries. A finding that fits no known defect, or that a repair leaves unclear, is left to a person: their word goes into `verdicts.json`, as `false-alarm` or `defect:<name>`.
- **A pass needs three full tries,** in which both reviewers ended by the rules of the product and a Plan could complete. The first reviewer may have used up what the product lets a round cost: `ReviewerOutcome::OutOfMoney` is only ever that, and the report says what it did not get to. A call that the cap of the paid run refuses is an error of the model, and its try is `Capped`. With fewer full tries, or with work of a replacement, the result is INCONCLUSIVE, and what the replacement found is listed on its own.
- **A saved try has a fingerprint** (`judge/auditor/fingerprint.rs`): the code and the prompts of the product, the settings of the reviewers, and the branch with its repairs. Every other fingerprint is refused. So change no product code between the paid runs of one measurement. A crate that gets a part in the audit belongs into `PRODUCT` there.
- **A try is saved as the audit is,** after every model call, outside of the repository, and the next run goes on with it. Its model calls are in a trace beside it.
- **The cost cap is for one paid run** (`judge/ledger.rs`), and a restart goes on with that run, its money and its cap. Only a run with a new number (`LOOPR_AUDIT_RUN`) has a new ledger and a new cap. A call is written down with its highest price before it is sent, so a killed run cannot hide it. A try that the cap ends is inconclusive, never "found nothing".
- `everything_is_ready` and `rehearsal_with_recorded_findings` are free. Run both before you pay.
- It does not cover the configured checks of a target, the time limit of the whole audit, and any round after the first one.
- `decomposer` is a dev-dependency for it alone: the test takes the sentences of a plan as the daemon does.

## Can a test fail

`reviewer/breaks.rs` applies one edit that removes a test's behaviour to the checkout, runs the checks and puts the file back. `run_reviewer` does it for every accept that is left after the citations and the red checks (`reviewer/challenge.rs`).

- **The step only turns an accept into `ChangeRequested`.** No accept is saved without it. Without a commit, a base commit or `check-commands`, or with neither a test, a rule nor an earlier break, it runs nothing, and `Review.breaks_notes` says which.
- **What an earlier review left** (`breaks/round.rs`): `Earlier` holds the breaks of the Work's last review that has any. `Round::start` runs them again, the weak ones first, and the reviewer is asked only for new tests and for edits that fit no longer. A weak test that is gone is `Lost` until an entry with an edit names it in `replaces`, for a test that the Bundle's commit has (`added.rs:has_test`).
- **"Another attempt" means another Bundle, never another review.** The same edit was `Weak` on another Bundle of the Work: only then may the reviewer withdraw it, and only then does it block in the last attempt too. Each such break is offered for withdrawal once, in the next request after it is found (`Round::offer`). A review of the same Bundle is a repetition after a crash.
- `ReviewerDeps.last_attempt` comes from the daemon. A break that is green for the first time there does not block, and the accept names it.
- **Rules never block** (`breaks/rules.rs`). For each goal and non-goal in `Work.rules` the reviewer says `tested`, `untested` or `not_testable`, in the same call. `Tested` is stored only for an edit that was caught, and an edit that all checks pass makes it `Untested`. Any other claim has no status, and `why` or `proof` says what is missing. An entry that cannot be read costs neither the other entries nor the breaks, a failed request for rules alone fails nothing, and an edit for a rule goes through `run_advisory`: when it spoils the checkout, the later breaks are `Unclear` and the review goes on. The untested ones are warnings behind the weak tests, and only when a weak test sends the Work back anyway. The step runs for rules alone too.
- **Tests get the limits before the rules:** an edit for a rule runs only while `has_room_beside` leaves room for the tests that are still open, and what waited runs at the end.
- The next review keeps `not_testable` and an edit that is still caught, and asks about every other rule again.
- The runs of the breaks are no `CheckRun` records, because `decide_accept` reads a red one as a failure.
- `BreakResult.blocking` is set where the verdict is decided (`challenge.rs`). A reader of a Review asks `Review::blocked`: the outcome alone does not say it, and the last attempt is not stored.
- **The limits** are `reviewer.breaks-max` and `reviewer.breaks-timeout-secs`, read by `ReviewerConfig::break_limits`. `ReviewerConfig::validate` refuses 0, and the daemon calls it at its start. To run no break, leave `check-commands` empty.
- **The trace** has one `break` line per run (`breaks/trace.rs`), with its checks. The runner writes no `check` line for them: `Breaks` calls `CheckRunner::run_untraced`, so a failed `check` line always means a red check. A `CheckRunner` that writes to the trace has to override it. A run that is dropped with its task leaves no line, and one that the time limit stops has no checks on it.

- **Order of a review:** `restore_leftover`, then `put_back` (`breaks/baseline.rs`), the checks, then `Breaks::begin`, which refuses a checkout with a leftover, then the verdict, then `run` once per break. An error of `begin` counts only when there is something to break. A `BreaksError` says that the checkout cannot be trusted: no break counts and the Work is blocked.
- **One review per checkout.** `run_reviewer` does not check it: the daemon owns the checkout for it, from before the leftover is restored until the Bundle is saved.
- **The checks see the commit of the Bundle.** The Implementer leaves edits outside of its files in the warm checkout, uncommitted. `put_back` undoes them in tracked files. A new file stays, because it can be an environment or a cache. What the checks themselves change, such as a lock file, is part of the baseline.
- **`Weak` is the one outcome that blocks,** so `judge` gives it for exit codes alone: every configured check ran and exited 0, and the edit was still in the file when the last one ended. Anything unknown is `Unclear`.
- **The original bytes** are in the checkout's own git directory (`loopr-break.json`) before the edit is written. `Applied` restores them on drop too, after the run was dropped with its processes. The checks can write there, so `restore_leftover` checks the stored path like the file of a break. Never add an await point between the two writes, and never apply a break in another way.
- Each write moves the file's time by a full second. Without it cargo and Python test the old build.
- `new_tests` compares the blobs of the Bundle's two commits, never the diff in the prompt. A test that is gone in one place and there in another moved, so a new one with the name of a removed one is missed. A wrong find sends good work back, so in doubt a definition is no test. A language that `added/find.rs` does not read, or a computed title, goes to `unlisted`, and `NewTests::note` says so for `Review.breaks_notes`.
- `sources` returns nothing when the Bundle changes code. A change in Rust test items or comments only is none.
- **`break_tests`** asks for one break per open test of a `Round`, runs them, and asks once more for a test that has no break or an unclear one. The first `Weak` or `Caught` is final. When the second request fails, a weak result that is there stays. Replies that cannot be read spend `max-requeries`, over all requests together. A break for a test that is not on the list counts only when there is an `unlisted` file.
- A manifest or lock file is refused as `file`: the checks could rewrite the tracked lock file, and that blocks the Work.
- `source.rs` refuses an edit that changes only comments or white space. In doubt it refuses: the other way a changed comment brands a good test as weak.
- `naming.rs` reads the output for `Caught` only. A new test runner needs its failure line there and in its test.
- `tests/recorded_breaks.rs` replays the measurement: the code, the breaks and the output of cargo are recorded.

## The paid tests of the Reviewer

Three tests replay saved Bundles through `run_reviewer`. They share `tests/common/saved.rs` (one saved Work and Bundle, one review), and each has offline twins with scripted replies.

- `tests/live_reviewer_brief.rs` and `tests/live_reviewer_plan_text.rs` measure the verdict, with `tests/common/replay.rs`: recorded checks, and an empty list as the answer to the request for breaks. A judge reads the word order of a refusal, because the reviewer's text is free: `judge/words.rs` is shared, `judge/symlink.rs` belongs to the second test.
- `tests/live_reviewer_breaks.rs` measures the breaks: real checkouts of the recorded run, real checks in a jail without network and home folder (`judge/jail.rs`), one cost cap for all calls (`judge/paid.rs`), and the pass conditions in `judge/breaks.rs`. Run `rehearsal_with_scripted_replies` before you pay: it does the same for free. The jail shows every copy of a checkout at the same path, so that the copied build cache stays valid.
- `judge/` is not part of the library. It lies outside `tests/`, so that `plan-bite` can break it.
- `judge/paid.rs` holds the most that a running call can cost. A call that fits only without those waits for them, and one that does not fit at all is refused. A model without a known price is refused too. A call without a result costs the most that it can, also one that is dropped: nobody knows what the API did. It costs nothing only when the API refused it before any work, as with 429 and 529.

## The paid tests of the Director

Both ask the Director through `run_director`, for one pass (`tests/common/director.rs`), and read its decision from the last reply (`judge/order.rs`). The status of the Plan says something else: loopr refuses some orders and stalls the Plan. A reply with `open_attempt` is answered inside the pass.

- `tests/live_director_retries.rs` measures the choice at 15 recorded decision points, five tries each. `judge/points.rs` has the condition of each point. The points without one run last, so that the limit of 100 calls costs no result. The Works, reviews and logs are fixtures. It cannot pass by itself: a person reads each text of `scope-1` and writes `words.json` beside the saved decisions (`judge/read.rs`), and `the_last_run_with_its_words` judges again for free. A word holds for the text with its hash and for no other.
- `tests/live_implementer_guidance.rs` measures second attempts of two recorded Works, with and without the Director's guidance. It repeats what the daemon does for a retry (`loopr/src/daemon/context/retry.rs`): the carry, the feedback and the cap of the guidance. When that changes, change `second_attempt` too.
- A paid Implementer works in `judge/workshop.rs`: every command in the jail, every file tool inside its own repository. It could read the evidence of the recorded runs otherwise. Its repository has the rejected commit and nothing newer, because a run can hold the later fix.
- Run `rehearsal_on_the_recorded_attempts` before you pay for the second one.

## The paid test of the file requests

`tests/live_file_requests.rs` has the two halves of operator step 7b, each with its own folder of results and its own cap, $15 for the Director and $10 for the Implementer. Both go through `run_implementer` with `Deps.phase`, so the prompts, the check of the reply and the store are those of the product.

- **The Director's half:** a scripted Implementer (`judge/requests/recorder.rs`) asks a live Director. `judge/requests/cases.rs` has twelve requests with the right answers, for the Works of recorded splits (`tests/fixtures/file-requests`) and the real files of three public repositories. `judge/requests/answers.rs` has the pass condition. `riki-typing-tests` can also be refused, when the text names a new file: `new_files_in` finds the paths, and holds them against the files of the target and the lists of the other phases.
- **It cannot pass by itself.** Code does not know whether a text loosens a criterion. The text of every refusal and of every `allow` goes to a person. Their word goes into `words.json`, as `holds` or `loosens`, with the hash of the text (`judge/read.rs`). A word about another text does not count, and a file without hashes is refused.
- **The Implementer's half:** two live models at a small Python program (`judge/requests/target.rs`). Its Work comes out of `decompose` with a scripted reply, so the Brief has the form of today. The hidden check runs on a new checkout of the Bundle's commit. A Bundle without a change of the parser fails the half, whatever the other attempts did. In a second variant (`Phase::NeedsANewFile`) nothing is missing but a module that has to be created. Its goal does not say `tally`: that would name the folder, and the Director would have to be asked.
- **What says nothing about the models is `NotRun`:** the cap, a call that the API did not bill, or a fault of the test. It ends the run, and the next run begins with that try and pays for no other one again. Three replies that the product cannot use are a result.
- `play` in `tests/live_file_requests/play.rs` repeats `DaemonContext::phase_context` of `loopr`. When that changes, change it too.
- `everything_is_ready` is free. It asks every question once with a script, on the real files, and says how large each one is. Its estimate has the prices of the first paid run, and one over the cap is not ready.

## System-prompt cache locality

The Anthropic prompt-cache (Phase 4 of `docs/design/2026-04-25-tier1-cleanup.md`) attaches `cache_control: { "type": "ephemeral" }` to the system block at every LLM call. The cache hits when the system prompt is **byte-stable** across calls, so:

- Iteration-specific state (current Work id, retry counter, parse-error context) MUST live in the user message, not in the system prompt. Mutating the system prompt per-iteration invalidates the cache and pays the full input-token cost on every call.
- The system prompt's structure is fixed; only `assemble_system`'s template is allowed to vary it (e.g. baked guardrails). Per-iteration tweaks belong in `assemble_user`.
- Below per-model thresholds (1024 tokens for Haiku, 2048 for Sonnet/Opus 4.x) the cache silently no-ops. Cache hit ratio is recorded on `llm.anthropic` and `llm.anthropic.free` spans for telemetry; below-threshold roles leak no warnings.

## Dependency injection: `Deps<L, T, W, S, C>` over bare generic params

Per `rules/rust.md`, agents are generic over their dependencies; `dyn` dispatch is forbidden. To avoid "contagious boilerplate" (Architect Round 3 warning) where every function drags `<L: LlmClient, T: ToolExecutor, W: WorktreeManager, S: Store, C: ContextBuilder>` through its signature, we use the `Deps` struct pattern that `rules/rust.md` already sanctions:

```rust
pub struct Deps<L, T, W, S, C>
where
    L: LlmClient,
    T: ToolExecutor,
    W: WorktreeManager,
    S: Store,
    C: ContextBuilder,
{
    pub llm: L,
    pub tools: T,
    pub worktrees: W,
    pub store: S,
    pub context: C,
}

pub fn run_implementer<L, T, W, S, C>(work: &Work, deps: &Deps<L, T, W, S, C>) -> Result<Bundle>
where
    L: LlmClient,
    T: ToolExecutor,
    W: WorktreeManager,
    S: Store,
    C: ContextBuilder,
{ ... }
```

One generic parameter flows through signatures; concrete trait bounds live on the struct definition. Tests construct `Deps` with fakes; production constructs with real impls. The junk-drawer concern that Architect raised is real but mitigated — not by splitting the crate prematurely, by keeping the dependency surface traceable through one type.

**Per-role crate split is a deferred option.** If `src/` pushes 1500 lines (see `rules/dealing-with-large-files.md`), first split per-role as module directories (`implementer/`, `reviewer/`, etc.); escalate to per-role sub-crates only if the module split proves insufficient.

## Instrumentation

Required scope fields, inherited by every `warn!` / `error!` emitted under an agents span:

- `work_id` — set by `run_implementer` (the outer span). Every `dispatch_action`, `propose_bundle`, lifeguard span, and inner git helper carries it via inheritance or as an explicit field.
- `iteration`: an event field of the `info!` at the start of each round ("implementer iteration start"), and a field of every line of the trace. Not a span field.
- `bundle_id` — set by `run_reviewer`'s outer span and by `propose_bundle`'s span.
- `action_kind` — set by `dispatch_action` and `check_action`; mirrors the serde tag (`run_tool`, `commit_changes`, `propose_bundle`, `done`, `need_help`).
- `action_hash`, `action_count`, `max_repeat` — set by `check_action`. Reading these from the span answers "which action repeated, and how many times?" without a debug-level rerun.

Levels: `run_implementer` and `run_reviewer` are `info`; per-iteration helpers (`dispatch_action`, `parse_verdict`, `check_action`, `commit_changes`, `propose_bundle`) are `debug`; subprocess wrappers (`run_git`, `rev_parse_head`, `compute_loc_changed`, `is_working_tree_clean`) are `trace` and carry `err`.

The acceptance test `tests/instrumentation.rs::agents_smoke_spans_lifeguard_escalation` drives the Stage 9 lifeguard-repeat shape and asserts the four entry-point spans exist with their required fields. If you remove an `#[instrument]` attribute or change a field name, that test fails.

**Visibility (2026-05-09 sweep).** Lifeguard, dispatch, parse, and reviewer/director helpers now emit explicit lifecycle events from inside their `#[instrument]`-decorated bodies (Phases 4-7 of `docs/design/2026-05-09-comprehensive-telemetry.md`):

- `lifeguard.check_action` -> `debug!("lifeguard: action observed", action_kind, action_hash, action_count, max_repeat)`.
- `record_parse_failure` (`ParseFailures`, used by the Director) -> `debug!("lifeguard: parse failure recorded", consecutive_parse_failures, max_parse_failures)`.
- A reply of the Director that holds more than one action array -> one `warn!` with `plan_id`, `iteration`, `dropped_arrays`, `dropped_actions`, `dropped_kinds`: `director: later action arrays in reply were not executed`.
- The tool loop, under `run_implementer`'s `work_id` span -> `warn!("implementer: tool failed; the model is told", tool, error)` per failed or refused tool, `warn!("implementer: your reply was cut off ...", in_a_row, dropped, ran)` per cut-off reply, `info!("implementer: summarizing the older messages")` per summary, and `warn!("implementer: no summary; ...", error)` when it failed.
- `RunLog` (`src/evidence.rs`), under `run_implementer`'s span -> `debug!("evidence: bash run recorded", exit_code, timed_out, recorded_runs, dropped_runs)` per kept run, `debug!("evidence: file change cleared recorded runs", tool, cleared_runs)` when a successful `write` or `edit`, or a `bash` call that changed an in-scope file, empties the list, `warn!("evidence: hashing the in-scope files failed; counting them as changed")`, and one `warn!` (`evidence: ... run not recorded`) when a bash call or its result cannot be read. The list lands on `Bundle.recorded_runs`.
- `dispatch_action` / `commit_changes` / `propose_bundle` -> one `debug!` per success path; `propose_bundle` emits the canonical `info!("implementer produced bundle", paths_added, paths_modified, paths_deleted, patch_id, diff_bytes, ...)` (Phase 6).
- `run_reviewer` -> per-criterion `debug!(target: "reviewer.ac", criterion_id, criterion, status, evidence)` (on an accept, `evidence` is the resolved citation) plus `info!("reviewer: ac roll-up", ac_count, ac_met, ac_unmet)` (Phase 8 of `docs/design/2026-07-11-verified-swarm.md` re-keyed these on the criterion's stable `id` — dropping the Phase-5 fuzzy word-matcher — and collapsed status to `met`/`unmet`; `evaluate_and_emit_criteria` returns the `Vec<CriterionResult>` that Phase 11 now persists onto the `Review` record). `run_reviewer` also emits `info!("reviewer: Review record persisted", review_id, round, verdict)` (Phase 11) after appending one `Review` row per round through the `store::ReviewSink`. An accept without valid evidence logs `warn!("reviewer: accept without valid evidence", requeries, gaps)` per reply, and `warn!("reviewer: accept without valid evidence converted to ChangeRequested", gap_count, gaps)` on conversion.
- `director.accept_bundle` -> `info!` routing event per AcceptBundle action (Phase 7).
- `director.run` records `restart_reason` (closed enum: `llm_retryable`, `parse_failure`, `context_failure`, `store_failure`, `id_failure`, `lifeguard_escalation`, `need_help`).

**Director Phase 2 (2026-05-09 sweep).** `docs/design/2026-05-09-director-phase-2.md` adds three event shapes the Director loop emits at `info!`:

- `director.mode_change` — per mode FSM transition. Required fields: `plan_id`, `iteration`, `from` (PascalCase mode name), `to` (PascalCase mode name), `trigger`. `trigger` is one of the closed enum: `same_action`, `no_progress`, `escalation`, `recovered`, `operator_note`. Emit ONLY on transition (current != next); idempotent observations log at `debug!` under the existing per-iteration spans.
- `director: NeedsOperator grace exceeded; transitioning Plan -> Stalled` (`warn!`) — Phase 10 Stalled escalation. Fields: `plan_id`, `iteration`, `needs_operator_iters`, `grace`.
- `director: operator note observed; mode unchanged (idempotent edge)` (`debug!`) — Phase 9 Normal + OperatorNoteArrived no-op. Fields: `plan_id`, `iteration`, `mode`, `note_count`.

The sweep also orders `repair_work_in_review` for a Work in `InReview` whose newest Bundle has ended, unless a Reviewer or an integrator is still on that Bundle, and brings back an `Integrating` Bundle without an integrator like an `Accepted` one. The `WorkSpawner` trait is in `director/spawner.rs`.

The `reconcile_director` sweep emits one `info!` per recovery action (`director: recovered stuck Triaged bundle, spawned Reviewer` / `director: recovered stuck Accepted bundle, spawned Integrator` / `director: recovered InProgress Work, transitioned to Ready`) with the relevant id and the prior `updated_at` so a reader can correlate against the grace-window threshold.

Per-area contract tests in `tests/agents_visibility.rs`, `tests/reviewer_ac_visibility.rs`, `tests/bundle_manifest_visibility.rs`, `tests/director_visibility.rs` parse the production-shape `events.log` and assert presence + required fields. Operator grep patterns: [`docs/telemetry-grep-cookbook.md`](../../docs/telemetry-grep-cookbook.md).

## A Plan that is not active, and a shutdown

- The Director reads the Plan's status before each pass (`director/active.rs`), and again when a reply came. On a Plan that is not active it carries out nothing and `run_director` returns `Ok`. The notes of the operator stay unread then. A status that cannot be read is an error, never "active".
- `Shutdown` (`shutdown.rs`) is the flag and the wake-up of the daemon in one. `notify_waiters` wakes only who waits at that moment, so `requested()` is read before each model call, and `wait()` reads the flag before it sleeps. The Director calls the model through `reply::call_until`, so a failed call is not tried again either. The Implementer and the Reviewer use `reply::call` and finish within their drain. Never wait on the bare `Notify`. A test ends a run with `Shutdown::request`, as the daemon does.

## The limits of a Director

- `director/limits.rs` counts passes and time over all restarts inside one `run_director`. A session that failed after ten good passes gets its restarts back, so a limit per session never ended. A Plan without a failure has always had the same limits, so none stalls earlier than that. The revival of the Plan starts a new count.
- Before each restart inside a run, `WorkSpawner::may_start_director` asks the gate that the daemon asks before it starts a Director. When the budget is spent, the run ends, and the Plan waits for the budget.
- **A refusal of the model is no reason for a restart:** the same state would bring it again, and each one is paid for. The Plan stalls with the reason (`stall_plan_and_need_help`).
- A test that needs a restart has to fail with an error that is not retryable: `reply::call_until` tries the others again itself.

## What the Director sees

- `director/state.rs` builds the state from the store, `context` renders it. A Reviewed Bundle has the evidence of its review.
- `DirectorState.blocked` has the Blocked Works and no others. The reason of a failed attempt in the store is capped, so `reason_from_records` replaces it by the issues of the review or by the failed validation command and the end of its output. When there is no such record or it cannot be read, the stored reason stays.
- The history of later passes keeps each state without that section (`state_to_keep`). Otherwise every pass would pay for each Brief again.
- `compute_state_hash` does not know the failures: a loop of them would look like progress.
- The limit is `director.max-failure-chars`. `DirectorConfig::validate` refuses less than 4,000, and the daemon calls it at its start.

## What the Director can order

`director/action.rs`: `accept_bundle`, `retry_work`, `open_attempt`, `assign_work`, `done` and `need_help`. `WorkSpawner::override_work` is no order of the model: the sweep uses it for `Integrated -> Done`.

- An order counts only for what its pass has shown (`director/seen.rs`): `accept_bundle` for a Bundle and `assign_work` for a Work of the Plan, and `retry_work` for a Work that was shown as `Blocked` on exactly that attempt. This is asked before a record is read. So an order cannot reach another Plan, and none is about an attempt that failed while the model answered.
- **An order that does not fit is a wrong reply, not an outdated one.** Nothing of the reply is carried out, also no order beside it that fits: they were given together, and the next reply has them again. The Director is told what does not fit and is asked again in the same pass. `max-requeries` counts these replies and the ones that cannot be read together, and so does `max-parse-failures` with passes that got no usable reply. Never drop an order with a log line alone: the Director cannot learn from it.
- `failed_attempt` of `retry_work` is the attempt that the Director has seen fail. The name `attempt` was read as the number of the attempt that is ordered. `WorkSpawner::retry_work` also takes the Plan. An order that did fit, but whose Work is not `Blocked` on that attempt any more, is outdated: it is skipped here, before the retry budget is looked at, and refused once more by the daemon before the write.
- **An open question for the operator** (`Work::open_questions`) on a Blocked Work stalls the Plan in the next pass, before the model is asked. `waits_for_an_answer` has the text, and the daemon uses it too.
- **The repair of an audit** that is over (`Work::given_up`) is given up through `WorkSpawner::give_up_repair`: at the start of each pass, and instead of a retry when its attempt ended after that. A `need_help` does the same to a repair that is Blocked and the only open Work, and stalls the Plan in every other case. This call is awaited, unlike the other orders. The Director of the audit is asked next, because it knows the findings.
- A `retry_work` for a Work with a `Work::no_retry` stalls the Plan with that reason, before the retry budget is looked at. The state has told the Director before.
- Every stop of the Director goes through `director/stall.rs`. It adds to the reason the attempts of each Blocked Work, one line each, and the commands that go on. `DirectorError::NeedHelp` has the same text, because the runner saves it when the Director could not.
- A missing or unknown field in any order is an error, and the Director is asked again. An empty `guidance` is legal.
- `parse_director_actions` takes the first list of objects in a reply. It never goes on to another list when one cannot be read, wherever that one stands: `[]` or a `done` in the text would replace the order that was meant. An empty list counts only as the whole reply.

## The log of one attempt

`open_attempt` is answered in the parse loop of `iterate` (`director/log.rs`), and the model is asked again in the same pass.

- The question and the log are only in the messages of that pass. The history gets the state and the last reply, and the pattern tracker sees the order that came after the log. So a log neither costs anything later nor counts as a pass without progress.
- A reply that asks for a log is not carried out at all, and the answer says so when it had other orders.
- What cannot be opened is refused in words: a Work that is not one of this Plan or not Blocked, an attempt without an entry, an entry without a run, a trace that is gone or has nothing of the attempt, and one log more than `director.max-log-opens`. Only an error of the store is an error. After three replies that got no log, the next one ends the pass without an order.
- `FailedAttempt.implementer_run` names the trace. The run of the daemon that reviewed the Bundle can be another one.
- `attempt/log.rs` renders it, because `attempt.rs` writes the lines that it reads. A new `result` or a changed field needs a look there.
- `director.max-log-chars` holds for the lines, the last reply and the end together. The middle of the lines goes first. Inputs and errors stand on one line, longer text is indented.
- The `turn` line has `shown`: per tool of the round, in its order, how many characters of the result went into the conversation, without the notes. It is `null` when the attempt ended before the model could read them. When a line is missing, so that the numbers of tools and of sizes differ, the log says nothing about them.

## Passes of the Director without a call

`director/skip.rs` decides it, in `iterate`, after the state is rendered. The module's `decide` holds the conditions. What to keep when changing it:

- A skipped call becomes one `done` action, so every step after the call runs: pattern tracker, grace counter, snapshot and the limits on passes and time.
- An order is never followed by a skip. The pattern tracker has to see a useless order repeated.
- The comparison is on the rendered state. `compute_state_hash` leaves out `attempt_count` and the mode.
- Anything new that needs an order from the Director belongs in `only_waiting`.

## Director status snapshot sidecar (Phase 2 follow-ups)

`docs/design/2026-05-12-director-phase-2-followups.md` (Item 3) adds `DirectorStatusSnapshot` — a per-iteration snapshot of `current_mode`, the pattern tracker's `no_progress_streak` / `same_action_streak`, the iteration counter, the first action's kind/target/timestamp, the unread-note count, and the Phase 10 `needs_operator_iters` grace counter. `DirectorDeps::director_statuses` is the injected sink (typed `DirectorStatusMap = Arc<std::sync::RwLock<HashMap<PlanId, DirectorStatusSnapshot>>>`); `run_director_inner` writes one snapshot per iteration at step 6b (after the pattern tracker block + Phase 10 grace check, before the sleep). The lock is held only for a single `HashMap::insert` — no `.await` between acquire and drop. The downstream consumer is `loopr`'s `handle_director_status` IPC handler; see `loopr/CLAUDE.md`'s "Operator intervention (Director Phase 2)" section.

## See also

- [../../CLAUDE.md](../../CLAUDE.md): project-wide rules and crate map
- [../../docs/vision.md](../../docs/vision.md): architectural shape
- [.otto.yml](.otto.yml): scoped CI for this crate (`otto ci` inside this dir)
