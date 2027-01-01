//! What follows a finding of the final audit, in a real daemon: what blocks, the Work
//! that repairs it, the round after that, and the dismissal by the operator. The models
//! are scripted. The proofs, the merges and the sandbox are real.

#![allow(clippy::unwrap_used)]

mod common;

use domain::{AuditOutcome, PlanStatus, ProofVerdict, ReviewerJob, WorkStatus};
use ipc::{DaemonEvent, MethodName};
use loopr::config::Config;
use serde_json::{Value, json};
use tempfile::TempDir;

use common::audited::wait_until;
use common::codex::Codex;
use common::repaired::*;
use common::test_trace_path;

// ---------- What blocks, and its repair ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_proven_defect_is_repaired_and_the_second_audit_is_clean() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([repaired()]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();

    let [fix] = &ended.fixes[..] else {
        panic!("{:?}", ended.fixes)
    };
    assert_eq!((fix.status, fix.attempt_count), (WorkStatus::Done, 1));
    assert_eq!(fix.files, ["tests/", "tool.sh"], "the other Work owns none of it");
    assert!(*models.accepted.lock().unwrap() > 0, "a Director has accepted it");
    assert_eq!(case.merged("tool.sh"), BEFORE.trim());

    let [first, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert!(first.findings[0].blocking && first.findings[0].opinion.is_none());
    assert_eq!(second.follows.as_ref(), Some(&first.head_commit));
    // The stored proof came first, and holds now.
    let [again] = &second.findings[..] else {
        panic!("{:?}", second.findings)
    };
    assert_eq!((again.repeats.as_ref(), again.blocking), (Some(&first.id), false));
    assert_eq!(ended.verdict(1), ProofVerdict::Holds);
    let looks: Vec<Vec<ReviewerJob>> = second
        .sentences
        .iter()
        .map(|s| s.looks.iter().map(|l| l.job).collect())
        .collect();
    use ReviewerJob::{Fix, Sentences};
    assert_eq!(
        looks,
        [vec![Fix], vec![Fix], vec![Fix, Sentences]],
        "only one sentence was broken"
    );
    assert_eq!(second.outcome, Some(AuditOutcome::Reviewed));
    let who: Vec<_> = second.reviewers.iter().map(|r| (r.model.as_str(), r.job)).collect();
    assert_eq!(who, [("claude-sonnet-5-6", Fix), ("claude-opus-5-6", Sentences)]);
    assert!(second.degraded.is_empty(), "{:?}", second.degraded);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_feature_blocks_after_a_yes_and_not_after_a_no() {
    let quote = "tool.sh prints a table";
    for (demanded, status) in [("yes", PlanStatus::Active), ("no", PlanStatus::Complete)] {
        let Some(case) = Case::new().await else { return };
        let models = Models::new([(own(TABLE), vec![no_table()])])
            .answering([answer(1, demanded, quote)])
            .repairing([vec![("tool.sh", Some("echo list\necho table\n"))]]);
        let held = models.gate.write().await;
        let daemon = case.start(&models).await;
        let ended = case.ends(&daemon, status).await;
        assert_eq!(
            *models.asked.lock().unwrap(),
            ["claude-sonnet-5-6"],
            "the audit has one reviewer"
        );
        let found = &ended.audits[0].findings[0];
        assert_eq!(found.blocking, demanded == "yes");
        let opinion = found.opinion.as_ref().unwrap();
        assert_eq!((opinion.demanded, opinion.quote.as_str()), (demanded == "yes", quote));
        assert_eq!(ended.fixes.len(), usize::from(demanded == "yes"));
        drop(held);
        if demanded == "yes" {
            let ended = case.ends(&daemon, PlanStatus::Complete).await;
            assert_eq!((ended.audits.len(), ended.verdict(1)), (2, ProofVerdict::Holds));
            models.assert_used_up();
        }
        daemon.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_without_a_proof_never_blocks() {
    let Some(case) = Case::new().await else { return };
    let undecided = finding(NO_FILE, "it may leave a file", "exit 7");
    let mut without = finding(NO_FILE, "nobody can tell what a file is", "");
    without["start_command"] = json!("");
    // It gets the proof back once, and has no better one.
    let models = Models::new([
        (own(NO_FILE), vec![undecided.clone(), without]),
        (own(NO_FILE), vec![undecided]),
    ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.audits.len(), ended.fixes.len()), (1, 0));
    let [undecided, without] = &ended.audits[0].findings[..] else {
        panic!("{:?}", ended.audits[0].findings)
    };
    assert!(!undecided.blocking && !without.blocking);
    assert_eq!(ended.verdict(1), ProofVerdict::CouldNotTell);
    assert!(without.proof.is_none());
    let shown = case.show(&daemon).await;
    assert_eq!(shown.audits[0].only_recorded[1].why, "nobody gave a proof");
    daemon.stop().await;
}

/// Both reviewers found it, so both proofs have to hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn codex_confirms_what_opus_found_and_both_proofs_go_into_one_work() {
    let Some(case) = Case::new().await else { return };
    let say = |text: Value| {
        let text = json!(text.to_string()).to_string();
        format!(r#"printf '%s\n' '{{"type":"item.completed","item":{{"type":"agent_message","text":{text}}}}}'"#)
    };
    let mut same = leaves_a_file();
    same["script"] = json!("cd /tmp && bash $1/tool.sh > /dev/null; test ! -e left-over || exit 10");
    let codex = Codex::new(&format!(
        r#"echo '{{"type":"thread.started","thread_id":"t1"}}'
        echo '{{"type":"item.completed","item":{{"type":"command_execution","command":"ls","exit_code":0}}}}'
        case $question in
        *"Finding 2, about item [2]"*) {} ;;
        *"You audit the whole plan"*) {} ;;
        *"You audit the last change"*) {} ;;
        *) exit 9 ;;
        esac"#,
        say(answer(2, "yes", "tool.sh prints a table")),
        say(json!({ "findings": [same] })),
        say(json!({ "findings": [] })),
    ));
    let models = Models::new([(own(TABLE), vec![no_table()]), (own(NO_FILE), vec![leaves_a_file()])])
        .repairing([vec![("tool.sh", Some("echo list\necho table\n"))]]);
    let daemon = case.start_with(&models, |config| codex.configure(config)).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert!(models.asked.lock().unwrap().is_empty(), "codex has answered");
    let first = &ended.audits[0];
    let found: Vec<_> = first
        .findings
        .iter()
        .map(|f| (f.found_by.as_deref().unwrap(), f.blocking))
        .collect();
    let opus = "claude-opus-5-6";
    assert_eq!(found, [("codex", true), (opus, true), (opus, true)]);
    assert_eq!(first.findings[1].opinion.as_ref().unwrap().by, "codex");
    assert!(first.degraded.is_empty(), "{:?}", first.degraded);
    assert_eq!((ended.fixes.len(), ended.criteria().len()), (1, 6));
    let second = &ended.audits[1];
    assert!(second.degraded.is_empty(), "{:?}", second.degraded);
    assert_eq!(
        (second.reviewers[0].model.as_str(), second.reviewers[0].job),
        ("codex", ReviewerJob::Fix)
    );
    daemon.stop().await;
}

