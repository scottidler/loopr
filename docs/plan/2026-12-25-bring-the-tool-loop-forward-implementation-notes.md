# Implementation notes: Bring the March tool loop into v5

## Phase 1: Clean up the docs

### Design decisions
- The third run's result has a short cost table and a decision line: `docs/plan/2026-12-25-whitespace-comparison-run.md`, "Result of the third run". Row 2 of the decision rules asks for cost per role and what was built.
- The April implementer design says in its `Status:` line that this plan replaces its loop: `docs/design/2026-04-21-implementer.md`. The old loop stays in the code until Phase 6.
- The run figures were checked against the run's `costs.jsonl`, `trace.jsonl` and records before they were written down.

### Deviations
- The success criterion says the search prints 12 lines on main. On the `main` branch it prints 13. The extra one is the "features are earned" line, which was already removed in the working tree when the count was taken.
- The draft `docs/plan/2026-12-25-claude-code-as-implementer.md` was never tracked, so its deletion does not show in the commit. A copy is in the `rkvr` recovery bin.

### Tradeoffs
- Removed the whole sentence on per-role caps in `docs/vision.md` vs rewording it: the line before it already says which caps exist.

### Open questions
- `docs/intent.md`, "Open questions", still asks "What run evidence earns it?" about the TUI. The plan does not name it and the search does not match it. Should it go too?
