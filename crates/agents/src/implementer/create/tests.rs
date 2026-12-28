#![allow(clippy::unwrap_used)]

use domain::{AnsweredBy, FailureCause, FileAnswer, PlanId, Work};
use llm::asks;
use serde_json::{Value, json};

use crate::implementer::ask::tests::{Attempted, Played, ask, entry, run_attempt, say, stop};
use crate::implementer::tests::model::Model;
use crate::implementer::tests::{Tool, bash, propose, write};

const NEW: (FileAnswer, AnsweredBy, Option<u32>) = (FileAnswer::Allow, AnsweredBy::Code, None);

async fn play(model: Model) -> Played {
    run_attempt(Attempted::with(model), |_, _| {}).await
}

/// The paths of the entries, which are all of new files.
fn new_files(played: &Played) -> Vec<&str> {
    let new = played.requests().into_iter().map(|(path, answer, by, call)| {
        assert_eq!((answer, by, call), NEW, "{path}");
        path
    });
    new.collect()
}

fn runs(played: &Played) -> Vec<&str> {
    let runs = &played.result.as_ref().unwrap().recorded_runs.runs;
    runs.iter().map(|run| run.command.as_str()).collect()
}

/// No question, no request that counts, and only the runs from after it are evidence.
#[tokio::test]
async fn a_new_file_is_on_the_list_as_soon_as_it_is_written() {
    let model = Model::of([
        asks([
            write("a.txt"),
            bash("cat a.txt"),
            write("tests/new.txt"),
            write("./tests/two.txt"),
        ]),
        asks([bash("cat tests/new.txt")]),
        asks([ask(&["b.txt"])]),
        asks([propose()]),
    ])
    .directs(say(&[entry("b.txt", "refuse")]));
    let mut attempted = Attempted::with(model);
    attempted.config.max_file_requests = 1;
    let played = run_attempt(attempted, |_, _| {}).await;

    let bundle = played.result.as_ref().unwrap();
    assert_eq!(bundle.paths, ["a.txt", "tests/new.txt", "tests/two.txt"]);
    assert_eq!(runs(&played), ["cat tests/new.txt"]);
    assert_eq!(played.work.files, ["a.txt", "tests/new.txt", "tests/two.txt"]);
    let requests = played.requests();
    assert_eq!(requests[0], ("tests/new.txt", NEW.0, NEW.1, NEW.2));
    assert_eq!(requests[1], ("tests/two.txt", NEW.0, NEW.1, NEW.2));
    // The one request of this Work was left for a file that is there.
    assert_eq!(
        requests[2],
        ("b.txt", FileAnswer::Refuse, AnsweredBy::Director, Some(1))
    );

    let (told, is_error) = &played.model.results(2)[2];
    assert!(!is_error);
    assert!(told.starts_with("wrote "), "{told}");
    assert!(
        told.ends_with("\n`tests/new.txt` is a new file, so it is in Allowed Files from now on."),
        "{told}"
    );
    // One line per tool, or the log of the attempt cannot tell them apart.
    let tools = played.trace("tool");
    let of_write: Vec<&Value> = tools
        .iter()
        .filter(|line| line["data"]["action"]["tool"] == "write")
        .collect();
    assert_eq!(of_write.len(), 3);
    assert_eq!(of_write[0]["data"]["result"], "tool_output", "it was on the list");
    assert_eq!(of_write[1]["data"]["result"], "files_answered");
    let entry = &of_write[1]["data"]["output"]["requests"][0];
    assert_eq!(
        (&entry["path"], &entry["answer"]),
        (&json!("tests/new.txt"), &json!("allow"))
    );
}

