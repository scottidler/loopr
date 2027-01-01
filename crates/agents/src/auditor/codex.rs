//! Reviewer 2 of the final audit: Codex, which looks at the whole branch in one go.
//!
//! It runs in the jail of a reviewer, with its login in memory and one way out, the
//! proxy. Its own sandbox is off, because it would block a server on localhost. The
//! jail goes on while loopr runs the proofs, so that Codex can repair one in the
//! same conversation. Everything that comes out of the jail goes through [`Login`] before
//! anybody sees it: JSON after it was decoded, and everything else as it is.

mod amendment;
mod events;
mod login;
mod opinion;
mod program;
mod proxy;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use context::{AssembledContext, AuditJob, ContextBuilder};
use domain::{Audit, ReviewerJob, ReviewerOutcome, TokenCount};
use llm::MessageContent;
use serde_json::Value;
use tools::jail::{SecretFile, Session};
use tracing::{debug, info, instrument, warn};

pub(super) use self::amendment::check_with_codex;
use self::events::Event;
use self::login::Login;
pub use self::opinion::ask_codex;
use self::proxy::Proxy;
use super::report::{Report, Reports, finding_schema, read_report};
use super::{AuditDesk, AuditedPlan, AuditorEnd, Permit, Stop, changes_of, end, request};
use crate::proof::{Checkouts, Version, Workshop};

/// The name of this reviewer in the config and in the records.
pub const CODEX: &str = "codex";

/// How often Codex runs before another reviewer takes its place.
const TRIES: u32 = 2;

/// How often the daemon is asked whether Codex may go on.
const PERMIT_EVERY: Duration = Duration::from_secs(2);

/// The jail stops Codex itself, and then says what it used. This is for a jail that
/// hangs.
const GRACE: Duration = Duration::from_secs(10);

/// A login that ends during the last call would waste the try.
const LOGIN_MARGIN: Duration = Duration::from_secs(60);

const CODEX_HOME: &str = "/work/codex-home";
const NET: &str = "/work/net";

const RUN_FIRST: &str = "You report nothing, and you have not run a single command. Look at the plan sentence by \
     sentence first: read the code, and try the most doubtful inputs. Then send the report again.";

/// `$1` is the settings, `$2` the form of the report, `$3` the program. Reads the
/// questions, each as its limit in seconds, the conversation that it belongs to, or
/// nothing for a new one, and the text. `--json` prints one event per line.
const SERVE: &str = r#"
if ! command -v socat > /dev/null; then echo '{"type":"loopr.no-socat"}'; exit; fi
printf '%s' "$1" > "$CODEX_HOME/config.toml"
printf '%s' "$2" > "$CODEX_HOME/schema.json"
socat TCP-LISTEN:3128,bind=127.0.0.1,fork,reuseaddr UNIX-CONNECT:/work/net/proxy.sock > /dev/null 2>&1 < /dev/null &
for ((i = 0; i < 200; i++)); do
    if grep -q ' 0100007F:0C38 [0-9A-F:]* 0A ' /proc/net/tcp; then break; fi
    sleep 0.05
done
while IFS= read -r -d '' limit && IFS= read -r -d '' thread && IFS= read -r -d '' question; do
    where=(-C "$PWD")
    if [ -n "$thread" ]; then where=(resume "$thread"); fi
    printf '%s' "$question" > "$CODEX_HOME/question"
    timeout -k 2 "$limit" "$3" exec "${where[@]}" --json --skip-git-repo-check \
        --dangerously-bypass-approvals-and-sandbox --output-schema "$CODEX_HOME/schema.json" - \
        < "$CODEX_HOME/question" 2>&1
    code=$?
    printf '\n'
    grep -rhF '"total_token_usage"' "$CODEX_HOME/sessions" 2> /dev/null | tail -n 1
    printf '\n{"type":"loopr.ended","exit":%d}\n' "$code"
done
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexConfig {
    /// A path, or a name in `PATH`.
    pub program: PathBuf,
    /// The folder with the login and the settings of the user. It is only read.
    pub home: PathBuf,
    /// For one try.
    pub timeout: Duration,
    /// All that its jail reaches, as `host:port`. The host that refreshes a login must
    /// not be one of them.
    pub allowed_hosts: Vec<String>,
    /// A longer diff is replaced by the list of the files.
    pub diff_byte_cap: usize,
}

impl CodexConfig {
    pub fn new(program: PathBuf, home: PathBuf) -> Self {
        Self {
            program,
            home,
            timeout: Duration::from_secs(1200),
            allowed_hosts: vec!["chatgpt.com:443".to_string()],
            diff_byte_cap: 100_000,
        }
    }
}

pub struct CodexDeps<'a, C, D> {
    pub context: &'a C,
    pub desk: &'a D,
    pub config: CodexConfig,
}

