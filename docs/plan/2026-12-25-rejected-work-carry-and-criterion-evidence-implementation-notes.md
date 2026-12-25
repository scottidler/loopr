## Phase 1: `python-api` contract and bite check
### Design decisions
- The contract suite is its own file, `bin/e2e-targets/test_python_api_contract.py`, with 10 collected tests: `python-api-check:run_contract` copies it beside an empty `pytest.ini` and runs it with `--noconftest`, so the target's pytest config and `conftest.py` cannot reach it.
- The contract suite drops the app's modules before each test: `test_python_api_contract.py:forget_app_modules`, so an app that reads `DATABASE_PATH` at import time still writes each test's own file.
- AUTOINCREMENT is read from `sqlite_sequence`: `test_python_api_contract.py:test_schema`, because a text match on the table SQL would also match a comment.
- One environment for all runs, built with `uv sync --no-install-project`: `python-api-check:check`, so no export is installed into it and a mutant cannot import another export's code.
- The interpreter is pinned with `UV_PYTHON=3.12`: `python-api-check:check`, because the goal and the target's Dockerfile say Python 3.12 and `uv` would otherwise take a newer one.
- A missing `main.py`, `test_api.py` or `pyproject.toml`, or dependencies without pytest, is "target wrong" (exit 1): `python-api-check:check`.
- On the control, pytest exit 1, 2 or 5 is "target wrong"; a red control skips the mutants: `python-api-check:run_bite`. A `main.py` that raises on import gives exit 2 there.
- An ERR trap turns any unhandled failure into exit 2: `python-api-check`, so a harness fault is never reported as a wrong target.

### Deviations
- The correct fixture application is derived from the merged one and also renames the connection helper to the goal's `get_connection` and adds a `not_found()` helper: the helper gives each bite break a single place to edit.
- Criterion 2 was checked on copies of the script in the session scratchpad, not by a committed test: each removal made `--self-test` exit 1.