// ---------- What a person sees ----------

/// The events so far, by name.
fn received(events: &mut tokio::sync::broadcast::Receiver<DaemonEvent>, name: &str) -> Vec<Value> {
    let mut all = Vec::new();
    while let Ok(event) = events.try_recv() {
        all.push(event);
    }
    all.retain(|event| event.event == name);
    all.into_iter().map(|event| event.data).collect()
}

/// One round that blocks, its repair, and a round that passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_rounds_are_shown_with_the_same_numbers_everywhere() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([repaired()]);
    let checked = |config: &mut Config| {
        config.agents.reviewer.check_commands = vec!["test -e tool.sh".to_string()];
        config.integrator.validation_commands = vec!["grep -q list tool.sh".to_string()];
        // Its program is missing here, which every audit has to say.
        config.audit.reviewers.push("codex".to_string());
    };
    let daemon = case.start_with(&models, checked).await;
    let mut started = daemon.ctx.events.subscribe();
    let (mut ends, mut terminal) = (daemon.ctx.events.subscribe(), daemon.ctx.events.subscribe());
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let (first, fix) = (&ended.audits[0].id, &ended.fixes[0].id);
    let blocked = "BLOCKED by 1 finding. DEGRADED, which is less than a full audit, for 1 reason";
    let passed = "PASSED. DEGRADED, which is less than a full audit, for 2 reasons";

    let shown = case.show(&daemon).await;
    let [last, before] = &shown.audits[..] else {
        panic!("{:?}", shown.audits)
    };
    assert_eq!((last.verdict.as_str(), before.verdict.as_str()), (passed, blocked));
    assert_eq!((last.repaired[0].number, before.blocking[0].number), (1, 1));
    assert_eq!(
        before.blocking[0].breaks.as_deref(),
        Some("[3] tool.sh never leaves a file behind")
    );
    assert_eq!(before.repaired_by, std::slice::from_ref(fix));
    assert_eq!(last.green_checks, ["test -e tool.sh", "grep -q list tool.sh"]);

    let summary = case
        .summary("plans", case.plan_id().as_ref(), "**Status:** Complete")
        .await;
    let top = format!("**Status:** Complete\n**Final audit:** {passed}\n");
    assert!(summary.contains(&top), "{summary}");
    assert!(
        summary.contains("### Repaired\n- **Finding 1:** it leaves a file\n"),
        "{summary}"
    );
    let work = case.summary("works", fix.as_ref(), "**Status:** Done").await;
    assert!(
        work.contains(&format!("**Repairs:** what the final audit `{first}` found.")),
        "{work}"
    );

    let mut last_words = Vec::new();
    while last_words.is_empty() {
        let event = tokio::time::timeout(std::time::Duration::from_secs(20), terminal.recv()).await;
        let event = event.expect("the end of the Plan is an event").unwrap();
        last_words.extend((event.event == "plan.terminal").then_some(event.data));
    }
    assert_eq!(last_words[0]["final_audit"], passed);
    let begun = received(&mut started, "audit.started");
    assert!(begun.iter().any(|e| e["round"] == 2), "{begun:?}");
    let ends = received(&mut ends, "audit.ended");
    let verdicts: Vec<&str> = ends.iter().map(|e| e["verdict"].as_str().unwrap()).collect();
    assert_eq!(verdicts, [blocked, passed]);
    assert_eq!(ends[0]["blocking"], json!(["[1] it leaves a file"]));
    assert_eq!(ends[0]["audit_id"], json!(first.to_string()));

    daemon.stop().await;
    let trace = std::fs::read_to_string(test_trace_path(case.repo())).unwrap();
    let lines = trace.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let lines: Vec<Value> = lines.filter(|line| line["role"] == "auditor").collect();
    let of_kind = |kind: &'static str| {
        lines
            .iter()
            .filter(move |line| line["kind"] == kind)
            .map(|l| &l["data"])
    };
    let checks: Vec<&str> = of_kind("check").map(|d| d["command"].as_str().unwrap()).collect();
    let once = ["test -e tool.sh", "grep -q list tool.sh"];
    assert_eq!(checks, [once, once].concat(), "both kinds, in both rounds");
    let stages: Vec<_> = of_kind("stage").filter(|d| d["event"] == "output").collect();
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0]["output"]["audit"]["verdict"], blocked);
    assert_eq!(stages[0]["output"]["audit"]["blocking"][0]["number"], 1);
}

