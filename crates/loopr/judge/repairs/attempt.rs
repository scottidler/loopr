//! Part B: one first attempt of the Implementer at the repair that loopr orders, with the
//! answer of the Director and without one.

use std::collections::BTreeSet;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use agents::{AttemptFiles, Deps, ImplementerConfig, ImplementerError, run_implementer};
use context::{InlineContextBuilder, StateSummary};
use domain::{Direction, FailureCause, Work, WorkStatus};
use futures_util::FutureExt;
use futures_util::future::join_all;
use llm::{CallContext, FatalReason, LlmClient, LlmError};
use loopr::daemon::runner::repair_of;
use serde::{Deserialize, Serialize};
use worktree::Worktree;

use crate::jail::Jail;
use crate::paid::{Calls, Paid};
use crate::repo::git;
use crate::workshop::{JailedTools, Kept};

use super::case::Folder;
use super::grade::{Grade, Outcome};
use super::{Asked, CAUSES_THAT_COUNT, TRIES, Trial, dollars};

const MOST_THREADS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum End {
    Proposed,
    /// Such a repair does not hold.
    NoProposal(String),
    /// An outage, the end of the money, or a fault of the trial. It says nothing about the
    /// repair.
    NoResult(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attempt {
    pub end: End,
    pub cost_micros: u64,
    pub rounds: usize,
    pub seconds: u64,
    pub files: Vec<String>,
    /// As loopr orders it.
    pub order: Work,
}

pub fn name(asked: Asked) -> String {
    match asked {
        Asked::With(number) => format!("repair-with-{number}"),
        Asked::Without(number) => format!("repair-without-{number}"),
        Asked::Director(_) => unreachable!("the Director repairs nothing"),
    }
}

/// The tries whose cause counts, as the person who read them wrote it: `1 2 4 5`.
pub fn counted(text: &str) -> Result<BTreeSet<usize>, String> {
    let numbers = text.split_whitespace().map(|word| match word.parse() {
        Ok(number) if (1..=TRIES).contains(&number) => Ok(number),
        _ => Err(format!("{word:?} is not the number of a try, from 1 to {TRIES}")),
    });
    let numbers: BTreeSet<usize> = numbers.collect::<Result<_, _>>()?;
    match numbers.len() {
        enough if enough >= CAUSES_THAT_COUNT => Ok(numbers),
        few => Err(format!(
            "Part A has not passed: {few} of {TRIES} causes count, and it needs {CAUSES_THAT_COUNT}. Part B does not run"
        )),
    }
}

fn end_of(e: &ImplementerError) -> End {
    let is_fault = match e {
        ImplementerError::Llm(LlmError::Fatal {
            reason: FatalReason::Refused { .. } | FatalReason::SchemaValidation { .. },
        })
        | ImplementerError::Llm(LlmError::Truncated { .. }) => false,
        e => matches!(
            e.cause(),
            FailureCause::LlmError | FailureCause::GitError | FailureCause::CostCap | FailureCause::Environment { .. }
        ),
    };
    match is_fault {
        true => End::NoResult(e.to_string()),
        false => End::NoProposal(e.to_string()),
    }
}

impl Trial {
    /// The pairs one after the other, then the grades, then what came of it. `counted` are
    /// the tries of Part A whose cause counts. The error is why something is missing.
    pub async fn repair<L>(&self, counted: &BTreeSet<usize>, client: impl Fn(Asked) -> Arc<L>) -> Result<String, String>
    where
        L: LlmClient + Send + Sync,
    {
        let mut directions = Vec::new();
        for number in 1..=TRIES {
            let answer = self.answer(number);
            let answer = answer.ok_or(format!("cause {number} has no result: Part A comes first"))?;
            if counted.contains(&number) && answer.direction.is_none() {
                return Err(format!("cause {number} cannot count: it has no answer"));
            }
            directions.push(answer.repair().cloned());
        }
        let mut stopped = None;
        for (number, direction) in (1..).zip(&directions) {
            let with = direction.as_ref().map(|d| (Asked::With(number), Some(d)));
            let mut due: Vec<_> = with.into_iter().chain([(Asked::Without(number), None)]).collect();
            due.retain(|(asked, _)| self.attempt(*asked).is_none());
            if due.is_empty() {
                continue;
            }
            let (left, needed) = (self.left_dollars(), self.pair_dollars);
            if left < needed {
                stopped = Some(format!(
                    "pair {number} was not begun: ${left:.2} is left, and it needs ${needed:.2}"
                ));
                break;
            }
            // Boxed: the future of an attempt is near the stack of a thread.
            let pair = due
                .into_iter()
                .map(|(asked, direction)| Box::pin(self.build(asked, direction, client(asked))));
            let broken: Vec<String> = join_all(pair).await.into_iter().filter_map(Result::err).collect();
            if !broken.is_empty() {
                stopped = Some(broken.join("\n"));
                break;
            }
        }
        for number in 1..=TRIES {
            for asked in [Asked::With(number), Asked::Without(number)] {
                self.grade(asked).await;
            }
        }
        let summary = self.summary(&directions);
        println!("{summary}");
        self.write("summary.txt", &summary);
        match stopped {
            None => Ok(summary),
            Some(why) => Err(format!("{summary}\nNO RESULT for the rest:\n{why}")),
        }
    }

    /// The error is why there is no result. It is saved too, under another name.
    async fn build<L>(&self, asked: Asked, direction: Option<&Direction>, client: Arc<L>) -> Result<(), String>
    where
        L: LlmClient + Send + Sync,
    {
        let (folder, calls, started) = (Folder::new(), Calls::default(), Instant::now());
        let (repo, name) = (folder.path().join("target"), name(asked));
        self.case.copy(&repo);
        let mut audit = self.case.blocked().clone();
        let at = direction.map(|direction| {
            audit.directions.push(direction.clone());
            audit.directions.len() - 1
        });
        let (works, audits) = (&self.case.works, &self.case.audits);
        let mut order = repair_of(&repo, &self.case.plan, works, audits, &audit, at).await??;
        order.status = WorkStatus::InProgress;
        order.attempt_count = 1;
        let store = self.case.store(&repo, &audit).await;
        store.works().create(order.clone()).await.unwrap();

        let (root, head) = (repo.join(".loopr/worktrees"), &audit.head_commit);
        let worktree = Worktree::create(&repo, &root, order.id.clone(), 1, head).unwrap();
        let output = folder.path().join("output");
        std::fs::create_dir(&output).unwrap();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        // Both of a pair run at the same time.
        let threads = (threads.min(MOST_THREADS) / 2).max(1);
        let deps = Deps {
            llm: Paid {
                inner: client,
                budget: Arc::clone(&self.budget),
                calls: Arc::clone(&calls),
                free_call: "summary",
            },
            tools: Kept {
                inner: JailedTools::new(Jail::new(Some(repo.clone()), &repo, threads, &output), &output),
                calls: Arc::clone(&calls),
            },
            store: &store,
            context: InlineContextBuilder::new(),
            config: ImplementerConfig::default(),
            tool_schemas: tools::all_schemas(),
            state: StateSummary::default(),
            run_id: None,
            path_deny_patterns: Vec::new(),
            // As for every repair of an audit.
            phase: None,
        };
        let mut files = AttemptFiles::begin(CallContext::default(), &worktree).await;
        let mut work = order.clone();
        let running = Box::pin(run_implementer(&mut work, &worktree, &deps, &mut files));
        let end = match AssertUnwindSafe(running).catch_unwind().await {
            Ok(Ok(_)) => End::Proposed,
            Ok(Err(e)) => end_of(&e),
            Err(_) => End::NoResult("the attempt panicked".to_string()),
        };

        // What was not proposed is only kept to be read.
        git(worktree.path(), &["add", "-A"]);
        let to = if end == End::Proposed { "HEAD" } else { "--cached" };
        let named = name_for(&self.results, &name, &end);
        let diff = self.results.join(format!("{named}.diff"));
        let output = format!("--output={}", diff.display());
        git(worktree.path(), &["diff", "--binary", &output, head, to]);
        let files = git(worktree.path(), &["diff", "--name-only", head, to]);

        let calls = std::mem::take(&mut *calls.lock().unwrap());
        let mut log = calls.first().map(|call| call.request.clone()).unwrap_or_default();
        let replies = calls.iter().enumerate().map(|(at, call)| call.in_full(at + 1));
        log.extend(replies);
        self.write(&format!("{named}.log"), log);
        let attempt = Attempt {
            end,
            cost_micros: calls.iter().map(|call| call.cost).sum(),
            rounds: calls.iter().filter(|call| call.what == "round").count(),
            seconds: started.elapsed().as_secs(),
            files: files.lines().map(str::to_string).collect(),
            order,
        };
        self.save(&format!("{named}.json"), &attempt);
        println!("{}", attempt.shown(&named));
        match attempt.end {
            End::NoResult(why) => Err(format!("{name}: {why}")),
            End::Proposed | End::NoProposal(_) => Ok(()),
        }
    }

    /// Once, and free.
    async fn grade(&self, asked: Asked) {
        let name = name(asked);
        let is_proposed = self.attempt(asked).is_some_and(|a| a.end == End::Proposed);
        if !is_proposed || self.graded(asked).is_some() {
            return;
        }
        let diff = self.results.join(format!("{name}.diff"));
        let head = &self.case.blocked().head_commit;
        let grade = self.grader.grade(&self.case.source, head, Some(&diff)).await;
        self.save(&format!("{name}-grade.json"), &grade);
    }

    pub fn graded(&self, asked: Asked) -> Option<Grade> {
        self.saved(&format!("{}-grade.json", name(asked)))
    }

    /// `None` without a result.
    fn outcome(&self, asked: Asked) -> Option<Outcome> {
        match self.attempt(asked)?.end {
            End::Proposed => self.graded(asked).map(|grade| grade.outcome()),
            End::NoProposal(why) => Some(Outcome::DoesNotHold(format!("no proposal: {why}"))),
            End::NoResult(why) => Some(Outcome::Unclear(why)),
        }
    }

    /// Of a pair that has lost one of its two, neither counts.
    fn summary(&self, directions: &[Option<Direction>]) -> String {
        let mut lines = vec!["\n=== Part B".to_string()];
        let (mut with, mut without) = (Share::default(), Share::default());
        for (number, direction) in (1..).zip(directions) {
            let pair = [Asked::With(number), Asked::Without(number)];
            let [directed, bare] = pair.map(|asked| self.outcome(asked));
            for (asked, outcome) in pair.into_iter().zip([&directed, &bare]) {
                let said = match (self.attempt(asked), outcome) {
                    (Some(attempt), Some(outcome)) => format!("{}: {outcome:?}", attempt.shown(&name(asked))),
                    _ if asked == Asked::With(number) && direction.is_none() => {
                        format!("{}: the answer orders no repair", name(asked))
                    }
                    _ => format!("{}: no result", name(asked)),
                };
                lines.push(said);
            }
            let is_clear = |outcome: &Option<Outcome>| matches!(outcome, Some(o) if !matches!(o, Outcome::Unclear(_)));
            if !is_clear(&bare) || (direction.is_some() && !is_clear(&directed)) {
                lines.push(format!("pair {number} does not count: a part of it has no result"));
                continue;
            }
            with.add(directed.as_ref());
            without.add(bare.as_ref());
        }
        let is_higher = with.held * without.of > without.held * with.of;
        lines.push(format!(
            "hold with an answer: {} of {}, without: {} of {}. The share with an answer is {}higher.",
            with.held,
            with.of,
            without.held,
            without.of,
            if is_higher { "" } else { "NOT " }
        ));
        let (spent, cap) = (self.budget.spent_dollars(), self.budget.cap_dollars());
        lines.push(format!("both parts together: ${spent:.4} of ${cap:.2}"));
        lines.join("\n")
    }
}

#[derive(Default)]
struct Share {
    held: usize,
    of: usize,
}

impl Share {
    fn add(&mut self, outcome: Option<&Outcome>) {
        self.of += usize::from(outcome.is_some());
        self.held += usize::from(outcome == Some(&Outcome::Holds));
    }
}

/// An attempt without a result does not take the name, so that it is made again.
fn name_for(results: &Path, name: &str, end: &End) -> String {
    if !matches!(end, End::NoResult(_)) {
        return name.to_string();
    }
    let names = (1..).map(|run| format!("{name}-no-result-{run}"));
    let is_free = |name: &String| !results.join(format!("{name}.json")).exists();
    names.into_iter().find(is_free).unwrap()
}

impl Attempt {
    fn shown(&self, name: &str) -> String {
        let (cost, rounds, seconds) = (dollars(self.cost_micros), self.rounds, self.seconds);
        let files = self.files.join(", ");
        format!(
            "{name}: ${cost:.4}, {rounds} rounds, {seconds}s, {:?}, changed: {files}",
            self.end
        )
    }
}
