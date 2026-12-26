//! Replies that were cut off at the output limit.

use telemetry::Trace;

use super::*;
use crate::reply::script::Script;

const NOTE: &str = "note: your reply was cut off at the limit of 20000 output tokens. ";
const HELP: &str = r#"[{"type":"need_help","reason":"stop"}]"#;

fn write(path: &str) -> String {
    serde_json::json!({"type": "run_tool", "tool": "write", "input": {"path": path, "content": path}}).to_string()
}

struct Played {
    dir: TempDir,
    worktree: Worktree,
    llm: Script,
    result: Result<domain::Bundle, ImplementerError>,
}

impl Played {
    /// The files that the attempt wrote.
    fn written(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.worktree.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".txt"))
            .collect();
        names.sort();
        names
    }

    fn escalation(&self) -> &str {
        match &self.result {
            Err(ImplementerError::EscalationNeeded(reason)) => reason,
            other => panic!("expected EscalationNeeded, got {other:?}"),
        }
    }

    fn turn_lines(&self) -> usize {
        let trace = std::fs::read_to_string(self.dir.path().join("trace.jsonl")).unwrap();
        trace.lines().filter(|line| line.contains(r#""kind":"turn""#)).count()
    }
}

async fn play(llm: Script, config: ImplementerConfig) -> Played {
    let (dir, repo, base) = init_repo();
    let work = make_work();
    let worktree = fake_worktree(&repo, &base, work.id.clone());
    let deps = Deps {
        llm,
        tools: real_tools(),
        bundles: CollectingSink::default(),
        context: InlineContextBuilder::new(),
        config,
        tool_schemas: vec![],
        state: StateSummary::default(),
        run_id: None,
    };
    let context = CallContext {
        trace: Some(Arc::new(Trace::new(dir.path().join("trace.jsonl")))),
        ..CallContext::default()
    };
    let mut files = AttemptFiles::begin(context, &worktree).await;
    let result = run_implementer(&work, &worktree, &deps, &mut files).await;
    Played {
        dir,
        worktree,
        llm: deps.llm,
        result,
    }
}

#[tokio::test]
async fn cut_off_reply_runs_exactly_its_complete_actions() {
    let unfinished = write("c.txt");
    let reply = format!(
        "[{},{},{}",
        write("a.txt"),
        write("b.txt"),
        &unfinished[..unfinished.len() - 4]
    );
    let played = play(Script::default().cut(&reply).whole(HELP), ImplementerConfig::default()).await;

    assert_eq!(played.escalation(), "stop");
    assert_eq!(played.written(), ["a.txt", "b.txt"]);
    assert_eq!(played.llm.calls(), 2);
    let next = played.llm.last_asked(2);
    assert!(
        next.contains(&format!("{NOTE}Its first 2 action(s) ran, and nothing after them did.")),
        "{next}"
    );
    assert!(!next.contains("c.txt"), "{next}");
    assert_eq!(played.turn_lines(), 2);
}

#[tokio::test]
async fn cut_off_reply_after_a_complete_array_runs_it_and_says_so() {
    let reply = format!("[{}]\nNow I will also", write("a.txt"));
    let played = play(Script::default().cut(&reply).whole(HELP), ImplementerConfig::default()).await;
    assert_eq!(played.written(), ["a.txt"]);
    let next = played.llm.last_asked(2);
    assert!(next.contains(&format!("{NOTE}Its first 1 action(s) ran")), "{next}");
}

#[tokio::test]
async fn cut_off_reply_without_a_complete_action_is_asked_again_in_the_turn() {
    let trap = r#"[{"type":"need_help","reason":"never","x":[{"type":"done","message":"trap"}],"y":"half"#;
    let invalid = format!(r#"[{},{{"type":"frobnicate"}},"#, write("a.txt"));
    let script = Script::default().cut(trap).cut(&invalid).whole("junk").whole(HELP);
    let config = ImplementerConfig {
        max_requeries: 4,
        ..ImplementerConfig::default()
    };
    let played = play(script, config).await;

    assert_eq!(played.escalation(), "stop");
    assert!(played.written().is_empty());
    assert_eq!(played.llm.calls(), 4);
    let first = played.llm.last_asked(1);
    let second = played.llm.asked(2);
    assert_eq!(second.len(), 1, "one user message, and no reply: {second:?}");
    let request = second[0].1.strip_prefix(&first).expect("added to the message");
    assert!(
        request.contains("cut off at the limit of 20000 output tokens, and nothing in it ran")
            && request.contains("Split a big file"),
        "{request}"
    );
    assert!(!request.contains("trap") && !request.contains("half"), "{request}");
    assert_eq!(played.llm.asked(3).len(), 1);
    assert_eq!(played.llm.asked(4).len(), 3, "a whole reply does go back");
    assert_eq!(played.turn_lines(), 1);
}

#[tokio::test]
async fn cut_off_reply_uses_up_the_requeries_and_counts_for_the_lifeguard() {
    let config = || ImplementerConfig {
        max_requeries: 2,
        max_parse_failures: 2,
        ..ImplementerConfig::default()
    };
    let four = Script::default().cut("[{").cut("[{").cut("[{").cut("[{");
    let played = play(four, config()).await;
    let reason = played.escalation();
    assert!(reason.contains("unparseable output for 2"), "{reason}");
    assert!(
        reason.contains(&format!("{NOTE}Nothing in it ran. Send fewer or smaller actions")),
        "{reason}"
    );
    let second_turn = played.llm.last_asked(3);
    assert!(
        second_turn.contains(&format!("{NOTE}Nothing in it ran.")),
        "{second_turn}"
    );
    assert_eq!(played.turn_lines(), 2);

    let one = format!("[{},{{", write("a.txt"));
    let script = Script::default().cut("[{").cut("[{").cut(&one).cut("[{").cut("[{");
    let played = play(script.whole(HELP), config()).await;
    assert_eq!(played.escalation(), "stop", "a complete action starts the count again");
}

#[tokio::test]
async fn cut_off_reply_is_not_blamed_when_the_last_one_was_whole() {
    let config = ImplementerConfig {
        max_requeries: 2,
        max_parse_failures: 1,
        ..ImplementerConfig::default()
    };
    let played = play(Script::default().cut("[{").whole("junk"), config).await;
    let reason = played.escalation();
    assert!(!reason.contains("cut off"), "{reason}");
}

#[tokio::test]
async fn cut_off_reply_note_counts_what_ran_when_a_correction_ends_the_list() {
    let reply = format!("[{},{BAD_READ},{},{{", write("a.txt"), write("c.txt"));
    let corrected = format!("[{},{{", write("trap.txt"));
    let script = Script::default().cut(&reply).cut(&corrected).whole(HELP);
    let played = play(script, ImplementerConfig::default()).await;

    assert_eq!(played.written(), ["a.txt"], "a cut-off correction runs nothing");
    let next = played.llm.last_asked(3);
    assert!(next.contains(&format!("{NOTE}Its first 2 action(s) ran")), "{next}");
    assert!(
        next.contains("corrected action unparseable: your reply was cut off at the limit"),
        "{next}"
    );
}

#[tokio::test]
async fn cut_off_reply_costs_count_toward_the_cap_of_the_work() {
    // One cut-off reply costs $0.30.
    let config = |cap| ImplementerConfig {
        per_work_cost_cap_usd: Some(cap),
        ..ImplementerConfig::default()
    };
    let complete = format!("[{},{{", write("a.txt"));
    let played = play(Script::default().cut(&complete), config(0.30)).await;
    assert!(played.escalation().contains("cost cap"), "{}", played.escalation());
    assert!(played.written().is_empty(), "the check comes first");
    assert_eq!(played.turn_lines(), 1);

    let correction = Script::default().whole(&format!("[{BAD_READ}]")).cut("{");
    let played = play(correction, config(0.30)).await;
    assert!(played.escalation().contains("cost cap"), "{}", played.escalation());

    let twice = Script::default().cut("[{").cut(&complete);
    let played = play(twice, config(0.50)).await;
    assert!(played.escalation().contains("spent $0.60"), "{}", played.escalation());
}