// ---------- A repair that is none ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_deletes_an_old_test_is_sent_back() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([
        vec![("tool.sh", Some(BEFORE)), ("tests/old.rs", None)],
        vec![("tool.sh", Some(BEFORE)), ("tests/old.rs", Some(OLD_TEST))],
    ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let [failed] = &ended.fixes[0].failed_attempts[..] else {
        panic!("{:?}", ended.fixes[0].failed_attempts)
    };
    assert!(
        failed.reason.contains("gone: tests/old.rs: it_prints_a_list"),
        "{}",
        failed.reason
    );
    assert_eq!(case.merged("tests/old.rs"), OLD_TEST.trim());
    daemon.stop().await;
}

/// The Reviewer accepts everything here. The proofs do not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_of_nothing_or_of_one_defect_out_of_two_is_sent_back() {
    let Some(case) = Case::new().await else { return };
    let both = vec![leaves_a_file(), no_table()];
    let models = Models::new([(own(NO_FILE), both)])
        .answering([answer(2, "yes", "tool.sh prints a table")])
        .repairing([
            vec![("tool.sh", Some("echo list\ntouch left-over\n# better\n"))],
            vec![("tool.sh", Some(BEFORE))],
            vec![("tool.sh", Some("echo list\necho table\n"))],
        ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let failed = &ended.fixes[0].failed_attempts;
    assert_eq!(failed.len(), 2);
    let named = |at: usize, finding: usize| {
        let name = format!(
            "proof of finding {finding} of audit {}` failed with exit code 10",
            ended.audits[0].id
        );
        failed[at].reason.contains(&name)
    };
    assert!(named(0, 1) && named(0, 2), "{}", failed[0].reason);
    assert!(!named(1, 1) && named(1, 2), "{}", failed[1].reason);
    daemon.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_breaks_another_goal_is_found_in_the_second_round() {
    let Some(case) = Case::new().await else { return };
    let no_list = finding(
        LIST,
        "the list is gone",
        "bash \"$1/tool.sh\" | grep -qx list || exit 10",
    );
    let models = Models::new([
        (own(NO_FILE), vec![leaves_a_file()]),
        (REPAIR.to_string(), vec![no_list]),
    ])
    .repairing([vec![("tool.sh", Some("echo listless\n"))]]);
    let daemon = case.start_with(&models, one_repair).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    let [first, second] = &ended.audits[..] else {
        panic!("{:?}", ended.audits)
    };
    assert_eq!(
        second.findings.iter().map(|f| f.blocking).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(
        ended.reason.contains("still open:\n- [2] the list is gone\n"),
        "{}",
        ended.reason
    );
    let before = format!("The commit before the last repair is {}", first.head_commit);
    assert!(ended.reason.ends_with(&before), "{}", ended.reason);
    assert_eq!(ended.fixes.len(), 1, "no repair is left");
    daemon.stop().await;
}

/// The repair fits the script and not the sentence, and the next round finds that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_defect_after_the_last_repair_stalls_until_it_is_dismissed() {
    let Some(case) = Case::new().await else { return };
    let with_an_input = finding(
        NO_FILE,
        "with an input, it still leaves a file",
        "cd \"$(mktemp -d)\" && bash \"$1/tool.sh\" x > /dev/null; [ -z \"$(ls)\" ] || exit 10",
    );
    let models = Models::new([
        (own(NO_FILE), vec![leaves_a_file()]),
        (own(NO_FILE), vec![with_an_input]),
    ])
    .repairing([vec![(
        "tool.sh",
        Some("echo list\nif [ -n \"$1\" ]; then touch left-over; fi\n"),
    )]]);
    let daemon = case.start_with(&models, one_repair).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    models.assert_used_up();
    assert!(
        ended.reason.contains("\n- [2] with an input, it still leaves a file\n"),
        "{}",
        ended.reason
    );
    assert!(
        !ended.reason.contains("- [1]"),
        "the first proof holds: {}",
        ended.reason
    );

    // A revival alone changes nothing.
    case.revive(&daemon).await;
    let again = case.ends(&daemon, PlanStatus::Stalled).await;
    assert_eq!(
        (again.reason, again.audits.len(), again.fixes.len()),
        (ended.reason, 2, 1)
    );

    let last = &again.audits[1];
    let said = case.dismiss(&daemon, last, 2).await;
    assert_eq!((said.reason.as_str(), said.still_open.len()), ("the plan allows it", 0));
    assert!(said.next.contains("--to active"), "{}", said.next);
    let plan_id = case.plan_id().to_string();
    let summary = case.summary("plans", &plan_id, "### Dismissed by the operator\n").await;
    assert!(summary.contains("the operator says: the plan allows it\n"), "{summary}");
    assert!(
        !summary.contains("To overrule it"),
        "nothing is open any more: {summary}"
    );
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits.len(), 2, "the branch has not moved");
    assert_eq!(
        ended.audits[1].findings[1].dismissed.as_deref(),
        Some("the plan allows it")
    );
    daemon.stop().await;
}

/// The operator dismisses a finding and commits something. The next round knows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dismissal_holds_in_the_next_round() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]);
    let daemon = case.start_with(&models, no_repair).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    case.dismiss(&daemon, &ended.audits[0], 1).await;
    case.commit_by_hand("echo list\ntouch left-over\necho more\n");
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    let again = &ended.audits[1].findings[0];
    assert_eq!(ended.verdict(1), ProofVerdict::Broken, "it is still there");
    assert_eq!(again.dismissed.as_deref(), Some("the plan allows it"));
    let shown = models.shown.lock().unwrap().pop().unwrap();
    let told = "Do not report them again:\n\n- [3] it leaves a file (the reason: the plan allows it)\n";
    assert!(shown.contains(REPAIR) && shown.contains(told), "{shown}");
    daemon.stop().await;
}

