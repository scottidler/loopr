//! `loopr logs trace`, run as the binary on the trace of a daemon whose model
//! is a mock HTTP server behind `AnthropicClient`, the client that writes the
//! `call` lines.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use assert_cmd::Command;
use ipc::MethodName;
use llm::{AnthropicClient, LlmConfig};
use loopr::transport::{ClientTimeouts, IpcClient};
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use common::harness::spawn_test_daemon_with_config;
use common::{init_git_repo, test_trace_path};

/// `content` is the list of blocks.
fn reply(content: Value, stop_reason: &str, input: u32, output: u32) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "model": "claude-sonnet-5-6",
        "content": content,
        "stop_reason": stop_reason,
        "usage": { "input_tokens": input, "output_tokens": output },
    }))
}

fn say(answer: Value, input: u32, output: u32) -> ResponseTemplate {
    reply(
        json!([{ "type": "text", "text": answer.to_string() }]),
        "end_turn",
        input,
        output,
    )
}

/// What the model says, by the role that asks and by how far it got.
fn scripted(request: &Request) -> ResponseTemplate {
    let body: Value = request.body_json().unwrap();
    let system = body["system"].to_string();
    let tool =
        |id: &str, name: &str, input: Value| json!({ "type": "tool_use", "id": id, "name": name, "input": input });
    if system.contains("You are a software architect decomposing") {
        let work = json!({ "children": [{
            "title": "Add VERSION.md",
            "content": "Create VERSION.md.",
            "dependencies": [],
            "acceptance_criteria": ["VERSION.md exists"],
            "files": ["VERSION.md"],
        }]});
        let call = tool("tu_0", "submit_decomposition", work);
        return reply(json!([call]), "tool_use", 100, 1);
    }
    if system.contains("You are a Reviewer agent") {
        let verdict = json!({ "kind": "accept", "summary": "ok",
                              "evidence": [{ "criterion": 1, "sources": [{ "run": 1 }] }] });
        return say(verdict, 400, 4);
    }
    if system.contains("You are an Implementer agent") {
        // Two messages per round, on top of the first one.
        return match body["messages"].as_array().unwrap().len() {
            1 => {
                let tools = json!([
                    tool("tu_1", "write", json!({ "path": "VERSION.md", "content": "v1\n" })),
                    tool("tu_2", "bash", json!({ "command": "test -f VERSION.md" })),
                ]);
                reply(tools, "tool_use", 200, 2)
            }
            3 => {
                let tools = json!([
                    tool("tu_3", "read", json!({ "path": "VERSION.md" })),
                    tool("tu_4", "glob", json!({ "pattern": "*.md" })),
                ]);
                reply(tools, "tool_use", 300, 3)
            }
            5 => {
                let tools = json!([tool("tu_5", "propose_bundle", json!({ "claims": ["added it"] }))]);
                reply(tools, "tool_use", 350, 5)
            }
            other => panic!("a call with {other} messages"),
        };
    }
    say(json!([{ "action": "done", "summary": "waiting" }]), 1, 1)
}

/// A `loopr` command that keeps its data under `data`.
fn loopr(data: &Path, target: &Path) -> Command {
    let mut command = Command::cargo_bin("loopr").unwrap();
    command
        .env("XDG_DATA_HOME", data)
        .env("XDG_CONFIG_HOME", data.join("config"))
        .env_remove("LOOPR_TARGET")
        .env_remove("LOOPR_LOG_LEVEL")
        .arg("-C")
        .arg(target);
    command
}

/// The slug as the command computes it: of the path with its symlinks resolved.
fn slug(target: &Path) -> String {
    telemetry::target_slug(&target.canonicalize().unwrap()).unwrap()
}

/// Put `trace` where the daemon of the run `process` would have written it.
fn install_trace(data: &Path, target: &Path, process: &str, trace: &[u8]) {
    let dir = data
        .join("loopr/sessions/20260101-000000/targets")
        .join(slug(target))
        .join("runs")
        .join(process);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(telemetry::TRACE_FILENAME), trace).unwrap();
}

fn stdout_of(command: &mut Command) -> String {
    let out = command.assert().success().get_output().stdout.clone();
    String::from_utf8(out).unwrap()
}