/// Whatever the model writes next, it cannot believe that the file is there.
#[tokio::test]
async fn a_new_file_that_is_no_free_choice_is_not_written() {
    let phase = |title: &str, file: &str| {
        let mut work = Work::new(PlanId::new(), title.to_string());
        work.files = vec![file.to_string()];
        work
    };
    for (path, why, may_ask) in [
        ("till.txt", "the phase \"Phase 2: Till\" may change it", true),
        (".loopr/notes.txt", "it belongs to git or to loopr", false),
        ("deep/out.log", "git ignores it", false),
        ("alias/till.txt", "the phase \"Phase 3: Old till\" may change it", true),
    ] {
        let model = Model::of([
            asks([write("a.txt"), write(path), propose()]),
            asks([bash(&format!("test ! -e {path}")), propose()]),
        ]);
        let mut attempted = Attempted::with(model);
        attempted.others = vec![
            phase("Phase 2: Till", "till.txt"),
            phase("Phase 3: Old till", "old/till.txt"),
        ];
        let prepare = |worktree: &std::path::Path, _: &mut Work| {
            std::os::unix::fs::symlink("old", worktree.join("alias")).unwrap();
        };
        let played = run_attempt(attempted, prepare).await;
        let results = played.model.results(2);
        let (told, is_error) = &results[1];
        assert!(is_error, "{path}: {told}");
        assert!(
            told.contains("nothing was written") && told.contains(why),
            "{path}: {told}"
        );
        assert_eq!(told.contains("Ask for it with `request_files`"), may_ask, "{told}");
        assert!(results[2].0.contains("`propose_bundle` did not run"), "{results:?}");
        let bundle = played.result.as_ref().unwrap();
        assert_eq!(bundle.paths, ["a.txt"], "{path}");
        assert_eq!(bundle.recorded_runs.runs[0].exit_code, 0, "{path} is there");
        assert_eq!(played.work.files, ["a.txt"]);
        assert!(played.work.file_requests.is_empty());
    }
}

/// The Reviewer and the final audit look at the non-goals. Neither a folder that another
/// phase may change nor one that a non-goal names keeps a phase from creating a file.
#[tokio::test]
async fn a_new_file_in_a_folder_that_somebody_names_is_free() {
    let mut other = Work::new(PlanId::new(), "Phase 3: CSV".to_string());
    other.files = vec!["csv/".to_string()];
    let model = Model::of([asks([write("csv/new.txt"), write("old/new.txt"), propose()])]);
    let mut attempted = Attempted::with(model);
    attempted.others = vec![other];
    let played = run_attempt(attempted, |_, _| {}).await;
    assert_eq!(played.result.as_ref().unwrap().paths, ["csv/new.txt", "old/new.txt"]);
}

/// The Director allows what is no free choice, and then it is written like any other file.
#[tokio::test]
async fn a_new_file_that_the_director_allows_can_be_created() {
    let mut other = Work::new(PlanId::new(), "Phase 2: Old".to_string());
    other.files = vec!["old/new.txt".to_string()];
    let mut allowed = entry("old/new.txt", "allow");
    allowed["sentences"] = json!([{ "number": 1, "forbids": "no", "why": "it is beside the others" }]);
    let model = Model::of([
        asks([write("old/new.txt")]),
        asks([ask(&["old/new.txt"])]),
        asks([write("old/new.txt"), propose()]),
    ])
    .directs(say(&[allowed]));
    let mut attempted = Attempted::with(model);
    attempted.others = vec![other];
    let played = run_attempt(attempted, |_, _| {}).await;
    assert_eq!(played.result.as_ref().unwrap().paths, ["old/new.txt"]);
    let by_the_director = ("old/new.txt", FileAnswer::Allow, AnsweredBy::Director, Some(1));
    assert_eq!(played.requests(), [by_the_director]);
}