/// The Work is there already. Its review neither runs the proof nor says that it holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_is_dismissed_during_its_repair_is_overruled_in_the_review() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])])
        .repairing([vec![("tool.sh", Some("echo list\ntouch left-over\n# as before\n"))]]);
    let held = models.gate.write().await;
    let daemon = case.start(&models).await;
    let before = case.ends(&daemon, PlanStatus::Active).await;
    let said = case.dismiss(&daemon, &before.audits[0], 1).await;
    assert!(said.next.contains("does not run this proof any more"), "{}", said.next);
    drop(held);
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!(ended.fixes[0].status, WorkStatus::Done);
    let bundles = daemon
        .ctx
        .store
        .bundles()
        .list_by_work_id(&ended.fixes[0].id)
        .await
        .unwrap();
    let runs = daemon
        .ctx
        .store
        .check_runs()
        .list_by_bundle(&bundles[0].id)
        .await
        .unwrap();
    let [proof] = &runs[..] else { panic!("{runs:?}") };
    assert_eq!(
        (proof.exit_code, proof.overruled.as_deref()),
        (-1, Some("the plan allows it"))
    );
    assert_eq!(
        ended.verdict(1),
        ProofVerdict::Broken,
        "the next round shows it as it is"
    );
    daemon.stop().await;
}

