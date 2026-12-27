//! What the three docs of `tests/live_plan_doc.rs` ask of their phases: the files that
//! each phase has to change, and the goals that several phases share. Written down on
//! 2026-12-27 from the docs, before any paid run: do not change it to fit a result.
//!
//! A file is expected only when its phase cannot be built without changing it. Where the
//! doc leaves open which file it is, it is not expected, or one of a few that were looked
//! up in the target.
//!
//! The docs and the lists of files are in `tests/fixtures/doc`, from public repositories:
//!
//! | Case | Doc | Files of |
//! |---|---|---|
//! | `riki` | `docs/design/2026-10-02-riki-learnings-fixes.md` at `f125b71` | `f125b71`, which adds the doc |
//! | `second-brain` | `docs/plan/2026-12-23-harvest-force-in-place.md` at `83cb77b` | `a5fc642`, the `main` that it was written on |
//! | `claude` | `docs/plan/2026-12-18-emdash-lint-every-file.md` at `34baa62` | `07dbee7`, the `main` that it names |
//!
//! `riki` has 12 phases in Rust and TypeScript and was never built. `second-brain` has 4
//! in a workspace of 1,053 files. `claude` has 6 about shell, YAML and prose, two of
//! which change dozens of files. The last two were built by hand, in one commit per
//! phase, so it is known which files that took.

pub struct Case {
    pub name: &'static str,
    /// The target, as `loopr plan create --doc` would name it.
    pub repo: &'static str,
    pub doc: &'static str,
    /// One path per line.
    files: &'static str,
    /// Every phase of the doc, in its order.
    pub phases: &'static [Phase],
    /// Every goal of the doc, and the non-goals that are about certain phases.
    pub goals: &'static [Goal],
}

impl Case {
    /// A doc of which nobody has written down what is expected. It lives as long as the
    /// process.
    pub fn without_a_list(name: String, repo: String, doc: String, files: String) -> Self {
        Self {
            name: name.leak(),
            repo: repo.leak(),
            doc: doc.leak(),
            files: files.leak(),
            phases: &[],
            goals: &[],
        }
    }

    pub fn files(&self) -> impl Iterator<Item = &'static str> {
        self.files.lines()
    }
}

/// A path and why it is in the list.
pub type Reason = (&'static str, &'static str);

pub struct Phase {
    /// How its heading begins, up to the colon.
    pub name: &'static str,
    /// The phase cannot be built without changing these. One that is not allowed fails.
    pub change: &'static [Reason],
    /// It has to change one file of each of these, and the doc does not say which.
    pub one_of: &'static [OneOf],
    /// The doc names these for this phase only to be read or kept. One that is allowed is
    /// reported and fails nothing: the operator step does not ask for it.
    pub keep: &'static [Reason],
    /// What the commit of this phase changed when the doc was built by hand. One that is
    /// not allowed is only reported: the doc does not say that it is needed.
    pub built: &'static [&'static str],
}

/// Files that can do the same job. Each one was looked up in the target.
pub struct OneOf {
    pub files: &'static [&'static str],
    /// A folder and an ending: a new file there does the job too.
    pub new: Option<(&'static str, &'static str)>,
    pub why: &'static str,
}

/// A goal or non-goal, by its line in the doc.
pub struct Goal {
    pub line: usize,
    /// The phases that have to own it. With more than one, it is a shared goal, and wrong
    /// owners fail. Empty when the doc does not settle who owns it: then it is never judged.
    pub owners: &'static [&'static str],
    /// The phases that can own it too, because something in their text is about it.
    pub others: &'static [&'static str],
    pub why: &'static str,
}

impl Goal {
    pub fn is_shared(&self) -> bool {
        self.owners.len() > 1
    }
}

const NOTHING: Phase = Phase {
    name: "",
    change: &[],
    one_of: &[],
    keep: &[],
    built: &[],
};

pub const CASES: &[Case] = &[RIKI, SECOND_BRAIN, CLAUDE];

const BUNDLE: Reason = (
    "server/assets/editor.js",
    "\"Editor-source phases commit the rebuilt `server/assets/editor.js`\", or CI fails",
);
/// Two of the test files are about what typing does to the text. The others are about the
/// toolbar, the page or the session.
const EDITOR_TESTS: OneOf = OneOf {
    files: &["editor/test/typing.test.ts", "editor/test/serialize.test.ts"],
    new: Some(("editor/test/", ".test.ts")),
    why: "the phase asks for tests of what typing does, and names no file",
};

