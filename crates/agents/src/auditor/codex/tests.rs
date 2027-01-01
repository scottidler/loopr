//! Codex with a stand-in for its program, in the real jail. The stand-in is a bash
//! script that prints what `codex exec --json` prints, or something else. The login is
//! invented: no test reads the one of the user.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use context::InlineContextBuilder;
use domain::SentenceKind::{Decision, Rule};
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::auditor::opinion::tests::{answer, missing};
use crate::auditor::tests::{BROKEN, Desk, PROOF, Room, finding};
use crate::proof::tests::{dropped_while_running, runs, soon};

/// Write a login that ends in `seconds` into `folder`, and read it from there.
pub(super) fn invented_login(folder: &Path, seconds: i64) -> Arc<Login> {
    let token = |name: &str| {
        let claims = json!({ "exp": chrono::Utc::now().timestamp() + seconds }).to_string();
        let parts = [r#"{"alg":"none"}"#, &claims, &format!("signature of {name}")];
        parts.map(|part| URL_SAFE_NO_PAD.encode(part)).join(".")
    };
    let login = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": token("id"),
            "access_token": token("access"),
            "refresh_token": "an-invented-refresh-token",
            "account_id": "an-invented-account",
        },
    });
    std::fs::write(folder.join("auth.json"), login.to_string()).unwrap();
    Arc::new(Login::read(folder, Duration::ZERO, chrono::Utc::now()).ok().unwrap())
}