// ---------- What stalls instead of a repair ----------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_needs_a_file_of_nobody_is_left_to_the_operator() {
    let Some(case) = Case::new().await else { return };
    let mut found = leaves_a_file();
    found["files"] = json!(["tool.sh", "lib/files.sh"]);
    let models = Models::new([(own(NO_FILE), vec![found])]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.fixes.is_empty());
    assert!(
        ended
            .reason
            .contains("no Work of this Plan had:\n- lib/files.sh (finding 1)"),
        "{}",
        ended.reason
    );

    case.commit_by_hand(BEFORE);
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!((ended.audits.len(), ended.fixes.len()), (2, 0));
    assert_eq!(ended.verdict(1), ProofVerdict::Holds);
    daemon.stop().await;
}

/// Neither dropped nor taken for confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_nobody_can_judge_stalls_the_plan() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(TABLE), vec![no_table()])]).answering([
        answer(1, "yes", "the tool has to print a table"),
        answer(1, "yes", ""),
        answer(1, "yes", "tables are nice to have"),
        json!({ "answers": "yes" }),
    ]);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.audits[0].outcome.is_none() && ended.fixes.is_empty());
    assert!(
        ended
            .reason
            .contains("- [1] there is no table\nWho was asked:\n- claude-sonnet-5-6: its answers do not count"),
        "{}",
        ended.reason
    );
    // It is asked again, and nobody looks at the branch a second time.
    case.revive(&daemon).await;
    wait_until("it was asked again", async || models.answers.lock().unwrap().is_empty()).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    case.dismiss(&daemon, &ended.audits[0], 1).await;
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.audits.len(), ended.fixes.len()), (1, 0));
    daemon.stop().await;
}

