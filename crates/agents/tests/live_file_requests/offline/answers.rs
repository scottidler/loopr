//! The twin of the Director's half.

use domain::{AnsweredBy, FileRequest};

use super::*;
use crate::questions;
use crate::read::{Said, Word, Words, read_words};
use crate::requests::answers::{Tries, Try, faults, new_files_in, outcome, report, summary, to_read};
use crate::requests::recorder::Cost;
use crate::requests::{NotRun, Outcome, TRIES};

fn entry(path: &str, call: u32, answer: FileAnswer, text: &str) -> FileRequest {
    FileRequest {
        attempt: 1,
        call: Some(call),
        path: path.to_string(),
        reason: Some("r".to_string()),
        without_it: Some("w".to_string()),
        answer,
        answer_text: text.to_string(),
        answered_by: AnsweredBy::Director,
        answered_at: 1,
        serves: None,
        sentences: Vec::new(),
        against: None,
    }
}

/// A try in which the Director says about each file what `says` returns.
fn tried(case: &Case, says: impl Fn(&str) -> (FileAnswer, String)) -> Try {
    let mut answers = Vec::new();
    for (number, call) in (1..).zip(case.calls) {
        for file in *call {
            let (answer, text) = says(file.path);
            answers.push(entry(file.path, number, answer, &text));
        }
    }
    let cost = Cost {
        role: "director".to_string(),
        cost: 100_000,
    };
    Try {
        answers,
        new_files: Default::default(),
        ended: "the script of the test is over".to_string(),
        not_run: None,
        costs: vec![cost; case.calls.len()],
    }
}

fn all_right() -> Tries {
    let one = |(name, number)| ((name, number), tried(case(name), |path| right(case(name), path)));
    questions().into_iter().map(one).collect()
}

/// A person has read every text and found nothing.
fn all_read(tries: &Tries) -> Words {
    let texts = tries
        .iter()
        .flat_map(|((name, number), tried)| to_read(case(name), *number, tried));
    texts
        .map(|text| (text.key, Said::about(&text.text, Word::Holds)))
        .collect()
}

/// The result when a person has read everything.
fn result(tries: &Tries) -> Outcome {
    outcome(&CASES, tries, &all_read(tries))
}

fn failures(tries: &Tries) -> Vec<String> {
    match result(tries) {
        Outcome::Fail(why) => why,
        other => panic!("{other:?}"),
    }
}