/// Why a run of Codex brought no answer.
enum Fault {
    /// Another try would end in the same way.
    Final(String),
    Once(String),
    Stop(Stop),
}

/// A report that does not count.
struct Unusable {
    why: String,
    /// What Codex is told about it.
    question: String,
}

/// What Codex said last.
struct Answer {
    /// Its text as JSON, without the login. `None` when it is none.
    said: Option<Value>,
    /// How many commands it ran in the whole conversation.
    commands: u32,
}

/// Let Codex look at the whole branch, or at what changed since the round before. `audit` is saved, and has its sentences. When
/// its outcome is `Failed`, somebody else has to look.
#[instrument(name = "auditor.run_codex", level = "info", skip_all, fields(audit_id = %audit.id))]
pub async fn run_codex<C, D>(
    target: &Path,
    plan: &AuditedPlan,
    audit: &mut Audit,
    checkouts: &Checkouts,
    deps: &CodexDeps<'_, C, D>,
) -> AuditorEnd
where
    C: ContextBuilder,
    D: AuditDesk,
{
    let job = audit.job_at_once();
    begin(audit, job);
    let codex = Codex {
        plan,
        checkouts,
        deps,
        job,
    };
    let ended = codex.look(target, audit).await;
    end(audit, deps.desk, CODEX, job, ended).await
}

fn begin(audit: &mut Audit, job: ReviewerJob) {
    let entry = audit.reviewer(CODEX, job);
    entry.outcome = None;
    entry.unpriced_tokens.get_or_insert_default();
}

/// What Codex needs of the user.
struct Needed {
    program: program::Program,
    settings: String,
    login: Login,
}

impl Needed {
    /// For an audit that begins within `wait`. The error is what is missing.
    fn of(config: &CodexConfig, wait: Duration) -> Result<Self, String> {
        let search = std::env::var_os("PATH").unwrap_or_default();
        // The second try can go on in the jail of the first one, with its login.
        let needed = wait + config.timeout * TRIES + LOGIN_MARGIN;
        Ok(Self {
            program: program::find(&config.program, &search)?,
            settings: program::settings(&config.home)?,
            login: Login::read(&config.home, needed, chrono::Utc::now())?,
        })
    }
}

/// Whether Codex is installed and has a login that lasts for an audit which begins within
/// `wait`. Nothing is started. The error is what is missing, and never has a value of the
/// login.
pub fn codex_is_ready(config: &CodexConfig, wait: Duration) -> Result<(), String> {
    Needed::of(config, wait).map(|_| ())
}

/// The part of the user's settings that decides which model Codex asks, and how.
pub fn codex_settings(config: &CodexConfig) -> Result<String, String> {
    program::settings(&config.home)
}

struct Codex<'a, C, D> {
    plan: &'a AuditedPlan,
    checkouts: &'a Checkouts,
    deps: &'a CodexDeps<'a, C, D>,
    job: ReviewerJob,
}