/// The Plan waits for a word about finding 1 when somebody commits something else. The
/// next look does not find the defect again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_that_waits_for_an_answer_survives_a_commit() {
    let Some(case) = Case::new().await else { return };
    let nonsense = || json!({ "answers": "yes" });
    let models = Models::new([(own(TABLE), vec![no_table()])])
        .answering([nonsense(), nonsense(), answer(1, "yes", "tool.sh prints a table")])
        .repairing([vec![("tool.sh", Some("echo list\necho table\n"))]]);
    let daemon = case.start(&models).await;
    let stalled = case.ends(&daemon, PlanStatus::Stalled).await;
    case.commit_by_hand("echo list\necho more\n");
    case.revive(&daemon).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    let first = &ended.audits[0];
    assert_eq!((&first.id, ended.audits.len()), (&stalled.audits[0].id, 2));
    let [found] = &first.findings[..] else {
        panic!("{:?}", first.findings)
    };
    assert_eq!(found.broken_on.as_ref(), Some(&stalled.audits[0].head_commit));
    assert_eq!(found.proof.as_ref().unwrap().new.verdict(), ProofVerdict::Broken);
    assert!(found.blocking && ended.criteria()[0].contains("proof of finding 1 of audit"));
    assert_eq!(ended.verdict(1), ProofVerdict::Holds);
    assert_eq!(ended.audits[1].findings[0].repeats_finding, Some(1));
    daemon.stop().await;
}

/// Without the money for the question the finding is neither dropped nor confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_that_nobody_can_pay_waits_for_a_higher_limit() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(TABLE), vec![no_table()])]).answering([answer(1, "no", "tool.sh prints a table")]);
    let limit = |dollars: f64| move |config: &mut Config| config.audit.answers_cost_usd = dollars;
    let daemon = case.start_with(&models, limit(0.01)).await;
    let ended = case.ends(&daemon, PlanStatus::Stalled).await;
    assert!(ended.audits[0].outcome.is_none() && models.asked.lock().unwrap().is_empty());
    assert!(
        ended
            .reason
            .contains("- [1] there is no table\nWho was asked:\n- claude-sonnet-5-6: its money ran out")
            && ended
                .reason
                .contains("raise `audit.max-cost-usd`, or `audit.answers-cost-usd`"),
        "{}",
        ended.reason
    );
    daemon.stop().await;
    case.target.revive().await;
    let daemon = case.start_with(&models, limit(1.0)).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!(ended.audits.len(), 1);
    daemon.stop().await;
}

// ---------- The configured checks ----------

const CHECK: &str = "! grep -q left-over tool.sh || { echo 'it leaves a file'; exit 3; }";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_red_check_on_the_merged_branch_blocks_like_a_finding() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([]).repairing([repaired()]);
    let red = |config: &mut Config| config.integrator.validation_commands = vec![CHECK.to_string()];
    let held = models.gate.write().await;
    let daemon = case.start_with(&models, red).await;
    let ended = case.ends(&daemon, PlanStatus::Active).await;
    let [check] = &ended.audits[0].checks[..] else {
        panic!("{:?}", ended.audits[0].checks)
    };
    assert_eq!((check.exit_code, check.output.trim()), (3, "it leaves a file"));
    assert!(ended.audits[0].findings.is_empty());
    assert_eq!(ended.criteria(), [format!("`{CHECK}` exits 0.")]);
    let params = json!({ "audit_id": ended.audits[0].id.to_string(), "finding": 1, "reason": "no" });
    let refused = case.ask(&daemon, MethodName::AuditDismiss, params).await.unwrap_err();
    assert!(refused.contains("has no finding 1"), "{refused}");
    drop(held);
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits[1].checks[0].exit_code, 0);
    assert!(
        !case
            .repo()
            .join(".loopr/worktrees")
            .join(format!("{}-review", ended.audits[1].id))
            .exists()
    );
    daemon.stop().await;
}