/// What every stand-in begins with. `$question` is what it was asked, and `$thread` the
/// conversation that it goes on with.
const PRELUDE: &str = r#"#!/bin/bash
question=$(cat)
thread=
if [ "$2" = resume ]; then thread=$3; fi
began() { echo '{"type":"thread.started","thread_id":"t1"}'; }
ran() { echo '{"type":"item.completed","item":{"type":"command_execution","command":"ls","exit_code":0}}'; }
say() { printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n' "$1"; }
used() { echo "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":$1,\"cached_input_tokens\":1,\"output_tokens\":2}}"; }
# One finding, with $1 as the defect and $2 as the script.
found() {
    local q='\"'
    say "{${q}findings${q}:[{${q}sentence${q}:1,${q}defect${q}:${q}$1${q},${q}start_command${q}:${q}true${q},${q}script${q}:${q}$2${q}}]}"
}
"#;

/// A bash command with which the stand-in says `answer` last.
pub(super) fn say(answer: &Value) -> String {
    let text = json!(answer.to_string()).to_string();
    format!("printf -v text '%s' '{}'; say \"$text\"\n", &text[1..text.len() - 1])
}

/// The same with a report of `findings`.
fn say_found(findings: &Value) -> String {
    say(&json!({ "findings": findings }))
}

fn report(findings: Value) -> String {
    format!("began; ran; {}used 5", say_found(&findings))
}

pub(super) struct Stage {
    pub(super) room: Room,
    /// The folder of Codex on the host, with its login.
    pub(super) home: TempDir,
    pub(super) config: CodexConfig,
}

impl Stage {
    /// `@HOST@` in the stand-in becomes the path of its folder on the host.
    pub(super) async fn new(stand_in: &str) -> Option<Self> {
        let room = Room::new(&[Rule, Decision]).await?;
        let home = TempDir::new().unwrap();
        let stand_in = stand_in.replace("@HOST@", home.path().to_str().unwrap());
        invented_login(home.path(), 9999);
        let program = home.path().join("codex");
        std::fs::write(&program, format!("{PRELUDE}{stand_in}")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = CodexConfig {
            timeout: Duration::from_secs(60),
            allowed_hosts: Vec::new(),
            ..CodexConfig::new(program, home.path().to_path_buf())
        };
        Some(Self { room, home, config })
    }

    async fn run_with(&mut self, desk: &Desk) -> AuditorEnd {
        let deps = CodexDeps {
            context: &InlineContextBuilder::new(),
            desk,
            config: self.config.clone(),
        };
        let Room {
            target,
            checkouts,
            audit,
            ..
        } = &mut self.room;
        run_codex(target.path(), &Room::plan(), audit, checkouts, &deps).await
    }

    async fn run(&mut self) -> ReviewerOutcome {
        assert_eq!(self.run_with(&Desk::new([])).await, AuditorEnd::Ended);
        self.room.audit.reviewers[0].outcome.clone().unwrap()
    }

    /// Why it failed.
    async fn fails(&mut self) -> String {
        let ReviewerOutcome::Failed(why) = self.run().await else {
            panic!("it finished: {:?}", self.room.audit)
        };
        assert!(self.room.looks(0).is_empty() && self.room.audit.findings.is_empty());
        why
    }

    fn login(&self) -> String {
        std::fs::read_to_string(self.home.path().join("auth.json")).unwrap()
    }

    fn input_tokens(&self) -> u64 {
        self.room.audit.reviewers[0].unpriced_tokens.unwrap().input
    }

    fn defects(&self) -> Vec<&str> {
        self.room.audit.findings.iter().map(|f| f.defect.as_str()).collect()
    }
}

/// The next client, or none within the time that a test may take.
fn accept(server: &std::net::TcpListener) -> std::net::TcpStream {
    server.set_nonblocking(true).unwrap();
    let begun = Instant::now();
    loop {
        match server.accept() {
            Ok((client, _)) => {
                client.set_nonblocking(false).unwrap();
                client.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                return client;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("{e}"),
        }
        assert!(begun.elapsed() < Duration::from_secs(30), "nobody came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// ---------- What it finds ----------

#[tokio::test]
async fn a_report_of_codex_counts_for_every_sentence() {
    let stand_in = format!(
        r#"[ "$1" = exec ] && [ -z "$thread" ] || exit 9
        [[ $question == *"You audit the whole plan"*"- [1] sentence 1"*"+text"* ]] || exit 8
        say 'first some words'; echo 'socat[1] E read(6): Connection reset'
        [ -e feature ] && [ ! -e ../other/feature ] && [ -e ../other/program ] || exit 7
        {}"#,
        report(json!([finding(PROOF)]))
    );
    let Some(mut stage) = Stage::new(&stand_in).await else {
        return;
    };
    assert_eq!(stage.run().await, ReviewerOutcome::Finished);
    let audit = &stage.room.audit;
    assert_eq!(audit.reviewers.len(), 1);
    assert_eq!(
        (audit.reviewers[0].model.as_str(), audit.reviewers[0].job),
        ("codex", ReviewerJob::Branch)
    );
    assert_eq!((stage.room.looks(0), stage.room.looks(1)), (vec![None], vec![None]));
    assert_eq!(stage.room.verdicts(), [BROKEN]);
    assert_eq!(audit.findings[0].found_by.as_deref(), Some("codex"));
    // It is not priced, and the record says how much it was.
    assert_eq!(audit.spent_micros(), 0);
    let tokens = audit.reviewers[0].unpriced_tokens.unwrap();
    assert_eq!((tokens.input, tokens.cached_input, tokens.output), (5, 1, 2));
}

#[tokio::test]
async fn a_proof_that_could_not_tell_goes_back_to_the_same_conversation() {
    let undecided = finding("echo no input; exit 7");
    let mut nameless = finding("exit 10");
    nameless["defect"] = json!("");
    let second = |answer: &str| {
        format!(
            r#"if [ -z "$thread" ]; then touch /work/codex-home/mine; {}; exit; fi
            [ "$thread" = t1 ] && [ -e /work/codex-home/mine ] || exit 9
            [[ $question == *"finding 2 has an empty"*"You get one more try"*"Finding 2,"*"no input"* ]] || exit 8
            {answer}"#,
            report(json!([finding(PROOF), nameless, undecided]))
        )
    };
    let mut better = finding("exit 10");
    better["repairs"] = json!(2);
    let repaired = format!("{}used 9", say_found(&json!([better])));
    let left_out = say_found(&json!([]));
    for (answer, last) in [
        (repaired.as_str(), "shown by exit 10"),
        // The first report counts, whatever becomes of the second one.
        (left_out.as_str(), "shown by echo no input; exit 7"),
        ("say 'no report'", "shown by echo no input; exit 7"),
        ("exit 3", "shown by echo no input; exit 7"),
    ] {
        let Some(mut stage) = Stage::new(&second(answer)).await else {
            return;
        };
        assert_eq!(stage.run().await, ReviewerOutcome::Finished);
        let expected = ["shown by test ! -e feature || exit 10", last];
        assert_eq!(stage.defects(), expected, "{answer}");
        assert_eq!(stage.room.looks(0), [None]);
        // The second number has the first one in it.
        let tokens = if answer == repaired { 9 } else { 5 };
        assert_eq!(stage.input_tokens(), tokens);
    }
}

/// The daemon ends while Codex repairs a proof.
#[tokio::test]
async fn what_codex_has_proven_is_saved_before_it_is_asked_again() {
    let stand_in = format!(
        r#"if [ -n "$thread" ]; then sleep 60; fi
        {}"#,
        report(json!([finding(PROOF), finding("exit 7")]))
    );
    let Some(mut stage) = Stage::new(&stand_in).await else {
        return;
    };
    // For the first question, and while it waits for the second answer.
    let desk = Desk::new([Permit::Granted, Permit::PlanLeft]);
    assert_eq!(stage.run_with(&desk).await, AuditorEnd::PlanLeft);
    assert_eq!(
        stage.defects(),
        ["shown by test ! -e feature || exit 10", "shown by exit 7"]
    );
    assert_eq!(desk.last_findings(), 2);
}

// ---------- What fails ----------

/// Asked before a paid test, and by no audit.
#[tokio::test]
async fn what_is_missing_is_known_without_a_start() {
    let Some(stage) = Stage::new("touch @HOST@/started").await else {
        return;
    };
    assert_eq!(codex_is_ready(&stage.config, Duration::ZERO), Ok(()));
    let long = CodexConfig {
        timeout: Duration::from_secs(9999),
        ..stage.config.clone()
    };
    let why = codex_is_ready(&long, Duration::ZERO).unwrap_err();
    assert!(why.contains("more minutes"), "{why}");
    let why = codex_is_ready(&stage.config, Duration::from_secs(9999)).unwrap_err();
    assert!(why.contains("more minutes"), "{why}");
    let gone = CodexConfig {
        program: stage.home.path().join("nothing"),
        ..stage.config.clone()
    };
    assert!(
        codex_is_ready(&gone, Duration::ZERO)
            .unwrap_err()
            .contains("not installed")
    );
    assert!(!stage.home.path().join("started").exists());
}

#[tokio::test]
async fn a_failure_gets_a_second_try_and_no_third() {
    let Some(mut stage) = Stage::new("began; used 5; echo 'no such model' >&2; exit 3").await else {
        return;
    };
    assert_eq!(
        stage.fails().await,
        "it ended with exit 3: no such model. Its second try: it ended with exit 3: no such model"
    );
    assert_eq!(stage.input_tokens(), 10, "both tries count");

    // The API can fail while the program ends with 0.
    let failed = r#"began; echo '{"type":"turn.failed","error":{"message":"usage limit reached"}}'"#;
    let Some(mut stage) = Stage::new(failed).await else {
        return;
    };
    assert!(stage.fails().await.contains("usage limit reached"));
}

/// Each try has a new jail, so the stand-in asks a server on the host which one it is.
#[tokio::test]
async fn a_second_try_can_finish() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap().to_string();
    let serving = std::thread::spawn(move || {
        use std::io::Write;
        for number in [1, 2] {
            let mut client = accept(&server);
            writeln!(client, "try {number}").unwrap();
        }
    });
    let stand_in = format!(
        r#"exec 3<> /dev/tcp/127.0.0.1/3128
        printf 'CONNECT {address} HTTP/1.1\r\n\r\n' >&3
        if [ "$(timeout 10 grep -ao -m 1 'try [0-9]' <&3)" = 'try 1' ]; then exit 3; fi
        {}"#,
        report(json!([]))
    );
    let Some(mut stage) = Stage::new(&stand_in).await else {
        return;
    };
    stage.config.allowed_hosts = vec![address];
    assert_eq!(stage.run().await, ReviewerOutcome::Finished);
    serving.join().unwrap();
}

#[tokio::test]
async fn a_report_that_cannot_be_read_is_asked_for_once_more() {
    let good = report(json!([finding(PROOF)]));
    for (first, told) in [
        ("say 'Everything is fine.'", "it is not a JSON object"),
        (r#"say '{\"findings\":[{\"sentence\":1}]}'"#, "finding 1 does not fit"),
        (r#"say '{\"findings\":['"#, "it is not a JSON object"),
        // It says nothing at all.
        ("true", "it is not a JSON object"),
    ] {
        let stand_in = format!(
            r#"if [ -z "$thread" ]; then began; ran; {first}; exit; fi
            [[ $question == *"The report cannot be read: {told}"* ]] || exit 8
            {good}"#
        );
        let Some(mut stage) = Stage::new(&stand_in).await else {
            return;
        };
        assert_eq!(stage.run().await, ReviewerOutcome::Finished, "{first}");
        assert_eq!(stage.room.verdicts(), [BROKEN]);

        // It has looked before the first one.
        let empty = format!(
            r#"began; if [ -z "$thread" ]; then ran; {first}; else {}; fi"#,
            say_found(&json!([])).trim()
        );
        let Some(mut stage) = Stage::new(&empty).await else {
            return;
        };
        assert_eq!(stage.run().await, ReviewerOutcome::Finished, "{first}");

        let Some(mut stage) = Stage::new(&format!("began; ran; {first}")).await else {
            return;
        };
        let why = stage.fails().await;
        assert_eq!(why.matches(told).count(), 2, "{why}");
    }
}

/// Nobody knows whether it has looked.
#[tokio::test]
async fn an_empty_report_without_a_command_is_no_look() {
    let empty = say_found(&json!([]));
    let Some(mut stage) = Stage::new(&format!("began; {empty}")).await else {
        return;
    };
    let nothing = "it reported nothing, without running a command";
    assert_eq!(stage.fails().await, format!("{nothing}. Its second try: {nothing}"));

    let looks_then =
        format!(r#"began; if [[ $question == *"you have not run a single command"* ]]; then ran; fi; {empty}"#);
    let Some(mut stage) = Stage::new(&looks_then).await else {
        return;
    };
    assert_eq!(stage.run().await, ReviewerOutcome::Finished);
}

#[tokio::test]
async fn what_is_missing_gets_no_second_try() {
    let Some(mut stage) = Stage::new(&report(json!([]))).await else {
        return;
    };
    let good = stage.config.clone();
    stage.config.program = PathBuf::from("no-such-codex");
    assert_eq!(
        stage.fails().await,
        "codex is not installed: there is no program `no-such-codex`"
    );

    stage.config = good.clone();
    // Enough for one try and not for two.
    stage.config.timeout = Duration::from_secs(6000);
    let why = stage.fails().await;
    assert!(
        why.contains("166 more minutes, and an audit can need it for 201"),
        "{why}"
    );
    assert!(
        !why.contains("second try") && why.contains("Run `codex login`"),
        "{why}"
    );

    std::fs::remove_file(stage.home.path().join("auth.json")).unwrap();
    stage.config = good;
    assert!(stage.fails().await.contains("the login of codex"));
}

// ---------- Its limits ----------

/// Its children have left its process group, and one of them ignores the signals.
fn stubborn(seconds: &str) -> String {
    format!(
        "began; (trap '' TERM HUP; exec setsid sleep {seconds}) & setsid sleep {seconds} & \
         used 7; wait; sleep 60"
    )
}

fn sleeper() -> (String, String) {
    let seconds = format!("60.{}", uuid::Uuid::now_v7().as_u128() % 1_000_000_007);
    let marker = format!("sleep\0{seconds}");
    (seconds, marker)
}

#[tokio::test]
async fn at_its_time_limit_all_its_processes_end_and_there_is_no_second_try() {
    let (seconds, marker) = sleeper();
    let Some(mut stage) = Stage::new(&stubborn(&seconds)).await else {
        return;
    };
    stage.config.timeout = Duration::from_secs(3);
    let begun = Instant::now();
    let (why, started) = tokio::join!(stage.fails(), soon(|| runs(&marker)));
    assert!(started, "it did not start");
    assert_eq!(why, "it was not done after 3 seconds, its time limit");
    assert!(begun.elapsed() < Duration::from_secs(30));
    assert!(soon(|| !runs(&marker)).await, "its processes are still running");
    assert_eq!(stage.input_tokens(), 7);
}

#[tokio::test]
async fn a_dropped_codex_ends_its_processes_and_its_folder_goes() {
    let (seconds, marker) = sleeper();
    let Some(mut stage) = Stage::new(&stubborn(&seconds)).await else {
        return;
    };
    dropped_while_running(&marker, stage.run()).await;
    assert!(soon(|| !runs(&marker)).await, "its processes are still running");
    let Room { target, checkouts, .. } = stage.room;
    drop(checkouts);
    assert!(soon(|| target.folders() == 0).await, "its folder is still there");
}

#[tokio::test]
async fn it_ends_when_the_plan_has_left_its_audit() {
    let (seconds, marker) = sleeper();
    let Some(mut stage) = Stage::new(&stubborn(&seconds)).await else {
        return;
    };
    let desk = Desk::new([Permit::Granted, Permit::Granted, Permit::PlanLeft]);
    let ending = tokio::time::timeout(Duration::from_secs(30), stage.run_with(&desk));
    assert_eq!(ending.await.unwrap(), AuditorEnd::PlanLeft);
    assert!(soon(|| !runs(&marker)).await, "its processes are still running");
    assert_eq!(stage.room.audit.reviewers[0].outcome, None, "it goes on later");
}

// ---------- What it can reach ----------

/// Runs `script` in the jail of Codex, and returns what it prints.
async fn printed(script: &str, change: impl FnOnce(&mut Stage)) -> Option<(Stage, String)> {
    let stand_in = format!("began; ran\nseen=$({{ {script}\n}} 2>&1 | base64 -w 0)\nfound \"$seen\" 'exit 10'");
    let mut stage = Stage::new(&stand_in).await?;
    change(&mut stage);
    assert_eq!(stage.run().await, ReviewerOutcome::Finished);
    let seen = STANDARD.decode(stage.defects()[0]).unwrap();
    Some((stage, String::from_utf8(seen).unwrap()))
}

#[tokio::test]
async fn it_sees_no_variable_with_a_secret() {
    // The names of its variables, and the arguments of all processes in the jail.
    let Some((_, seen)) = printed("compgen -e; echo ---; ps -A -ww -o args", |_| {}).await else {
        return;
    };
    let (names, arguments) = seen.split_once("---\n").unwrap();
    let allowed = [
        "PATH",
        "HOME",
        "TMPDIR",
        "LANG",
        "CARGO_HOME",
        "UV_CACHE_DIR",
        "UV_LINK_MODE",
        "HEAD_BYTES",
        "TAIL_BYTES",
        "RUSTUP_HOME",
        "UV_PYTHON_INSTALL_DIR",
        "CARGO_NET_OFFLINE",
        "UV_OFFLINE",
        "UV_NO_SYNC",
        "CODEX_HOME",
        "HTTPS_PROXY",
        "NO_PROXY",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
    ];
    let foreign: Vec<_> = names.lines().filter(|name| !allowed.contains(name)).collect();
    assert!(foreign.is_empty(), "{foreign:?}");
    assert!(names.contains("CODEX_HOME"));
    // Every part of a token begins with it, or is in the login of the tests.
    assert!(arguments.contains("socat") && !arguments.contains("eyJ") && !arguments.contains("invented"));
}

#[tokio::test]
async fn it_sees_nothing_of_the_home_folder_but_its_own_folder() {
    let home = std::env::home_dir().unwrap();
    let script = format!(
        r#"find '{0}' -mindepth 1 -maxdepth 1 -printf 'home %f\n'
        find '{0}/.cargo' -mindepth 1 -maxdepth 1 -printf 'below %f\n' 2> /dev/null
        for hidden in '{0}/.codex' '{0}/.ssh' '{0}/.gitconfig' /run/user "$HOME"/* "$HOME"/.[a-z]*; do
            if [ -e "$hidden" ]; then echo "shown $hidden"; fi
        done
        if ls '@HOST@' 2> /dev/null; then echo "shown its folder on the host"; fi
        find "$CODEX_HOME" -mindepth 1 -printf 'own %f %m\n' | sort"#,
        home.display()
    );
    let Some((_, seen)) = printed(&script, |_| {}).await else {
        return;
    };
    // The toolchains, which every jail shows.
    let toolchains = ["home .cargo", "home .rustup", "home .local", "below bin"];
    let foreign: Vec<_> = seen
        .lines()
        .filter(|line| !line.starts_with("own ") && !toolchains.contains(line))
        .collect();
    assert!(foreign.is_empty(), "{foreign:?}");
    let own: Vec<_> = seen.lines().filter(|line| line.starts_with("own ")).collect();
    assert_eq!(own.len(), 4, "{own:?}");
    assert_eq!(own[0], "own auth.json 600");
}

#[tokio::test]
async fn the_login_that_it_sees_cannot_be_refreshed_and_the_original_stays() {
    let script = r#"cat "$CODEX_HOME/auth.json"; echo
        rm -f "$CODEX_HOME/auth.json" 2> /dev/null; echo x 2> /dev/null >> "$CODEX_HOME/auth.json""#;
    let mut before = String::new();
    let Some((stage, seen)) = printed(script, |stage| before = stage.login()).await else {
        return;
    };
    assert!(!seen.contains("an-invented-refresh-token"));
    let seen: Value = serde_json::from_str(seen.lines().next().unwrap()).unwrap();
    let user: Value = serde_json::from_str(&before).unwrap();
    assert_eq!(seen["tokens"]["access_token"], user["tokens"]["access_token"]);
    assert_eq!(stage.login(), before);
}

/// Whoever prints it, in a finding, a proof or an error.
#[tokio::test]
async fn the_login_is_taken_out_of_everything_that_is_recorded() {
    let token = r#"token=$(grep -o '"access_token":"[^"]*' "$CODEX_HOME/auth.json" | cut -d '"' -f 4)"#;
    for stand_in in [
        format!("{token}; began; ran; found \"$token\" \"echo $token; exit 10\""),
        format!("{token}; echo \"no $token\"; exit 3"),
        // Escaped in the report, and once more in the event that has the report.
        format!(
            r#"{token}; began; ran
            escaped=$(printf %s "$token" | sed 's/./&\n/g' | while read -r c; do printf '\\\\u%04x' "'$c"; done)
            found "$escaped" "echo $escaped; exit 10""#
        ),
        format!(
            r#"{token}
            escaped=$(printf %s "$token" | sed 's/./&\n/g' | while read -r c; do printf '\\u%04x' "'$c"; done)
            echo "{{\"type\":\"turn.failed\",\"error\":{{\"message\":\"no $escaped\"}}}}""#
        ),
    ] {
        let Some(mut stage) = Stage::new(&stand_in).await else {
            return;
        };
        stage.run().await;
        let user: Value = serde_json::from_str(&stage.login()).unwrap();
        let saved = serde_json::to_string(&stage.room.audit).unwrap();
        assert!(saved.contains("[login].[login].[login]"), "{saved}");
        let access = user["tokens"]["access_token"].as_str().unwrap();
        for part in access.split('.') {
            assert!(!saved.contains(part), "{part}: {saved}");
        }
    }
}

#[tokio::test]
async fn the_proxy_is_its_only_way_out() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap().to_string();
    let serving = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let mut client = accept(&server);
        let mut asked = [0; 5];
        client.read_exact(&mut asked).unwrap();
        client.write_all(b"from the server\n").unwrap();
        asked
    });
    // It goes on listening, so only the jail can keep the program from it.
    let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = open.local_addr().unwrap().port();
    let script = format!(
        r#"ask() {{
            exec 3<> /dev/tcp/127.0.0.1/3128
            printf 'CONNECT %s HTTP/1.1\r\n\r\nhello' "$1" >&3
            timeout 10 grep -ao -m "$2" 'HTTP/1.1 [0-9]*\|from the server' <&3
        }}
        ask {address} 2; ask auth.openai.com:443 1
        if (exec 3<> /dev/tcp/127.0.0.1/{port}) 2> /dev/null; then echo direct; fi"#
    );
    let allowed = address.clone();
    let Some((_, seen)) = printed(&script, |stage| stage.config.allowed_hosts = vec![allowed]).await else {
        return;
    };
    assert_eq!(seen, "HTTP/1.1 200\nfrom the server\nHTTP/1.1 403\n");
    assert_eq!(&serving.join().unwrap(), b"hello");
}

#[test]
fn only_the_server_of_codex_is_allowed() {
    let config = CodexConfig::new(PathBuf::new(), PathBuf::new());
    assert_eq!(config.allowed_hosts, ["chatgpt.com:443"]);
}

// ---------- What it says about the findings of another reviewer ----------

/// A bash command with which the stand-in answers.
fn answers(answers: &Value) -> String {
    say(&json!({ "answers": answers }))
}

impl Stage {
    async fn answers(&mut self) -> ReviewerOutcome {
        self.room.audit.findings = vec![missing("opus")];
        let deps = CodexDeps {
            context: &InlineContextBuilder::new(),
            desk: &Desk::new([]),
            config: self.config.clone(),
        };
        let Room { checkouts, audit, .. } = &mut self.room;
        assert_eq!(
            ask_codex(&Room::plan(), audit, &[0], checkouts, &deps).await,
            AuditorEnd::Ended
        );
        assert_eq!(audit.reviewers[0].job, ReviewerJob::Confirmation);
        audit.reviewers[0].outcome.clone().unwrap()
    }
}

#[tokio::test]
async fn codex_says_whether_the_plan_demands_a_finding() {
    let stand_in = format!(
        r#"[[ $question == *"Your last message is a JSON object with the list"*"Finding 1, about item [2]"* ]] || exit 8
        grep -q '"quote"' /work/codex-home/schema.json || exit 7
        began; {}used 5"#,
        answers(&json!([answer(1, "yes", "sentence 2")]))
    );
    let Some(mut stage) = Stage::new(&stand_in).await else {
        return;
    };
    assert_eq!(stage.answers().await, ReviewerOutcome::Finished);
    let opinion = stage.room.audit.findings[0].opinion.clone().unwrap();
    assert_eq!((opinion.by.as_str(), opinion.demanded), ("codex", true));
    assert_eq!(stage.input_tokens(), 5);
    assert!(stage.room.looks(0).is_empty(), "that is no look at the branch");
}

#[tokio::test]
async fn a_wrong_answer_of_codex_goes_back_to_the_same_conversation() {
    let wrong = answers(&json!([answer(1, "yes", "it was never in the plan")]));
    let right = answers(&json!([answer(1, "no", "sentence 2")]));
    let stand_in = format!(
        r#"if [ -z "$thread" ]; then began; {wrong} exit; fi
        [[ $question == *"These answers do not count"*"This is not in the plan"* ]] || exit 8
        {right}"#
    );
    let Some(mut stage) = Stage::new(&stand_in).await else {
        return;
    };
    assert_eq!(stage.answers().await, ReviewerOutcome::Finished);
    assert!(!stage.room.audit.findings[0].opinion.as_ref().unwrap().demanded);

    for (stand_in, why) in [
        (format!("began; {wrong}"), "Its second try: its answers do not count"),
        ("began; say 'no JSON'".to_string(), "`answers` is not a list"),
        ("exit 3".to_string(), "Its second try: it ended with exit 3"),
    ] {
        let Some(mut stage) = Stage::new(&stand_in).await else {
            return;
        };
        let ended = stage.answers().await;
        assert!(
            matches!(&ended, ReviewerOutcome::Failed(said) if said.contains(why)),
            "{why}: {ended:?}"
        );
        assert!(stage.room.audit.findings[0].opinion.is_none());
    }
}