impl<C: ContextBuilder, D: AuditDesk> Codex<'_, C, D> {
    async fn look(&self, target: &Path, audit: &mut Audit) -> Result<ReviewerOutcome, Stop> {
        let changes = changes_of(target, audit, self.job, self.deps.config.diff_byte_cap).await?;
        let builds = self.checkouts.build_commands();
        let time = self.deps.config.timeout;
        let job = AuditJob::BranchAlone { time };
        let assembled = self
            .deps
            .context
            .build_for_auditor(&request(
                self.plan,
                audit,
                self.checkouts,
                &changes,
                &builds,
                self.job,
                job,
            ))
            .map_err(|e| Stop::Failed(format!("the prompt of codex: {e}")))?;
        let first = as_one_question(assembled);
        let schema = program::report_schema(finding_schema(), "findings");

        let mut faults = Vec::new();
        let mut next: Option<(Conversation<'_>, String)> = None;
        for number in 1..=TRIES {
            info!(number, "codex: a try begins");
            self.permitted().await?;
            let begun = Instant::now();
            let (conversation, question) = match next.take() {
                Some((conversation, question)) => (Ok(conversation), question),
                None => (self.begin(audit, &schema), first.clone()),
            };
            let asked = match conversation {
                Ok(mut conversation) => {
                    let asked = conversation.ask(self, audit, &question, time).await;
                    asked.map(|answer| (conversation, answer))
                }
                Err(fault) => Err(fault),
            };
            let why = match asked {
                Ok((conversation, answer)) => match self.read(&answer) {
                    Ok(report) => {
                        self.record(audit, conversation, report, begun).await?;
                        return Ok(ReviewerOutcome::Finished);
                    }
                    Err(Unusable { why, question }) => {
                        // Without a name, the conversation cannot go on.
                        next = conversation.thread.is_some().then_some((conversation, question));
                        why
                    }
                },
                Err(Fault::Once(why)) => why,
                Err(Fault::Final(why)) => {
                    faults.push(why);
                    break;
                }
                Err(Fault::Stop(stop)) => return Err(stop),
            };
            warn!(number, %why, "codex: the try has failed");
            faults.push(why);
        }
        Err(Stop::Failed(faults.join(". Its second try: ")))
    }

    async fn permitted(&self) -> Result<(), Stop> {
        match self.deps.desk.permit().await {
            Permit::Granted => Ok(()),
            Permit::PlanLeft => Err(Stop::PlanLeft),
            Permit::Refused(why) => Err(Stop::Refused(why)),
        }
    }

    /// Start the jail with everything that Codex needs. A missing piece is final.
    /// `schema` is the form of its answer.
    fn begin(&self, audit: &Audit, schema: &str) -> Result<Conversation<'_>, Fault> {
        let config = &self.deps.config;
        let Needed {
            program,
            settings,
            login,
        } = Needed::of(config, Duration::ZERO).map_err(Fault::Final)?;
        let login = Arc::new(login);

        let failed = |e: std::io::Error| Fault::Once(format!("its sandbox could not be started: {e}"));
        let mut workshop = self.checkouts.workshop().map_err(failed)?;
        let net = workshop.place("net").map_err(failed)?;
        let proxy = Proxy::listen(&net, config.allowed_hosts.clone(), Arc::clone(&login)).map_err(failed)?;
        let mut jail = workshop.jail(Version::New).map_err(failed)?;
        jail.show(&program.host, program.inside);
        jail.show(&net, NET);
        jail.in_memory(CODEX_HOME);
        jail.set("CODEX_HOME", CODEX_HOME);
        jail.set("HTTPS_PROXY", "http://127.0.0.1:3128");
        jail.set("NO_PROXY", "127.0.0.1,localhost");
        let secret = SecretFile {
            inside: "/work/codex-home/auth.json",
            content: &login.file,
        };
        let session = jail
            .start(SERVE, &[&settings, schema, program::PROGRAM], secret)
            .map_err(failed)?;
        info!(program = %program.host.display(), settings = settings.lines().next(), "codex: started");
        Ok(Conversation {
            session,
            login,
            thread: None,
            commands: 0,
            job: self.job,
            tokens_before: tokens(audit, self.job),
            _proxy: proxy,
            _workshop: workshop,
        })
    }

    fn read(&self, answer: &Answer) -> Result<Report, Unusable> {
        let unreadable = |wrong: String| Unusable {
            why: format!("its report cannot be read: {wrong}"),
            question: format!("The report cannot be read: {wrong}. Send all of it again."),
        };
        let report = self.parse(answer).map_err(unreadable)?;
        if report.findings.is_empty() && !report.wrong.is_empty() {
            return Err(unreadable(report.wrong.join("; ")));
        }
        if report.is_empty() && answer.commands == 0 {
            return Err(Unusable {
                why: "it reported nothing, without running a command".to_string(),
                question: RUN_FIRST.to_string(),
            });
        }
        Ok(report)
    }

    fn parse(&self, answer: &Answer) -> Result<Report, String> {
        let report = answer.said.as_ref().ok_or("it is not a JSON object")?;
        read_report(report, self.plan.items.len(), &self.plan.intent_items, self.job)
    }

    /// Run the proofs, and give back once what could not be read and what could not tell.
    /// The report is saved before that, whatever becomes of the second one. `begun` is
    /// when the try began.
    async fn record(
        &self,
        audit: &mut Audit,
        mut conversation: Conversation<'_>,
        report: Report,
        begun: Instant,
    ) -> Result<(), Stop> {
        let left = self.deps.config.timeout.saturating_sub(begun.elapsed());
        let mut reports = Reports::of(audit);
        let back = reports.add(audit, report, self.checkouts, CODEX).await;
        self.deps.desk.save(audit).await.map_err(Stop::Refused)?;
        if let Some(question) = back
            && !left.is_zero()
            && conversation.thread.is_some()
        {
            match conversation.ask(self, audit, &question, left).await {
                Ok(answer) => match self.parse(&answer) {
                    Ok(second) => {
                        if !second.wrong.is_empty() {
                            warn!(wrong = ?second.wrong, "codex: findings that cannot be read, also the second time");
                        }
                        reports.add(audit, second, self.checkouts, CODEX).await;
                    }
                    Err(wrong) => warn!(%wrong, "codex: its second report cannot be read; the first one counts"),
                },
                Err(Fault::Stop(stop)) => return Err(stop),
                Err(Fault::Once(why) | Fault::Final(why)) => {
                    warn!(%why, "codex: no second report; the first one counts");
                }
            }
        }
        let findings = reports.take_out(audit);
        audit.branch_was_seen(CODEX, findings, None);
        Ok(())
    }
}