/// A check that is red by accident. Only the operator can have it run again, all of them
/// have to pass then, and a finding stays open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revival_runs_the_checks_once_more() {
    for findings in [Vec::new(), vec![leaves_a_file()]] {
        let Some(case) = Case::new().await else { return };
        let has_finding = !findings.is_empty();
        let models = Models::new([(own(NO_FILE), findings)]);
        let outside = TempDir::new().unwrap();
        let (log, ready) = (outside.path().join("log"), outside.path().join("ready"));
        let flaky = format!("echo ran >> {}; test -e {} || exit 3", log.display(), ready.display());
        let checked = |config: &mut Config| {
            no_repair(config);
            config.integrator.validation_commands = vec![flaky.clone(), "true".to_string()];
        };
        let runs = || std::fs::read_to_string(&log).unwrap().lines().count();
        let daemon = case.start_with(&models, checked).await;
        let ended = case.ends(&daemon, PlanStatus::Stalled).await;
        assert!(
            ended.reason.contains("ended with exit 3. It cannot be overruled"),
            "{}",
            ended.reason
        );
        assert_eq!(runs(), 1);
        // A restart is no revival.
        daemon.stop().await;
        std::fs::write(&ready, "").unwrap();
        let daemon = case.start_with(&models, checked).await;
        assert_eq!(daemon.plan(case.plan_id()).await.status, PlanStatus::Stalled);
        assert_eq!(runs(), 1);

        std::fs::remove_file(&ready).unwrap();
        case.revive(&daemon).await;
        wait_until("they ran again", async || runs() == 2).await;
        case.ends(&daemon, PlanStatus::Stalled).await;
        std::fs::write(&ready, "").unwrap();
        let looks = models.shown.lock().unwrap().len();
        case.revive(&daemon).await;
        wait_until("they ran once more", async || runs() == 3).await;
        let status = if has_finding { PlanStatus::Stalled } else { PlanStatus::Complete };
        let ended = case.ends(&daemon, status).await;
        assert_eq!(models.shown.lock().unwrap().len(), looks, "no model is asked");
        let [audit] = &ended.audits[..] else {
            panic!("{:?}", ended.audits)
        };
        assert_eq!(audit.checks.iter().map(|c| c.exit_code).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(
            audit.earlier_checks.iter().map(|c| c.exit_code).collect::<Vec<_>>(),
            [3, 0, 3, 0]
        );
        let shown = &case.show(&daemon).await.audits[0];
        assert!(
            shown.earlier_checks[0].ends_with("exit 3") && shown.verdict.contains("DEGRADED"),
            "{shown:?}"
        );
        assert!(
            shown
                .degraded
                .iter()
                .any(|line| line.contains("passed when it ran again")),
            "{shown:?}"
        );
        if has_finding {
            assert!(
                ended.reason.contains("- [1] it leaves a file") && !ended.reason.contains("exit 3"),
                "{}",
                ended.reason
            );
        }
        daemon.stop().await;
    }
}

/// Nobody can repair that in the code. The audit goes on when the operator has.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_that_cannot_run_stalls_the_plan() {
    let Some(case) = Case::new().await else { return };
    let models = Models::default();
    for (command, of_reviews) in [("no-such-program --all", true), ("no-such-program --all", false)] {
        let customize = |config: &mut Config| match of_reviews {
            true => config.agents.reviewer.check_commands = vec![command.to_string()],
            false => config.integrator.validation_commands = vec![command.to_string()],
        };
        let daemon = case.start_with(&models, customize).await;
        let ended = case.ends(&daemon, PlanStatus::Stalled).await;
        assert!(
            ended.reason.contains("could not run on the merged branch"),
            "{}",
            ended.reason
        );
        assert!(ended.reason.contains("`no-such-program --all`: "), "{}", ended.reason);
        assert!(ended.audits[0].outcome.is_none() && ended.fixes.is_empty());
        daemon.stop().await;
        case.target.revive().await;
    }
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    assert_eq!(ended.audits.len(), 1);
    daemon.stop().await;
}

// ---------- A restart ----------

/// The daemon ends while the Work is built. One Work and two audits come out of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_during_the_repair_goes_on_with_the_same_work() {
    let Some(case) = Case::new().await else { return };
    let models = Models::new([(own(NO_FILE), vec![leaves_a_file()])]).repairing([repaired()]);
    let held = models.gate.write().await;
    let daemon = case.start(&models).await;
    let before = case.ends(&daemon, PlanStatus::Active).await;
    wait_until("the Work has begun", async || {
        let work = daemon.ctx.store.works().get(&before.fixes[0].id).await.unwrap();
        work.status == WorkStatus::InProgress
    })
    .await;
    // The daemon waits for its Implementer, and starts no review after it.
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        drop(held);
    };
    tokio::join!(daemon.stop(), release);
    let daemon = case.start(&models).await;
    let ended = case.ends(&daemon, PlanStatus::Complete).await;
    models.assert_used_up();
    assert_eq!((ended.fixes.len(), ended.audits.len()), (1, 2));
    assert_eq!(ended.fixes[0].id, before.fixes[0].id);
    daemon.stop().await;
}