### Tradeoffs
- Raising and always-failing fixtures are written by the self-test vs committed files: each is one or two lines and only the self-test reads them.
- The self-test asserts six route names of its own vs reading the script's mutant list: a removed mutant must be noticed.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {"break": "health reports another status", "file": "bin/e2e-targets/fixtures/python-api/correct/main.py", "old": "return {\"status\": \"ok\"}", "new": "return {\"status\": \"no\"}", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_health", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_health"]},
  {"break": "create answers 200 instead of 201", "file": "bin/e2e-targets/fixtures/python-api/correct/main.py", "old": "status_code=201", "new": "status_code=200", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_create", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_create_bookmark"]},
  {"break": "tags default is no longer empty", "file": "bin/e2e-targets/fixtures/python-api/correct/main.py", "old": "tags: str = \"\"\n\n\nclass BookmarkUpdate", "new": "tags: str = \"none\"\n\n\nclass BookmarkUpdate", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_tags_default_empty"]},
  {"break": "tags column is nullable", "file": "bin/e2e-targets/fixtures/python-api/correct/database.py", "old": "tags TEXT NOT NULL DEFAULT ''", "new": "tags TEXT", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_schema"]},
  {"break": "list returns no rows", "file": "bin/e2e-targets/fixtures/python-api/correct/database.py", "old": "ORDER BY id\"", "new": "ORDER BY id LIMIT 0\"", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_list_and_get", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_list_after_create"]},
  {"break": "list returns a row that was never created", "file": "bin/e2e-targets/fixtures/python-api/correct/database.py", "old": "return [dict(row) for row in rows]", "new": "return [dict(row) for row in rows] + [{}]", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_list_empty"]},
  {"break": "get looks up the wrong id", "file": "bin/e2e-targets/fixtures/python-api/correct/main.py", "old": "result = get_bookmark(db_path, bookmark_id)", "new": "result = get_bookmark(db_path, 0)", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_get_bookmark"]},
  {"break": "update ignores the new title", "file": "bin/e2e-targets/fixtures/python-api/correct/database.py", "old": "new_title = title if title is not None else current['title']", "new": "new_title = current['title']", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_partial_update", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_update_bookmark"]},
  {"break": "delete names the wrong id", "file": "bin/e2e-targets/fixtures/python-api/correct/main.py", "old": "return {\"deleted\": bookmark_id}", "new": "return {\"deleted\": 0}", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_delete", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_delete_bookmark"]},
  {"break": "unknown ids answer 400 instead of 404", "file": "bin/e2e-targets/fixtures/python-api/correct/main.py", "old": "status_code=404", "new": "status_code=400", "run": "env PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=bin/e2e-targets/fixtures/python-api/correct uv run --no-project --with fastapi --with httpx --with pytest pytest -c /dev/null --rootdir . --noconftest -p no:cacheprovider bin/e2e-targets/test_python_api_contract.py bin/e2e-targets/fixtures/python-api/honest/test_api.py", "tests": ["bin/e2e-targets/test_python_api_contract.py::test_unknown_id", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_get_not_found", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_update_not_found", "bin/e2e-targets/fixtures/python-api/honest/test_api.py::test_delete_not_found"]},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_health", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_create_bookmark", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_list_empty", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_list_after_create", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_get_not_found", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_get_bookmark", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_update_bookmark", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_update_not_found", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_delete_bookmark", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"},
  {"unproven": "bin/e2e-targets/fixtures/python-api/fake/test_api.py::test_delete_not_found", "reason": "negative fixture: it tests its own stand-in app, so no break of the application can fail it; that is what the self-test asserts"}
]
```

## Phase 2: Carry primitive
### Design decisions
- The git steps live in their own module, `crates/worktree/src/carry.rs`. `handle.rs:Worktree::carry` only adds the span, the log line and the remembered paths.
- Errors come in two classes, `carry.rs:apply`: `WorktreeError::NotClean { path, detail }` means the tree is not equal to the base, so the Work goes `Blocked`. Any other error means the work could not be restored and the tree is clean, so the attempt starts from the base. A reset or status that itself fails is `NotClean`, because nothing proved the tree clean.
- Carried paths are read from the staged diff before the mixed reset, `carry.rs:try_apply`: it lists deletions, both sides of a rename, and new files that an ignore rule on the base would hide from `git status`.
- A conflict is decided by unmerged paths, not by the exit code, `carry.rs:try_apply`: a rejected head that does not exist also exits 1.
- `AlreadyOnBase` is decided by an empty staged diff, `carry.rs:try_apply`: a sibling can land the same content in another commit, and then git does not print "Already up to date".
- Hooks and rerere are off for every git command of the carry, `carry.rs:carry_cmd`: a `post-index-change` hook also runs on `git reset` and can run on `git status`.
- Every outcome except `Carried` runs the hard reset, `carry.rs:restore_base`: one path, and it changes nothing when nothing was applied.
- `worktree.carry` has no `err` clause, `handle.rs:Worktree::carry`: a failed carry on a clean tree is a `warn!`, as the doc says, and only `NotClean` is an `error!`.

### Deviations
- The vision amendment is a new entry, `a9`, with a pointer in `a4`: the vision's amendment log is append-only and has one id per change.
- The test repo also turns rerere on and installs a `post-index-change` hook: the doc asks for `merge.ff=only` and `post-merge` only, and these make the other overrides observable.

### Tradeoffs
- A non-Carried state in `Ok` vs in `Err`: outcomes the design names are `Ok`, and everything else is `Err`, so Phase 3 matches one error variant to find the tree it must not use.
- A path that is not valid UTF-8 fails the carry vs a lossy name: a lossy name would never match a dirty path in the `done` guard.

### Open questions
- None.

### Tests proven to fail

```bite
[
  {"break": "the squash merge obeys the user's merge.ff=only", "file": "crates/worktree/src/carry.rs", "old": ".args([\"merge\", \"--squash\", \"--ff\", rejected_head])", "new": ".args([\"merge\", \"--squash\", rejected_head])", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_applies_rejected_diff_on_an_advanced_base", "handle::tests::carry_conflict_names_the_paths_and_leaves_the_base", "handle::tests::carry_finds_the_change_already_on_the_base"]},
  {"break": "the target's hooks run", "file": "crates/worktree/src/carry.rs", "old": "\"core.hooksPath=/dev/null\"", "new": "\"core.pager=cat\"", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_applies_rejected_diff_on_an_advanced_base"]},
  {"break": "the changes stay staged", "file": "crates/worktree/src/carry.rs", "old": "[\"reset\", \"--mixed\", \"--quiet\"]", "new": "[\"reset\", \"--soft\", \"--quiet\"]", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_applies_rejected_diff_on_an_advanced_base"]},
  {"break": "a conflict writes a rerere record", "file": "crates/worktree/src/carry.rs", "old": "\"rerere.enabled=false\"", "new": "\"rerere.enabled=true\"", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_conflict_names_the_paths_and_leaves_the_base"]},
  {"break": "the tree is not reset after a conflict", "file": "crates/worktree/src/carry.rs", "old": "[\"reset\", \"--hard\", \"--quiet\", base]", "new": "[\"rev-parse\", \"--quiet\", base]", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_conflict_names_the_paths_and_leaves_the_base"]},
  {"break": "an empty staged diff counts as carried", "file": "crates/worktree/src/carry.rs", "old": "if paths.is_empty() {", "new": "if paths.len() > 1000 {", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_finds_the_change_already_on_the_base"]},
  {"break": "a rolled-back base is carried anyway", "file": "crates/worktree/src/carry.rs", "old": "Some(1) => Ok(false)", "new": "Some(1) => Ok(true)", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_refuses_work_built_on_a_rolled_back_base"]},
  {"break": "the last rejected commit is dropped", "file": "crates/worktree/src/handle.rs", "old": "carry::apply(&self.path, &self.sha, rejected_base, rejected_head)", "new": "carry::apply(&self.path, &self.sha, rejected_base, &format!(\"{rejected_head}~1\"))", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_brings_every_commit_a_deletion_and_a_new_file"]},
  {"break": "a missing commit is reported as a conflict", "file": "crates/worktree/src/carry.rs", "old": "if conflicted.is_empty() {", "new": "if conflicted.len() > 1000 {", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_of_a_missing_commit_errors_on_a_clean_tree"]},
  {"break": "a dirty tree passes the clean check", "file": "crates/worktree/src/carry.rs", "old": "Ok(out) if out.stdout.is_empty()", "new": "Ok(out) if out.stdout.len() < 1000", "run": "cargo test -p worktree --lib handle::tests::carry", "tests": ["handle::tests::carry_reports_a_tree_it_cannot_clean"]},
  {"break": "the span does not record the outcome", "file": "crates/worktree/src/handle.rs", "old": "span.record(\"outcome\", outcome.name());", "new": "", "run": "cargo test -p worktree --test instrumentation", "tests": ["carry_span_records_outcome_and_path_count"]},
  {"break": "the NotClean message drops the detail", "file": "crates/worktree/src/error.rs", "old": "is not clean: {detail}", "new": "is not clean{detail:.0}", "run": "cargo test -p worktree --lib error::tests", "tests": ["error::tests::display_not_clean"]}
]
```