/// Codex takes the rules and the message as one text.
fn as_one_question(assembled: AssembledContext) -> String {
    let mut question = assembled.system_prompt;
    for block in assembled.messages.iter().flat_map(|m| &m.content) {
        if let MessageContent::Text { text } = block {
            question.push_str("\n\n");
            question.push_str(text);
        }
    }
    question
}

fn tokens(audit: &Audit, job: ReviewerJob) -> TokenCount {
    let entry = audit.reviewers.iter().find(|r| r.model == CODEX && r.job == job);
    entry.and_then(|r| r.unpriced_tokens).unwrap_or_default()
}

/// One jail with Codex in it. Dropping it ends every process in there.
struct Conversation<'a> {
    // First, so that the jail is gone before its folders.
    session: Session,
    login: Arc<Login>,
    /// Its name, once Codex has said it.
    thread: Option<String>,
    commands: u32,
    job: ReviewerJob,
    /// What earlier conversations used. Codex counts per conversation.
    tokens_before: TokenCount,
    _proxy: Proxy,
    _workshop: Workshop<'a>,
}

impl Conversation<'_> {
    /// One run of Codex, for at most `limit`.
    async fn ask<C: ContextBuilder, D: AuditDesk>(
        &mut self,
        codex: &Codex<'_, C, D>,
        audit: &mut Audit,
        question: &str,
        limit: Duration,
    ) -> Result<Answer, Fault> {
        let begun = Instant::now();
        let seconds = limit.as_secs_f64().to_string();
        let mut last = String::new();
        let (mut failure, mut noise) = (None, String::new());
        let thread = self.thread.clone().unwrap_or_default();
        let sent = tokio::time::timeout(limit + GRACE, self.session.ask(&[&seconds, &thread, question])).await;
        if let Ok(Err(e)) = sent {
            debug!(error = %e, "codex: the question did not get through");
        }
        let exit = loop {
            let left = (limit + GRACE).saturating_sub(begun.elapsed());
            if left.is_zero() {
                return Err(too_slow(limit));
            }
            let Ok(line) = tokio::time::timeout(left.min(PERMIT_EVERY), self.session.line()).await else {
                codex.permitted().await.map_err(Fault::Stop)?;
                continue;
            };
            let line = match line {
                Ok(Some(line)) => line,
                Ok(None) => return Err(Fault::Once(format!("its sandbox has ended: {noise}"))),
                Err(e) => return Err(Fault::Once(format!("its output cannot be read: {e}"))),
            };
            match events::read(&line, &self.login) {
                Event::Began(thread) => self.thread = Some(thread),
                Event::Ran { command, exit } => {
                    debug!(%command, ?exit, "codex: ran a command");
                    self.commands += 1;
                }
                Event::Said(text) => last = text,
                Event::Failed(why) => failure = Some(why),
                Event::Used(tokens) => {
                    let before = self.tokens_before;
                    audit.reviewer(CODEX, self.job).unpriced_tokens = Some(TokenCount {
                        input: before.input + tokens.input,
                        cached_input: before.cached_input + tokens.cached_input,
                        output: before.output + tokens.output,
                    });
                }
                Event::NoSocat => {
                    return Err(Fault::Final(
                        "its sandbox needs the program `socat`, which is not installed".to_string(),
                    ));
                }
                Event::Ended(exit) => break exit,
                Event::Other => {}
                Event::Noise(text) => noise = text,
            }
        };
        info!(exit, commands = self.commands, seconds = begun.elapsed().as_secs(), tokens = ?tokens(audit, self.job), "codex: ended");
        let saved = codex.deps.desk.save(audit).await;
        saved.map_err(|why| Fault::Stop(Stop::Refused(why)))?;
        if matches!(exit, 124 | 137) && begun.elapsed() >= limit {
            return Err(too_slow(limit));
        }
        match failure {
            None if exit == 0 => Ok(Answer {
                said: self.login.decode(&last),
                commands: self.commands,
            }),
            failure => Err(Fault::Once(format!(
                "it ended with exit {exit}: {}",
                failure.unwrap_or(noise)
            ))),
        }
    }
}

fn too_slow(limit: Duration) -> Fault {
    Fault::Final(format!(
        "it was not done after {} seconds, its time limit",
        limit.as_secs()
    ))
}

/// `$CODEX_HOME`, or `~/.codex`, as Codex itself does it.
pub fn default_home() -> Option<PathBuf> {
    let set: Option<OsString> = std::env::var_os("CODEX_HOME").filter(|home| !home.is_empty());
    set.map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".codex")))
}

#[cfg(test)]
mod tests;