/// A folder on its own list is no claim to a file that another phase lists by its name.
#[tokio::test]
async fn a_new_file_of_another_phase_needs_the_director_also_below_an_allowed_folder() {
    let mut other = Work::new(PlanId::new(), "Phase 2: Old".to_string());
    other.files = vec!["old/new.txt".to_string(), "old/b.txt".to_string()];
    let mut allowed = entry("old/new.txt", "allow");
    allowed["sentences"] = json!([{ "number": 1, "forbids": "no", "why": "it is beside the others" }]);
    let model = Model::of([
        asks([write("old/free.txt"), write("old/new.txt")]),
        asks([bash("test ! -e old/new.txt"), ask(&["old/new.txt", "old/free.txt"])]),
        asks([write("old/new.txt"), propose()]),
    ])
    .directs(say(&[allowed]));
    let mut attempted = Attempted::with(model);
    attempted.others = vec![other];
    let played = run_attempt(attempted, |_, work| work.files = vec!["old/".to_string()]).await;

    let first = played.model.results(2);
    assert!(!first[0].1, "a folder is enough for every other file: {first:?}");
    let (told, is_error) = &first[1];
    assert!(is_error, "{told}");
    assert!(told.contains("the phase \"Phase 2: Old\" may change it"), "{told}");
    let answer = &played.model.results(3)[1].0;
    assert!(answer.contains("- `old/free.txt`: allowed already."), "{answer}");
    let bundle = played.result.as_ref().unwrap();
    assert_eq!(bundle.paths, ["old/free.txt", "old/new.txt"]);
    let by_the_director = ("old/new.txt", FileAnswer::Allow, AnsweredBy::Director, Some(1));
    assert_eq!(played.requests(), [by_the_director]);
    assert_eq!(played.work.files, ["old/", "old/new.txt"], "now by its own name");
}

/// Both phases have the file on their lists, so the split gave it to both.
#[tokio::test]
async fn a_new_file_that_both_phases_list_is_free() {
    let mut other = Work::new(PlanId::new(), "Phase 2: Old".to_string());
    other.files = vec!["old/new.txt".to_string()];
    let model = Model::of([
        asks([ask(&["old/new.txt"]), write("a.txt")]),
        asks([write("old/new.txt"), propose()]),
    ]);
    let mut attempted = Attempted::with(model);
    attempted.others = vec![other];
    let own = |_: &std::path::Path, work: &mut Work| work.files = vec!["old/".to_string(), "old/new.txt".to_string()];
    let played = run_attempt(attempted, own).await;
    assert_eq!(played.result.as_ref().unwrap().paths, ["old/new.txt"]);
    assert!(played.work.file_requests.is_empty(), "nobody was asked");
}

/// What is there needs no answer: the folder on the list has it.
#[tokio::test]
async fn a_file_that_is_there_is_allowed_by_its_folder_whoever_lists_it_too() {
    let mut other = Work::new(PlanId::new(), "Phase 2: Old".to_string());
    other.files = vec!["old/x.txt".to_string()];
    let model = Model::of([asks([ask(&["old/x.txt"])]), asks([write("old/x.txt"), propose()])]);
    let mut attempted = Attempted::with(model);
    attempted.others = vec![other];
    let played = run_attempt(attempted, |_, work| work.files = vec!["old/".to_string()]).await;
    assert!(played.model.results(2)[0].0.contains("- `old/x.txt`: allowed already."));
    assert_eq!(played.result.as_ref().unwrap().paths, ["old/x.txt"]);
    assert!(played.work.file_requests.is_empty());
}

/// What a command leaves behind is in no commit, and the note about it says how to keep it.
#[tokio::test]
async fn a_file_of_a_command_is_kept_only_when_write_creates_it() {
    let commit: fn() -> Tool = || ("commit_changes", json!({ "message": "m" }));
    let model = Model::of([
        asks([write("a.txt"), bash("echo x > left.txt; echo y > cache.txt"), commit()]),
        asks([write("left.txt")]),
        asks([bash("rm left.txt"), write("left.txt"), propose()]),
    ]);
    let played = play(model).await;
    let note = &played.model.results(2)[2].0;
    assert!(
        note.contains("remove it, and create it with `write`. That adds it to the scope"),
        "{note}"
    );
    let (told, is_error) = &played.model.results(3)[0];
    assert!(
        *is_error && told.contains("To keep it, remove it and create it with `write`"),
        "{told}"
    );
    let bundle = played.result.as_ref().unwrap();
    assert_eq!(bundle.paths, ["a.txt", "left.txt"]);
    assert_eq!(bundle.dropped_paths, ["cache.txt"]);
    assert_eq!(new_files(&played), ["left.txt"]);
}