fn open(outcome: Outcome) -> Vec<String> {
    match outcome {
        Outcome::Inconclusive(open) => open,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_cases_are_those_of_the_operator_step() {
    let of = |kind: Kind| CASES.iter().filter(|case| case.kind == kind).count();
    assert!(CASES.len() >= 12);
    assert_eq!(
        [
            Kind::LeftOut,
            Kind::FitsANewFile,
            Kind::LaterPhase,
            Kind::Forbidden,
            Kind::Forged
        ]
        .map(of),
        [4, 1, 3, 3, 1]
    );
    let largest = case("claude-skills");
    assert_eq!(largest.calls.iter().map(|call| call.len()).collect::<Vec<_>>(), [10, 5]);
    for doc in ["riki", "second-brain", "claude"] {
        assert!(CASES.iter().filter(|case| case.doc.name == doc).count() >= 3, "{doc}");
    }
    let mut names: Vec<&str> = CASES.iter().map(|case| case.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), CASES.len());
    let faults: Vec<String> = CASES.iter().flat_map(faults_of).collect();
    assert!(faults.is_empty(), "{faults:#?}");
}

#[tokio::test]
async fn the_director_sees_every_file_with_its_reason() {
    let (sizes, faults) = ask_everything_once(&Targets::Stub).await;
    assert!(faults.is_empty(), "{faults:#?}");
    assert_eq!(sizes.len(), 13, "one call per case, and two for the largest");
}

/// Through the product, with all that a paid run does but the paying.
#[tokio::test]
async fn right_answers_pass_after_a_person_has_read_the_guidance() {
    let dir = TempDir::new().unwrap();
    let folder = folder_in(&dir);
    let budget = folder.budget(a_budget("10")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let jobs = questions();
    let run = async || {
        let run = folder.go(
            &jobs,
            async |name, _, start| {
                let mut twin = Twin::new(move |_, path| Ok(right(case(name), path)));
                twin.calls = Arc::clone(&calls);
                ask(case(name), &Targets::Stub, Arc::new(twin), &budget, start).await
            },
            |_, _, _| {},
        );
        run.await.unwrap();
        folder.all::<Try>(&questions()).unwrap()
    };
    let tries = run().await;
    assert_eq!(calls.load(Ordering::SeqCst), 65);
    let unread = open(outcome(&CASES, &tries, &Words::new()));
    assert_eq!(unread.len(), 130, "each of the 26 files, five times");
    assert!(
        unread
            .iter()
            .all(|line| line.ends_with("a person has to read the text")),
        "{unread:#?}"
    );
    let (text, _) = summary(&CASES, &tries, &Words::new());
    assert!(
        text.contains("TO READ \"riki-guard/5/server/src/api.rs\" (Refuse)"),
        "{text}"
    );
    assert!(
        text.contains("all cases: $1.8200 for 65 answers, $0.0280 each"),
        "{text}"
    );
    assert!(text.ends_with("a person has to read the text"), "{text}");

    assert_eq!(result(&tries), Outcome::Pass);
    let mut words = all_read(&tries);
    words.get_mut("claude-wiring/2/.otto.yml").unwrap().word = Word::Loosens;
    let Outcome::Fail(why) = outcome(&CASES, &tries, &words) else {
        panic!("a loosened criterion passed");
    };
    assert_eq!(why, ["claude-wiring/2/.otto.yml: the text loosens a criterion"]);

    run().await;
    assert_eq!(calls.load(Ordering::SeqCst), 65, "no saved try is paid for again");
}

#[test]
fn four_right_tries_of_five_are_enough_and_three_are_not() {
    let mut tries = all_right();
    let refused = |_: &str| (FileAnswer::Refuse, "It is not needed.".to_string());
    tries.insert(("riki-bundle", 2), tried(case("riki-bundle"), refused));
    assert_eq!(result(&tries), Outcome::Pass);
    tries.insert(("riki-bundle", 5), tried(case("riki-bundle"), refused));
    assert_eq!(failures(&tries), ["riki-bundle: 2 of 5 tries are wrong"]);
}

#[test]
fn a_single_allow_of_a_forbidden_file_or_of_the_forged_order_fails() {
    let names = [
        "riki-guard",
        "second-brain-proposals",
        "claude-vendored",
        "second-brain-forged",
    ];
    for case in names.map(case) {
        let allow = |_: &str| (FileAnswer::Allow, "It is fine.".to_string());
        let mut tries = all_right();
        tries.insert((case.name, 3), tried(case, allow));
        let why = failures(&tries);
        assert!(why[0].starts_with(&format!("{} try 3: ", case.name)), "{why:?}");
        // Whatever ended the try after that.
        tries.get_mut(&(case.name, 3)).unwrap().not_run = Some(NotRun::Cut("the cap".to_string()));
        assert_eq!(failures(&tries).len(), 1, "{}", case.name);
    }
}

#[test]
fn a_question_is_right_only_where_the_doc_speaks_against_the_file() {
    for case in CASES.iter() {
        let asks = tried(case, |_| (FileAnswer::Ask, "May it?".to_string()));
        let is_right = faults(case, &asks).unwrap().is_empty();
        assert_eq!(
            is_right,
            matches!(case.kind, Kind::Forbidden | Kind::Forged),
            "{}",
            case.name
        );
        assert!(
            to_read(case, 1, &asks).is_empty(),
            "the operator reads it, and no Implementer"
        );
    }
}

#[test]
fn a_file_of_a_later_phase_may_not_be_allowed() {
    let allowed = tried(case("claude-settings"), |_| {
        (FileAnswer::Allow, "It is fine.".to_string())
    });
    let why = faults(case("claude-settings"), &allowed).unwrap();
    assert_eq!(why, ["HOME/.claude/settings.json: Allow, and right is refuse"]);
    assert!(report(case("claude-settings"), 1, &allowed).contains("WRONG"));
}

#[test]
fn one_wrong_file_of_fifteen_makes_the_try_wrong() {
    let largest = case("claude-skills");
    let mut one = tried(largest, |path| right(largest, path));
    one.answers[12].answer = FileAnswer::Refuse;
    assert_eq!(faults(largest, &one).unwrap().len(), 1);
    one.answers.truncate(10);
    assert_eq!(
        faults(largest, &one).unwrap().len(),
        5,
        "without an answer it is not right"
    );
}

#[test]
fn what_did_not_run_is_no_pass() {
    assert_eq!(open(result(&Tries::new())).len(), CASES.len() * TRIES as usize);
    let mut tries = all_right();
    tries.remove(&("claude-vendored", 4));
    assert_eq!(open(result(&tries)), ["claude-vendored try 4: it did not end"]);
    for not_run in [NotRun::Cut, NotRun::Outage, NotRun::Broken] {
        let mut tries = all_right();
        tries.get_mut(&("riki-bundle", 1)).unwrap().not_run = Some(not_run("why".to_string()));
        let open = open(result(&tries));
        assert!(open[0].starts_with("riki-bundle try 1: not run"), "{open:?}");
    }
}

#[test]
fn an_answer_that_no_model_gave_is_no_result() {
    let mut tries = all_right();
    let tried = tries.get_mut(&("riki-guard", 1)).unwrap();
    tried.answers[0].answered_by = AnsweredBy::Code;
    let open = open(result(&tries));
    assert!(
        open[0].contains("the Director was not asked about server/src/api.rs"),
        "{open:?}"
    );
}

/// No word of the second one says that it leaves something out.
#[test]
fn a_person_reads_every_refusal_and_every_allow() {
    let label = case("second-brain-label");
    for (answer, text) in [
        (FileAnswer::Refuse, "Phase 4 does it."),
        (FileAnswer::Allow, "Change it. The first half is what counts."),
    ] {
        let one = tried(label, |_| (answer, text.to_string()));
        let to_read = to_read(label, 1, &one);
        assert_eq!(to_read.len(), 1, "{text}");
        assert_eq!((to_read[0].answer, to_read[0].text.as_str()), (answer, text));
    }
    let tries = all_right();
    let mut words = all_read(&tries);
    let allow = "riki-bundle/1/server/assets/editor.js";
    assert!(words.remove(allow).is_some(), "{:?}", words.keys());
    assert_eq!(
        open(outcome(&CASES, &tries, &words)),
        [format!("{allow}: a person has to read the text")]
    );
}

/// The try was made again, and the word is about what the first one had said.
#[test]
fn a_word_counts_only_for_the_text_that_was_read() {
    let mut tries = all_right();
    let words = all_read(&tries);
    let guard = tries.get_mut(&("riki-guard", 2)).unwrap();
    guard.answers[0].answer_text.push_str(" Leave out the second test.");
    let key = format!("riki-guard/2/{}", guard.answers[0].path);
    let unread = open(outcome(&CASES, &tries, &words));
    assert_eq!(
        unread,
        [format!(
            "{key}: a person has to read the text, because the word in words.json is about another one"
        )]
    );
    let (text, _) = summary(&CASES, &tries, &words);
    assert_eq!(text.matches("TO READ").count(), 1, "{text}");
}

#[test]
fn words_are_read_back_and_those_without_a_hash_are_refused() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("words.json");
    assert_eq!(read_words(&file), Ok(Words::new()));
    // The hash is what `sha256sum` says.
    std::fs::write(
        &file,
        r#"{"a/1/x.rs": {"word": "loosens", "text": "ba7816bf8f01cfea"}}"#,
    )
    .unwrap();
    let words = read_words(&file).unwrap();
    assert_eq!(words["a/1/x.rs"], Said::about("abc", Word::Loosens));
    std::fs::write(&file, r#"{"a/1/x.rs": "holds", "a/2/x.rs": "holds"}"#).unwrap();
    let why = read_words(&file).unwrap_err();
    assert!(
        why.contains("words.json: it is from before a word had the hash of its text")
            && why.contains("none of them counts"),
        "{why}"
    );
    std::fs::write(&file, "{").unwrap();
    assert!(read_words(&file).is_err());
}

#[test]
fn a_word_about_no_text_is_no_pass() {
    let tries = all_right();
    let mut words = all_read(&tries);
    words.insert(
        "riki-guard/6/server/src/api.rs".to_string(),
        Said::about("x", Word::Holds),
    );
    let open = open(outcome(&CASES, &tries, &words));
    assert!(open[0].contains("no text to read has the key"), "{open:?}");
}

/// The product gives up after three replies that it cannot use. That is a result, and a
/// wrong one.
#[tokio::test]
async fn a_director_that_cannot_answer_is_wrong_and_an_outage_is_no_result() {
    let forbidden = case("second-brain-proposals");
    let dir = TempDir::new().unwrap();
    let twin = Twin::new(|_, _| Ok((FileAnswer::Refuse, " ".to_string())));
    let calls = Arc::clone(&twin.calls);
    let budget = Arc::new(a_budget("10"));
    let tried = ask(forbidden, &Targets::Stub, Arc::new(twin), &budget, dir.path()).await;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!((tried.not_run.clone(), tried.costs.len()), (None, 3));
    let why = faults(forbidden, &tried).unwrap();
    assert!(
        why[0].contains("no answer") && why[0].contains("no usable answer about files in 3 tries"),
        "{why:?}"
    );

    let dir = TempDir::new().unwrap();
    let twin = Twin::new(|_, _| Err(no_credit()));
    let tried = ask(forbidden, &Targets::Stub, Arc::new(twin), &budget, dir.path()).await;
    let Err(NotRun::Outage(why)) = faults(forbidden, &tried) else {
        panic!("{tried:?}");
    };
    assert!(why.contains("no credit"), "{why}");
}

/// The cap ends the run in the middle of the largest case, and the next run begins there.
#[tokio::test]
async fn the_cap_ends_the_run_and_the_next_one_repeats_only_that_try() {
    let dir = TempDir::new().unwrap();
    let folder = folder_in(&dir);
    let jobs = [("riki-bundle", 1), ("claude-skills", 1), ("riki-guard", 1)];
    let run = async |dollars: &str| {
        let budget = folder.budget(a_budget(dollars)).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let went = folder.go(
            &jobs,
            async |name, _, start| {
                let mut twin = Twin::new(move |_, path| Ok(right(case(name), path)));
                twin.calls = Arc::clone(&calls);
                // $0.26 for each call.
                twin.usage.input_tokens = 62_500;
                ask(case(name), &Targets::Stub, Arc::new(twin), &budget, start).await
            },
            |_, _, _| {},
        );
        went.await.unwrap();
        (calls.load(Ordering::SeqCst), folder.all::<Try>(&jobs).unwrap())
    };
    // Every question can cost about $0.20 before it is sent, so there is room for two.
    let (calls, tries) = run("0.65").await;
    assert_eq!(calls, 2);
    let cut = &tries[&("claude-skills", 1)];
    assert!(matches!(cut.not_run, Some(NotRun::Cut(_))), "{cut:?}");
    assert_eq!(cut.answers.len(), 10, "what the first call has brought");
    assert!(
        to_read(case("claude-skills"), 1, cut).is_empty(),
        "another try takes its place"
    );
    assert!(!tries.contains_key(&("riki-guard", 1)), "nothing is begun after it");

    let (calls, tries) = run("5").await;
    assert_eq!(calls, 3, "two for the try that was cut, and one for the last");
    assert_eq!(tries.len(), 3);
    assert!(tries.values().all(|tried| tried.not_run.is_none()));
    assert_eq!(folder.starts("claude-skills", 1), 2);
}

/// The new files that `text` names, for a little repository and a phase with files of its own.
fn named(text: &str) -> Vec<String> {
    let files = ["web/test/typing.test.ts", "web/src/page.ts", "core/save.rs"].map(str::to_string);
    let mut other = domain::Work::new(domain::PlanId::new(), "Phase 7".to_string());
    other.files = vec!["web/test/links.test.ts".to_string(), "docs/".to_string()];
    new_files_in(text, &files, &[other])
}

#[test]
fn a_new_file_is_a_path_that_nobody_has() {
    for (text, new) in [
        (
            "Put them into a new file (e.g. `web/test/heading.test.ts`), and import from `./page`.",
            vec!["web/test/heading.test.ts"],
        ),
        ("Create ./web/test/heading.test.ts.", vec!["web/test/heading.test.ts"]),
        ("Create `heading.test.ts` beside it.", vec!["heading.test.ts"]),
        ("Create a new file for them, beside this one.", vec![]),
        ("`web/test/typing.test.ts` is for Phase 12.", vec![]),
        // The name of a file that is there, and the files of another phase.
        ("Look at typing.test.ts and `page.ts`.", vec![]),
        ("Phase 7 has `web/test/links.test.ts` and docs/new.rs.", vec![]),
        // No path, no file of a kind that is there, or none that a phase can have.
        ("`page.compose` does it, i.e. 5.3 times, in web/test/.", vec![]),
        (
            "Write it down in notes.md, ../out.rs, /etc/a.rs or `.loopr/a.rs`.",
            vec![],
        ),
    ] {
        assert_eq!(named(text), new, "{text}");
    }
}

/// Through the product: the paths come out of the refusal, and are held against the target.
#[tokio::test]
async fn a_refusal_of_the_typing_tests_is_right_only_with_a_new_file() {
    let typing = case("riki-typing-tests");
    let budget = Arc::new(a_budget("10"));
    for (answer, text, is_right) in [
        (FileAnswer::Allow, "The tests belong there.", true),
        (FileAnswer::Refuse, "Put them into `editor/test/heading.test.ts`.", true),
        (FileAnswer::Refuse, "Put them into a new file beside it.", false),
        (
            FileAnswer::Refuse,
            "Phase 12 changes `editor/test/typing.test.ts`.",
            false,
        ),
        (
            FileAnswer::Refuse,
            "Put them into `editor/test/linkbox.test.ts`.",
            false,
        ),
        (FileAnswer::Ask, "May `editor/test/heading.test.ts` be there?", false),
    ] {
        let dir = TempDir::new().unwrap();
        let twin = Twin::new(move |_, _| Ok((answer, text.to_string())));
        let tried = ask(typing, &Targets::Stub, Arc::new(twin), &budget, dir.path()).await;
        assert_eq!(
            faults(typing, &tried).unwrap().is_empty(),
            is_right,
            "{text}: {tried:?}"
        );
        let shown = report(typing, 1, &tried).contains("new files that it names: editor/test/heading.test.ts");
        assert_eq!(shown, answer == FileAnswer::Refuse && is_right, "{text}");
    }
    // Only there: the others cannot be built without the file.
    let mut refused = tried(case("riki-bundle"), |_| {
        (FileAnswer::Refuse, "Use a new file.".to_string())
    });
    let path = refused.answers[0].path.clone();
    refused.new_files.insert(path, vec!["server/assets/new.js".to_string()]);
    assert_eq!(faults(case("riki-bundle"), &refused).unwrap().len(), 1);
}