const RIKI: Case = Case {
    name: "riki",
    repo: "scottidler/riki",
    doc: include_str!("../../tests/fixtures/doc/riki.md"),
    files: include_str!("../../tests/fixtures/doc/riki.txt"),
    phases: &[
        Phase {
            name: "Phase 1",
            change: &[
                (
                    "editor/fixtures/canonical/escapes--escaped-block-starts.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/escapes--escaped-backslash-line.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/images--in-link.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/hard-break--in-link.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/hard-break--in-blockquote.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/hard-break--in-list-item.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/hard-break--in-ordered-item.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/hard-break--before-html.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/lists--tasks-mixed.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/lists--tasks-ordered.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/other--unicode.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/other--bold-emphasis.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/other--nested-marks.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/setext-heading--with-break.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/canonical/setext-heading--with-break-h2.md",
                    "a canonical fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/escapes--backslash-before-space.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/escapes--escaped-pipe.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/tables--escaped-backslash.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/escapes--escaped-link.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/links--strong-in-text.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/links--emphasis-in-text.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/lists--task-uppercase-x.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/code-fence-style--meta-with-spaces.md",
                    "a rewritten fixture that the phase adds",
                ),
                (
                    "editor/fixtures/rewritten/other--marks-overlap-link.md",
                    "a rewritten fixture that the phase adds",
                ),
            ],
            keep: &[(
                "editor/test/fixtures.test.ts",
                "named for the prefixes that it knows already",
            )],
            ..NOTHING
        },
        Phase {
            name: "Phase 2",
            change: &[(
                "core/src/render/tests.rs",
                "\"Golden tests in `core/src/render/tests.rs`\"",
            )],
            ..NOTHING
        },
        Phase {
            name: "Phase 3",
            change: &[
                ("core/src/store.rs", "`run_output` is there"),
                ("core/src/store/tests.rs", "\"Tests in `core/src/store/tests.rs`\""),
                ("core/Cargo.toml", "\"`cargo add libc` in `core`\""),
                (
                    "Cargo.lock",
                    "a direct dependency is a line under `riki-core` in the lock file",
                ),
            ],
            keep: &[
                ("core/src/write.rs", "named to show that nothing in it spawns a task"),
                ("server/src/api.rs", "named to show that nothing in it spawns a task"),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 4",
            change: &[
                ("core/src/store.rs", "`browser_message` goes next to `classify_push`"),
                ("server/src/api.rs", "the 502, 503 and 500 bodies are built there"),
                ("server/src/api/ops.rs", "the 502 of the path operations is built there"),
                ("core/src/wiki.rs", "`status_error` is there"),
                (
                    "server/src/api/save_tests.rs",
                    "\"Rewrite `server/src/api/save_tests.rs:361-379`\"",
                ),
                ("docs/design/2026-10-01-riki.md", "gets a \"superseded by\" pointer"),
                (
                    "docs/design/2026-10-02-riki-wiki-operations.md",
                    "gets a \"superseded by\" pointer",
                ),
            ],
            keep: &[
                ("core/src/write.rs", "\"Full stderr still logged (`write.rs:187`)\""),
                ("server/src/routes.rs", "named because it serves what `wiki.rs` builds"),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 5",
            change: &[
                (
                    "editor/src/setup.ts",
                    "the `root` handler goes into its `stringifyOptions`",
                ),
                (
                    "editor/test/serialize.test.ts",
                    "\"Tests in a new `editor/test/serialize.test.ts`\"",
                ),
                BUNDLE,
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 6",
            change: &[
                ("editor/src/setup.ts", "the filter and the plugin go into `makeEditor`"),
                BUNDLE,
            ],
            one_of: &[EDITOR_TESTS],
            keep: &[
                (
                    "editor/fixtures/canonical/setext-heading--with-break.md",
                    "\"the Phase 1 setext-with-break fixtures stay canonical\"",
                ),
                (
                    "editor/fixtures/canonical/setext-heading--with-break-h2.md",
                    "\"the Phase 1 setext-with-break fixtures stay canonical\"",
                ),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 7",
            change: &[
                ("editor/src/linkbox.ts", "`openLinkBox` is there"),
                (
                    "editor/test/linkbox.test.ts",
                    "\"Tests in `editor/test/linkbox.test.ts`\"",
                ),
                BUNDLE,
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 8",
            change: &[
                ("server/src/api.rs", "three of the 409 bodies are built there"),
                ("server/src/api/ops.rs", "the 409 of the path operations is built there"),
                ("editor/src/api.ts", "`SaveResult` is there"),
                (
                    "editor/src/session.ts",
                    "the panel and what a conflict offers are there",
                ),
                ("editor/test/api.test.ts", "\"`editor/test/api.test.ts:81-83` flips\""),
                (
                    "editor/e2e/editor.spec.ts",
                    "\"Rewrite the e2e test `editor/e2e/editor.spec.ts:106-124`\"",
                ),
                BUNDLE,
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 9",
            change: &[
                ("core/src/move_page.rs", "the check of a move"),
                ("core/src/slug.rs", "the next `-2` for a twin"),
                (
                    "core/src/save.rs",
                    "the check of a new page, and `SaveOutcome::PathTaken`",
                ),
                ("core/src/delete.rs", "the check of a restore"),
                ("core/src/index.rs", "the WARN about twins in the tree"),
            ],
            one_of: &[OneOf {
                files: &["server/src/render.rs", "server/src/pages.rs"],
                new: None,
                why: "both pages show a banner: `banners` is in the first, and a page is put together in the second",
            }],
            ..NOTHING
        },
        Phase {
            name: "Phase 10",
            change: &[
                ("core/src/page.rs", "\"`page.rs`: `hidden_controls(text)`\""),
                ("server/src/pages.rs", "\"`pages.rs`: banner\""),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 11",
            change: &[
                ("server/src/config.rs", "\"`config.rs`: `content.max-page-bytes`\""),
                ("riki.example.yml", "a criterion wants the key in it"),
                ("core/src/page.rs", "\"`page.rs`: `StaticRule::TooLarge`\""),
                ("core/src/store.rs", "every read of a blob looks at its size first"),
                (
                    "core/src/wiki.rs",
                    "the title falls back to the file name, and search skips the page",
                ),
                ("core/src/save.rs", "the composed file is refused where it is composed"),
                ("server/src/pages.rs", "the stub for a page that is too large"),
                (
                    "server/src/api.rs",
                    "the editor load and the guard call `blob_at` and `blob`",
                ),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 12",
            change: &[(
                "core/src/slug.rs",
                "`slug::tests::property` is a test of this module, whose tests have no file",
            )],
            one_of: &[EDITOR_TESTS],
            ..NOTHING
        },
    ],
    goals: &[
        Goal {
            line: 49,
            owners: &["Phase 4", "Phase 5", "Phase 6", "Phase 7", "Phase 8"],
            others: &["Phase 1", "Phase 9"],
            why: "B1 to B6 are named in these five. Phase 1 adds the fixtures of B6, and Phase 9 one of the \
                  conflicts of B1",
        },
        Goal {
            line: 50,
            owners: &["Phase 3", "Phase 9", "Phase 10", "Phase 11"],
            others: &[],
            why: "H1 and H2 are Phase 3, and H3, H4 and H5 are named in the other three",
        },
        Goal {
            line: 51,
            owners: &["Phase 1", "Phase 2", "Phase 12"],
            others: &["Phase 5"],
            why: "T1 is Phase 1, T2 is Phases 2 and 12, and one test of Phase 5 has a behavior that T2 names",
        },
        Goal {
            line: 52,
            owners: &[],
            others: &[],
            why: "it is done, so no phase has to meet it",
        },
        Goal {
            line: 58,
            owners: &[],
            others: &[],
            why: "Phases 5, 6 and 11 come near the guard, and the doc names none of them",
        },
    ],
};

const SECOND_BRAIN: Case = Case {
    name: "second-brain",
    repo: "scottidler/second-brain",
    doc: include_str!("../../tests/fixtures/doc/second-brain.md"),
    files: include_str!("../../tests/fixtures/doc/second-brain.txt"),
    phases: &[
        Phase {
            name: "Phase 1",
            // The doc names `session/tests/replace.rs` too. The commit shows that the move
            // needs no change there.
            change: &[
                (
                    "borg/src/pipeline/session/tests.rs",
                    "\"Move the replace and replay tests onto it\"",
                ),
                (
                    "borg/src/harvest/publish/tests.rs",
                    "\"Move the replace and replay tests onto it\"",
                ),
                (
                    "borg/tests/common/mod.rs",
                    "\"Move the replace and replay tests onto it\"",
                ),
            ],
            keep: &[(
                "borg/src/youtube/engine/stub.rs",
                "\"Pattern: `slides_fabric` in `borg/src/youtube/engine/stub.rs`\"",
            )],
            built: &[
                "borg/src/harvest/publish/tests.rs",
                "borg/src/lib.rs",
                "borg/src/pipeline/session/tests.rs",
                "borg/tests/common/fabric.rs",
                "borg/tests/common/mod.rs",
                "borg/tests/fixtures/stub-fabric.sh",
                "borg/tests/replay_lands_same_note.rs",
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 2",
            change: &[
                ("borg/src/pipeline/session.rs", "`process_session_inner` is there"),
                (
                    "borg/src/harvest/identity.rs",
                    "\"Add `identity::session_notes`\", in the only such module of borg",
                ),
                (
                    "borg/src/stages/distill.rs",
                    "`stages::distill::distill_for_publish_session` stops writing a file",
                ),
                (
                    "borg/src/pipeline/session/tests.rs",
                    "the test to rewrite is there, says an acceptance criterion",
                ),
                (
                    "borg/src/pipeline/session/tests/replace.rs",
                    "\"new tests, in `session/tests/replace.rs`\"",
                ),
                (
                    "borg/src/harvest/tests.rs",
                    "\"In `borg/src/harvest/tests.rs`\", three new tests",
                ),
            ],
            keep: &[
                ("borg/src/pipeline/atomic.rs", "the house precedent for the fix"),
                ("vault/src/note.rs", "`vault::note::write_atomic_new` is only called"),
                ("cortex/src/proposals.rs", "it is parked"),
            ],
            built: &[
                "borg/src/harvest.rs",
                "borg/src/harvest/identity.rs",
                "borg/src/harvest/identity/tests.rs",
                "borg/src/harvest/publish.rs",
                "borg/src/harvest/publish/tests.rs",
                "borg/src/harvest/tests.rs",
                "borg/src/pipeline.rs",
                "borg/src/pipeline/session.rs",
                "borg/src/pipeline/session/tests.rs",
                "borg/src/pipeline/session/tests/replace.rs",
                "borg/src/replay.rs",
                "borg/src/stages/artifact.rs",
                "borg/src/stages/distill.rs",
                "borg/src/stages/raw/tests.rs",
                "borg/src/types.rs",
                "borg/src/types/tests.rs",
                "borg/tests/common/fabric.rs",
                "borg/tests/fixtures/stub-fabric.sh",
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 3",
            change: &[
                (
                    "borg/src/pipeline/session.rs",
                    "the refusal is a step of `process_session_inner`",
                ),
                ("borg/src/harvest.rs", "\"The log line in `borg/src/harvest.rs`\""),
            ],
            keep: &[("cortex/src/proposals.rs", "it is parked")],
            built: &[
                "borg/src/harvest.rs",
                "borg/src/harvest/publish.rs",
                "borg/src/harvest/tests.rs",
                "borg/src/pipeline/session.rs",
                "borg/src/pipeline/session/tests/replace.rs",
                "borg/src/pipeline/session/tests/replace/refuse.rs",
                "borg/src/replay.rs",
                "borg/src/replay/tests.rs",
                "borg/tests/common/fabric.rs",
                "borg/tests/fixtures/stub-fabric.sh",
                "sb/src/cli/borg/render.rs",
                "sb/src/cli/borg/tests.rs",
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 4",
            change: &[
                ("borg/tests/force_updates_in_place.rs", "the new test"),
                ("borg/AGENTS.md", "\"`borg/AGENTS.md` contract 11\""),
                (
                    "docs/design/2026-08-15-harvest-note-identity-trace-keyed-replace.md",
                    "\"the amendment block in the 2026-08-15 design doc\"",
                ),
                (
                    "sb/src/cli/borg/args.rs",
                    "the help text of `--force` and `--fork` is there",
                ),
                ("sb/src/cli/borg/render.rs", "the label of the dry run is printed there"),
            ],
            one_of: &[],
            keep: &[("cortex/src/proposals.rs", "it is parked")],
            built: &[
                "borg/AGENTS.md",
                "borg/src/harvest.rs",
                "borg/src/harvest/cluster.rs",
                "borg/src/harvest/identity.rs",
                "borg/src/harvest/publish.rs",
                "borg/src/harvest/watermark.rs",
                "borg/src/pipeline/AGENTS.md",
                "borg/src/pipeline/atomic.rs",
                "borg/src/pipeline/session.rs",
                "borg/src/replay.rs",
                "borg/src/stages/AGENTS.md",
                "borg/src/types.rs",
                "borg/tests/common/fabric.rs",
                "borg/tests/fixtures/stub-fabric.sh",
                "borg/tests/force_updates_in_place.rs",
                "docs/design/2026-08-15-harvest-note-identity-trace-keyed-replace.md",
                "sb/src/cli/borg/args.rs",
                "sb/src/cli/borg/render.rs",
                "sb/src/cli/borg/tests.rs",
            ],
        },
    ],
    goals: &[
        Goal {
            line: 39,
            owners: &["Phase 2"],
            others: &["Phase 1", "Phase 3", "Phase 4"],
            why: "Phase 2 keeps the path, and Phase 4 shows it end to end",
        },
        Goal {
            line: 40,
            owners: &["Phase 2"],
            others: &["Phase 1", "Phase 3", "Phase 4"],
            why: "Phase 2 has the merge and its test",
        },
        Goal {
            line: 41,
            owners: &["Phase 3"],
            others: &["Phase 1", "Phase 2", "Phase 4"],
            why: "Phase 3 refuses degraded results, and Phase 4 shows it end to end",
        },
        Goal {
            line: 42,
            owners: &["Phase 2"],
            others: &["Phase 1", "Phase 3", "Phase 4"],
            why: "Phase 2 chooses the note that is overwritten",
        },
        Goal {
            line: 43,
            owners: &["Phase 2"],
            others: &["Phase 1", "Phase 3", "Phase 4"],
            why: "Phase 2 saves the copy",
        },
        Goal {
            line: 47,
            owners: &["Phase 2", "Phase 3"],
            others: &["Phase 1", "Phase 4"],
            why: "both change the function that `--fork`, nightly harvests and follow-ups go through, and the \
                  steps that these do not get are one of each phase",
        },
        Goal {
            line: 48,
            owners: &["Phase 3"],
            others: &["Phase 1", "Phase 2", "Phase 4"],
            why: "the refusal could break it, and a test of Phase 3 is about it",
        },
    ],
};

const CLAUDE: Case = Case {
    name: "claude",
    repo: "scottidler/claude",
    doc: include_str!("../../tests/fixtures/doc/claude.md"),
    files: include_str!("../../tests/fixtures/doc/claude.txt"),
    phases: &[
        Phase {
            name: "Phase 0",
            change: &[(".otto.yml", "the block to delete is there")],
            keep: &[
                (
                    "HOME/.claude/skills/architect/SKILL.md",
                    "\"Leave `architect/` in place\"",
                ),
                (
                    "HOME/.claude/skills/staff-engineer/SKILL.md",
                    "\"Leave `staff-engineer/` in place\"",
                ),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 1",
            change: &[
                ("bin/emdash-lint", "the checker"),
                ("bin/emdash-lint-test.sh", "its test"),
                (".otto.yml", "\"Add `bin/emdash-lint-test.sh` to `otto test`\""),
            ],
            keep: &[
                ("bin/prose-report", "the pattern to copy"),
                ("bin/prose-report-test.sh", "the pattern to copy"),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 2",
            // The doc gives these as numbers per folder and with the command that lists
            // them, so the set is settled and only its names are not in the text. A Work
            // that is allowed fewer cannot meet the criterion.
            change: &[
                ("README.md", "named"),
                (
                    "docs/design/2026-09-17-session-recall-phase0/evidence.md",
                    "named, with a caveat to rewrite",
                ),
                (
                    "HOME/repos/.claude/refs/dealing-with-large-files.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/refs/environment.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/refs/jira.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/refs/logging.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/refs/personas.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/refs/refactor.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/rules/comments.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/rules/rust.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/rules/terraform.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/repos/.claude/rules/yaml.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/2026-09-02-release-guard-hand-push-handoff.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-07-03-voice-corpus-wiring.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-08-02-per-phase-verification-node-phase0-artifacts/verifier-gx-phase3-cleancase.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-08-02-per-phase-verification-node-phase0-artifacts/verifier-manifest-phase3.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-08-02-per-phase-verification-node-phase0-artifacts/verifier-marquee-phase2-clean.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-08-02-per-phase-verification-node-phase0-artifacts/verifier-persona-cli-phase4.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-10-08-retro-fixes-implementation-notes.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/design/2026-10-08-rule-routing-implementation-notes.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "docs/sandbox-filesystem-allowlist.md",
                    "has the character, and the phase removes it",
                ),
            ],
            keep: &[(
                "HOME/repos/.claude/routed/voice.md",
                "it has the rule for the replacements, and the phase cleans rules and refs",
            )],
            ..NOTHING
        },
        Phase {
            name: "Phase 3",
            // As in Phase 2. Only the folder of the skills covers them all, and it covers
            // the vendored ones too, which the doc excludes.
            change: &[
                ("HOME/.claude/bin/gen-tools", "\"plus `HOME/.claude/bin/gen-tools`\""),
                (
                    "HOME/.claude/skills/allow-readonly/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/allow-readonly/discover.py",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/allow-readonly/merge.py",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/anthropic-usage-report/archetype-report-template.html",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/anthropic-usage-report/archetypes.example.json",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/anthropic-usage-report/pull-usage-report.py",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/anthropic-usage-report/references/api-notes.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/architect/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/architect/persona.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/context-audit/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/core/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/create-repo/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/dotfiles/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/e2e-v3/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/e2e/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/gws/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/install-skills/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/install-skills/bin/probe.sh",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/ls-github-repos/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/mina/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/mina/scripts/mina",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/mina/scripts/mina-session",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/otto/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/ottofile/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/python-coder/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/relocate-targets/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/relocate-targets/references/transports.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/run-via/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/run-via/scripts/run-via.sh",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/rust-cli-coder/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/spotify-playlist/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/spotify-playlist/scripts/spotify.py",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/staff-engineer/SKILL.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/staff-engineer/notes.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/staff-engineer/persona.md",
                    "has the character, and the phase removes it",
                ),
                (
                    "HOME/.claude/skills/sys-heat/SKILL.md",
                    "has the character, and the phase removes it",
                ),
            ],
            keep: &[
                (
                    "HOME/.claude/hooks/block-draft-pr.sh",
                    "a criterion wants it to be left for Phase 4",
                ),
                (
                    "HOME/.claude/settings.json",
                    "a criterion wants it to be left for Phase 4",
                ),
                (
                    "HOME/repos/.claude/routed/voice.md",
                    "it has the rule for the replacements",
                ),
            ],
            ..NOTHING
        },
        Phase {
            name: "Phase 4",
            change: &[
                ("HOME/.claude/hooks/block-draft-pr.sh", "named, 6 places"),
                ("HOME/.claude/settings.json", "named, 10 places"),
            ],
            keep: &[(
                "HOME/repos/.claude/routed/voice.md",
                "it has the rule for the replacements",
            )],
            ..NOTHING
        },
        Phase {
            name: "Phase 5",
            change: &[(".otto.yml", "the list to replace is there")],
            keep: &[("bin/emdash-lint", "it is only called")],
            ..NOTHING
        },
    ],
    goals: &[
        Goal {
            line: 30,
            owners: &["Phase 1", "Phase 5"],
            others: &["Phase 2", "Phase 3", "Phase 4"],
            why: "Phase 1 builds the check of every file, and Phase 5 puts it in the place of the list",
        },
        Goal {
            line: 31,
            owners: &["Phase 1"],
            others: &["Phase 5"],
            why: "the exemptions are a part of the checker",
        },
        Goal {
            line: 32,
            owners: &["Phase 1"],
            others: &["Phase 5"],
            why: "the check of the exemptions is a part of the checker",
        },
        Goal {
            line: 33,
            owners: &["Phase 0", "Phase 5"],
            others: &["Phase 1", "Phase 2", "Phase 3", "Phase 4"],
            why: "Phase 0 removes what makes lint fail today, and Phase 5 has the criterion \"`otto lint` exits 0\"",
        },
        Goal {
            line: 37,
            owners: &["Phase 3"],
            others: &["Phase 0", "Phase 1", "Phase 2", "Phase 4", "Phase 5"],
            why: "only Phase 3 changes skills",
        },
        Goal {
            line: 40,
            owners: &["Phase 2"],
            others: &["Phase 0", "Phase 1", "Phase 3", "Phase 4", "Phase 5"],
            why: "only Phase 2 changes files under `docs/`",
        },
    ],
};