/// Run one Plan to its review, and return the trace of the daemon.
async fn trace_of_a_plan() -> (Vec<u8>, String) {
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(scripted).mount(&server).await;
    let config = LlmConfig {
        api_base_url: server.uri(),
        ..LlmConfig::default()
    };
    let llm = AnthropicClient::new(config, "sk-ant-test-key".to_string()).unwrap();
    let daemon = spawn_test_daemon_with_config(llm, |config| {
        config.agents.director.poll_interval_secs = 1;
        config.agents.director.idle_interval_secs = 1;
        config.agents.reviewer.check_commands = vec!["test -f VERSION.md".to_string()];
    })
    .await
    .unwrap();
    let target = daemon.target().to_path_buf();
    let mut client = IpcClient::connect(daemon.handle().socket_path(), ClientTimeouts::default())
        .await
        .unwrap();
    client.handshake(None).await.unwrap();
    client
        .request(MethodName::PlanCreate, json!({ "goal": "Add VERSION.md" }))
        .await
        .unwrap();
    drop(client);

    let deadline = Instant::now() + Duration::from_secs(30);
    let reviewed = loop {
        let trace = std::fs::read(test_trace_path(&target)).unwrap_or_default();
        let text = String::from_utf8_lossy(&trace).into_owned();
        let done = text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .any(|l| l["kind"] == "stage" && l["data"]["stage"] == "review" && l["data"]["event"] == "output");
        if done {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let target_name = target.display().to_string();
    let trace = std::fs::read(test_trace_path(&target)).unwrap();
    daemon.shutdown().await.unwrap();
    assert!(reviewed, "no review: {}", String::from_utf8_lossy(&trace));
    (trace, target_name)
}

/// The timeline without what differs from run to run: the times, the ids and
/// the commits. The Director is left out, because how often it polls depends
/// on the clock.
fn steady(timeline: &str) -> String {
    let mut ids: Vec<String> = Vec::new();
    let mut out = String::new();
    for line in timeline.lines().skip(1) {
        let under = line.starts_with(' ');
        let line = if under { line } else { line.split_once("  ").unwrap().1 };
        if line.starts_with("director") {
            continue;
        }
        let words: Vec<String> = line
            .split(' ')
            .map(|word| {
                let bare = word.trim_matches(|c: char| "(),".contains(c));
                let id = ["wk-", "bd-", "loopr/wk-"].iter().any(|p| bare.starts_with(p));
                let sha = bare.len() == 8 && bare.chars().all(|c| c.is_ascii_hexdigit());
                let took = bare.strip_suffix('s').is_some_and(|n| n.parse::<f64>().is_ok());
                if id {
                    if !ids.iter().any(|i| i == bare) {
                        ids.push(bare.to_string());
                    }
                    let kind = bare.split('-').next().unwrap();
                    word.replace(bare, &format!("<{kind}>"))
                } else if sha {
                    word.replace(bare, "<sha>")
                } else if took {
                    word.replace(bare, "_s")
                } else {
                    word.to_string()
                }
            })
            .collect();
        out.push_str(words.join(" ").trim_end());
        out.push('\n');
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_command_shows_exactly_the_calls_tools_and_files_of_the_script() {
    let (trace, target) = trace_of_a_plan().await;
    let target = Path::new(&target);
    let data = TempDir::new().unwrap();
    // The target of the daemon is gone; the command needs one at its path.
    std::fs::create_dir_all(target).unwrap();
    init_git_repo(target);
    install_trace(data.path(), target, "pc-run01", &trace);

    let shown = stdout_of(loopr(data.path(), target).args(["-o", "text", "logs", "trace"]));
    let piped = stdout_of(loopr(data.path(), target).args(["logs", "trace"]));
    let yaml = stdout_of(loopr(data.path(), target).args(["-o", "yaml", "logs", "trace"]));
    std::fs::remove_dir_all(target).unwrap();

    let events: String = steady(&shown)
        .lines()
        .map(|line| {
            // The columns are padded to the width of the ids.
            if line.starts_with(' ') {
                format!("{line}\n")
            } else {
                format!("{}\n", line.split_whitespace().collect::<Vec<_>>().join(" "))
            }
        })
        .collect();
    assert_eq!(events, EXPECTED, "{shown}");
    assert_eq!(piped.as_bytes(), trace.as_slice(), "a pipe gets the lines unchanged");
    let from_yaml: Vec<Value> = yaml
        .split("---\n")
        .skip(1)
        .map(|d| serde_yaml::from_str(d).unwrap())
        .collect();
    let from_json: Vec<Value> = piped.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(from_yaml, from_json);
}

const EXPECTED: &str = "\
decomposer - - - stage decompose started
decomposer - - t1 call claude-sonnet-5-6: ok, tool_use (in 100 out 1 tokens, _s)
decomposer - - t1 stage decompose ok: 1 Works (_s)
implementer <wk> a1 - stage implement started
implementer <wk> a1 t1 call claude-sonnet-5-6: ok, tool_use (in 200 out 2 tokens, _s)
implementer <wk> a1 t1 tool write VERSION.md: ok (_s)
implementer <wk> a1 t1 tool bash test -f VERSION.md: ok (_s)
implementer <wk> a1 t1 turn ended
          created: VERSION.md
implementer <wk> a1 t2 call claude-sonnet-5-6: ok, tool_use (in 300 out 3 tokens, _s)
implementer <wk> a1 t2 tool read VERSION.md: ok (_s)
implementer <wk> a1 t2 tool glob *.md: ok (_s)
implementer <wk> a1 t2 turn ended
          read: VERSION.md
          matched: VERSION.md
implementer <wk> a1 t3 call claude-sonnet-5-6: ok, tool_use (in 350 out 5 tokens, _s)
implementer <wk> a1 t3 tool propose_bundle: Bundle created (_s)
implementer <wk> a1 t3 turn ended, no files
implementer <wk> a1 t3 stage implement ok: Bundle <bd> (_s)
implementer <wk> a1 t3 attempt ended with a Bundle
          read: VERSION.md
          matched: VERSION.md
          created: VERSION.md
          branch: <loopr/wk>, base <sha>, head <sha>
reviewer <wk> a1 - stage review started
reviewer <wk> a1 t1 check `test -f VERSION.md`: ok (_s)
reviewer <wk> a1 t1 call claude-sonnet-5-6: ok, end_turn (in 400 out 4 tokens, _s)
reviewer <wk> a1 t1 stage review ok: accept (_s)
";

#[test]
fn newest_run_with_a_trace_is_shown_and_can_be_chosen_and_filtered() {
    let target = TempDir::new().unwrap();
    init_git_repo(target.path());
    let data = TempDir::new().unwrap();
    let line = |work: &str, kind: &str| {
        format!("{{\"ts\":1,\"kind\":\"{kind}\",\"work\":\"{work}\",\"data\":{{\"count\":1}}}}\n")
    };
    install_trace(
        data.path(),
        target.path(),
        "pc-first",
        line("wk-old", "call").as_bytes(),
    );
    std::thread::sleep(Duration::from_millis(20));
    let second = format!("{}half a line\n{}", line("wk-a", "lost"), line("wk-b", "other"));
    install_trace(data.path(), target.path(), "pc-second", second.as_bytes());

    let out = loopr(data.path(), target.path())
        .args(["logs", "trace"])
        .assert()
        .success()
        .get_output()
        .clone();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(stdout, format!("{}{}", line("wk-a", "lost"), line("wk-b", "other")));
    assert!(stderr.contains("line 2 is broken"), "{stderr}");

    let first = stdout_of(loopr(data.path(), target.path()).args(["logs", "trace", "--run", "pc-first"]));
    assert_eq!(first, line("wk-old", "call"));

    let filtered = stdout_of(loopr(data.path(), target.path()).args(["logs", "trace", "--work", "wk-b"]));
    assert_eq!(filtered, format!("{}{}", line("wk-a", "lost"), line("wk-b", "other")));
    let none = stdout_of(
        loopr(data.path(), target.path())
            .args(["-o", "text", "logs", "trace", "--run", "pc-first", "--work", "wk-none"]),
    );
    assert!(none.ends_with("no lines for Work wk-none\n"), "{none}");
}

/// `summary.md` of a Work prints this command for each failed attempt.
#[test]
fn one_attempt_of_a_work_can_be_shown() {
    let target = TempDir::new().unwrap();
    init_git_repo(target.path());
    let data = TempDir::new().unwrap();
    let line = |work: &str, attempt: u32| {
        format!("{{\"ts\":1,\"kind\":\"tool\",\"work\":\"{work}\",\"attempt\":{attempt},\"data\":{{}}}}\n")
    };
    let trace = [line("wk-a", 1), line("wk-a", 2), line("wk-b", 2)].concat();
    install_trace(data.path(), target.path(), "pc-both", trace.as_bytes());

    let shown = |args: &[&str]| stdout_of(loopr(data.path(), target.path()).args(["logs", "trace"]).args(args));
    assert_eq!(shown(&["--work", "wk-a", "--attempt", "2"]), line("wk-a", 2));
    let none = shown(&["-o", "text", "--work", "wk-a", "--attempt", "3"]);
    assert!(none.ends_with("no lines for attempt 3 of Work wk-a\n"), "{none}");
    // The number says nothing without its Work.
    let mut alone = loopr(data.path(), target.path());
    alone.args(["logs", "trace", "--attempt", "2"]).assert().failure();
}

#[test]
fn missing_trace_is_an_error_that_names_the_directory() {
    let target = TempDir::new().unwrap();
    init_git_repo(target.path());
    let data = TempDir::new().unwrap();
    let out = loopr(data.path(), target.path())
        .args(["logs", "trace"])
        .assert()
        .failure()
        .get_output()
        .clone();
    let stderr = String::from_utf8(out.stderr).unwrap();
    let searched = format!(
        "{}/loopr/sessions/*/targets/{}/runs",
        data.path().display(),
        slug(target.path())
    );
    assert!(stderr.contains(&searched), "{stderr}");
}