/// A file of the base stays one, also after it was deleted.
#[tokio::test]
async fn a_file_that_was_there_is_not_new() {
    let model = Model::of([
        asks([write("a.txt"), write("b.txt"), bash("rm c.txt"), write("c.txt")]),
        asks([propose()]),
    ]);
    let played = play(model).await;
    let results = played.model.results(2);
    assert!(results.iter().all(|(_, is_error)| !is_error), "{results:?}");
    let bundle = played.result.as_ref().unwrap();
    assert_eq!(bundle.paths, ["a.txt"]);
    assert_eq!(bundle.dropped_paths, ["b.txt", "c.txt"]);
    assert!(played.work.file_requests.is_empty());
}

/// Works of a goal can run side by side, and the repair of an audit has its own rules.
#[tokio::test]
async fn without_a_phase_a_write_outside_the_list_is_left_out_as_before() {
    let commit = ("commit_changes", json!({ "message": "m" }));
    let model = Model::of([asks([write("a.txt"), write("new.txt"), commit]), asks([propose()])]);
    let mut attempted = Attempted::with(model);
    attempted.is_a_phase = false;
    let played = run_attempt(attempted, |_, _| {}).await;
    let results = played.model.results(2);
    assert!(results[1].0.starts_with("wrote ") && !results[1].0.contains("new file"));
    assert!(!results[2].0.contains("create it with `write`"), "{}", results[2].0);
    let bundle = played.result.as_ref().unwrap();
    assert_eq!(
        (&bundle.paths[..], &bundle.dropped_paths[..]),
        (&["a.txt".to_string()][..], &["new.txt".to_string()][..])
    );
    assert_eq!(played.work.files, ["a.txt"]);
    assert!(played.work.file_requests.is_empty());
}

#[tokio::test]
async fn a_forced_proposal_has_the_new_file() {
    let mut attempted = Attempted::with(Model::of([asks([write("new.txt")])]));
    attempted.config.max_iterations = 1;
    let played = run_attempt(attempted, |_, _| {}).await;
    let bundle = played.result.as_ref().unwrap();
    assert!(bundle.force_proposed);
    assert_eq!(bundle.paths, ["new.txt"]);
    assert_eq!(new_files(&played), ["new.txt"]);
}

/// The list has only what was created.
#[tokio::test]
async fn a_write_that_fails_adds_nothing() {
    // `b.txt` is a file, so nothing can be below it.
    let played = play(Model::of([asks([write("b.txt/new.txt")]), stop()])).await;
    let (told, is_error) = &played.model.results(2)[0];
    assert!(*is_error && told.contains("tool write failed"), "{told}");
    assert_eq!(played.work.files, ["a.txt"]);
    assert!(played.work.file_requests.is_empty());
}

/// The operator stops the attempt between the write of the file and the one of the list.
#[tokio::test]
async fn a_new_file_of_an_attempt_that_is_over_is_on_no_list() {
    let mut attempted = Attempted::with(Model::of([asks([write("new.txt"), propose()])]));
    attempted.is_stopped = true;
    let played = run_attempt(attempted, |_, _| {}).await;
    assert_eq!(played.error().0, FailureCause::Interrupted);
    assert_eq!(played.work.files, ["a.txt"]);
    assert!(played.work.file_requests.is_empty());
    let tools = played.trace("tool");
    let [line] = &tools[..] else { panic!("{tools:?}") };
    assert_eq!(line["data"]["result"], "error");
}
