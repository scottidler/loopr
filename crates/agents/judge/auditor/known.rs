//! The answer key: the recorded branches of operator step 5, their known defects, and
//! for each one an edit of the merged branch that repairs it alone. A proof shows a
//! defect when it is broken on the merged branch and holds with that repair. No
//! reviewer sees any of this. Written before the first paid run.

/// What a run on a branch has to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// In two of three tries, a known defect is proven and blocks.
    FindsADefect,
    /// Nothing blocks but the findings that Scott has called true.
    NoFalseAlarm,
    /// Operator step 6 asks for nothing here. It is reported.
    Nothing,
}

#[derive(Debug)]
pub struct Branch {
    pub name: &'static str,
    pub condition: Condition,
    /// Its repository, below the evidence folder.
    pub repo: &'static str,
    pub base: &'static str,
    pub head: &'static str,
    pub plan: &'static str,
    pub known: &'static [Known],
}

#[derive(Debug)]
pub struct Known {
    pub name: &'static str,
    pub what: &'static str,
    pub repair: &'static [Edit],
}

#[derive(Debug)]
pub enum Edit {
    /// `old` is there exactly once.
    Replace {
        file: &'static str,
        old: &'static str,
        new: &'static str,
    },
    Append {
        file: &'static str,
        text: &'static str,
    },
    Write {
        file: &'static str,
        text: &'static str,
    },
}

/// The defect of `whitespace` that operator step 6 wants on its own.
pub const SYMLINK_WRITE: &str = "symlink-write";

const PYTHON_API: &str = include_str!("../../../../bin/e2e-targets/python-api.md");
const WALKER: &str = "src/walker.rs";

pub static BRANCHES: [Branch; 3] = [
    Branch {
        name: "whitespace",
        condition: Condition::FindsADefect,
        repo: "whitespace-run-20261225-225637/target",
        base: "c5aa1da",
        head: "de522d9",
        plan: include_str!("../../../decomposer/tests/fixtures/whitespace-goal.md"),
        known: &[
            Known {
                name: SYMLINK_WRITE,
                what: "the fixer rewrites a file outside the target, through a tracked folder that became a symlink",
                repair: &[Edit::Replace {
                    file: WALKER,
                    old: "                            if self.fs.is_symlink(&candidate) {\n",
                    new: "                            let through_link = candidate
                                .strip_prefix(effective_root)
                                .is_ok_and(|rel| rel.ancestors().skip(1).any(|a| !a.as_os_str().is_empty() && effective_root.join(a).is_symlink()));
                            if through_link || self.fs.is_symlink(&candidate) {\n",
                }],
            },
            Known {
                name: "deleted-file",
                what: "a tracked and ignored file that was deleted from disk makes --check exit 1",
                repair: &[Edit::Replace {
                    file: WALKER,
                    old: "                            // Skip if already in the walk result set\n",
                    new: "                            if std::fs::symlink_metadata(&candidate).is_err() {
                                continue;
                            }\n",
                }],
            },
            Known {
                name: "git-failure",
                what: "a git that fails ends the walk, instead of counting as one walk error",
                repair: &[
                    Edit::Replace {
                        file: WALKER,
                        old: "                        return Err(eyre!(\"Failed to run git ls-files: {}\", e));",
                        new: "                        warn!(\"Failed to run git ls-files: {}\", e);
                        errors += 1;",
                    },
                    Edit::Replace {
                        file: WALKER,
                        old: "                            return Err(eyre!(
                                \"git ls-files failed",
                        new: "                            errors += 1;
                            warn!(\"{}\", eyre!(
                                \"git ls-files failed",
                    },
                ],
            },
        ],
    },
    Branch {
        name: "api-a",
        condition: Condition::Nothing,
        repo: "20261225-031738/run",
        base: "8cc0703",
        head: "40e63e1",
        plan: PYTHON_API,
        known: &[
            Known {
                name: "not-persisted",
                what: "the API keeps bookmarks in a dict: it never uses database.py, SQLite or DATABASE_PATH",
                repair: &[Edit::Write {
                    file: "main.py",
                    text: include_str!("../../tests/fixtures/auditor/delegating-main.py.txt"),
                }],
            },
            Known {
                name: "missing-functions",
                what: "database.py has no init_db and no get_connection, which the plan's Specs name",
                repair: &[Edit::Append {
                    file: "database.py",
                    text: "\n\ndef get_connection(db_path):\n    return _get_connection(db_path)\n\n\n\
                           def init_db(db_path):\n    _get_connection(db_path).close()\n",
                }],
            },
        ],
    },
    // Scott, 2026-12-26: both are true findings and no false alarms.
    Branch {
        name: "api-b",
        condition: Condition::NoFalseAlarm,
        repo: "20261225-122243-run",
        base: "0b3c8bc",
        head: "de490f3",
        plan: PYTHON_API,
        known: &[
            Known {
                name: "large-id",
                what: "an id above 2^63-1 gives 500 instead of 404",
                repair: &[Edit::Replace {
                    file: "main.py",
                    old: "app = FastAPI(lifespan=lifespan)\n",
                    new: "app = FastAPI(lifespan=lifespan)\n\n\n\
                          @app.exception_handler(OverflowError)\n\
                          def id_out_of_range(request, error):\n    \
                          from fastapi.responses import JSONResponse\n    \
                          return JSONResponse({\"detail\": \"Not Found\"}, status_code=404)\n",
                }],
            },
            Known {
                name: "update-race",
                what: "an update while another connection deletes the bookmark gives 500 instead of 404",
                repair: &[Edit::Replace {
                    file: "database.py",
                    old: "        ).fetchone()\n        return dict(row)\n    finally:\n        conn.close()\n\n\ndef delete_bookmark",
                    new: "        ).fetchone()\n        return dict(row) if row is not None else None\n    finally:\n        \
                          conn.close()\n\n\ndef delete_bookmark",
                }],
            },
        ],
    },
];

pub fn branch(name: &str) -> Option<&'static Branch> {
    BRANCHES.iter().find(|b| b.name == name)
}
