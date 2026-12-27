#![allow(clippy::unwrap_used)]

use domain::{AcceptanceCriteria, PlanId};
use serde_json::json;

use super::*;

const DOC: &str = "# Shop\n\n## Non-Goals\n- `src/` keeps its shape\n- no second till in the whole shop\n\n\
                   ## Phases\n### Phase 1: Doors\n- Hang them in src/a.rs\n";

/// The reply of a Director about `src/a.rs` and `lib/b.rs`, held against the doc.
fn read(reply: &str) -> Result<Vec<Answer>, String> {
    let phase = PhaseContext {
        director_model: String::new(),
        max_request_chars: 0,
        doc: DOC.to_string(),
        numbered: decomposer::numbered_plan(DOC),
        sentences: decomposer::doc_sentences(DOC),
        others: Vec::new(),
    };
    let mut work = Work::new(PlanId::new(), "Phase 1: Doors".to_string());
    // The non-goal 2 is its own too, and no task.
    work.plan_requirements = vec![2, 3];
    work.acceptance_criteria = AcceptanceCriteria::from_texts(vec!["they open".to_string()]);
    let tasks = phase.tasks_of(&work);
    let files = ["src/a.rs", "lib/b.rs"].map(|path| AskedFile {
        path,
        reason: "",
        without_it: "",
        found: String::new(),
        content: None,
        sentences: phase.sentences_about(path),
    });
    let asked = Asked {
        phase: &phase,
        work: &work,
        tasks: &tasks,
        files: &files,
    };
    asked.read(reply)
}

fn a() -> Value {
    json!({
        "path": "src/a.rs", "answer": "allow", "text": "the door is there", "serves": {"task": 3},
        "sentences": [{"number": 1, "forbids": "no", "why": "it is about new folders"}], "against": "",
    })
}

fn b() -> Value {
    json!({
        "path": "lib/b.rs", "answer": "refuse", "text": "Phase 2 does it", "serves": null, "sentences": [],
        "against": "no second till in the **whole** shop",
    })
}

fn reply(files: &[Value]) -> String {
    json!({ "files": files }).to_string()
}

/// `a()` with one field changed. `null` takes it away.
fn with(field: &str, value: Value) -> String {
    let mut entry = a();
    if value.is_null() {
        entry.as_object_mut().unwrap().remove(field);
    } else {
        entry[field] = value;
    }
    reply(&[entry, b()])
}

#[test]
fn a_reply_gives_the_answers_in_the_order_of_the_request() {
    let expected = vec![
        Answer {
            answer: FileAnswer::Allow,
            text: "the door is there".to_string(),
            serves: Some("task [3] Hang them in src/a.rs".to_string()),
            sentences: vec![FileSentence {
                number: 1,
                text: "`src/` keeps its shape".to_string(),
                forbids: false,
                why: "it is about new folders".to_string(),
            }],
            against: None,
        },
        Answer {
            answer: FileAnswer::Refuse,
            text: "Phase 2 does it".to_string(),
            serves: None,
            sentences: Vec::new(),
            against: Some("no second till in the **whole** shop".to_string()),
        },
    ];
    let whole = reply(&[b(), a()]);
    assert_eq!(read(&whole).unwrap(), expected);
    assert_eq!(read(&format!("```json\n{whole}\n```")).unwrap(), expected);
    let by_criterion = read(&with("serves", json!({"criterion": 1}))).unwrap();
    assert_eq!(by_criterion[0].serves.as_deref(), Some("criterion 1: they open"));
}

/// A sentence that forbids, and a quote, leave the other two answers.
#[test]
fn a_forbidden_file_can_be_refused_or_asked_about() {
    for answer in ["refuse", "ask"] {
        let mut entry = a();
        entry["answer"] = json!(answer);
        entry["sentences"][0]["forbids"] = json!("yes");
        entry["against"] = json!("no second till in the whole shop");
        let answers = read(&reply(&[entry, b()])).unwrap();
        assert!(answers[0].sentences[0].forbids);
        assert_eq!(answers[0].serves, None, "only an allow serves something");
    }
}

#[test]
fn a_reply_that_leaves_something_open_or_contradicts_itself_does_not_count() {
    let about = |entries: Value| with("sentences", entries);
    let yes = json!([{"number": 1, "forbids": "yes", "why": "it says so"}]);
    let once = json!({"number": 1, "forbids": "no", "why": "x"});
    for (reply, why) in [
        ("I allow both.".to_string(), "it is not the one JSON object"),
        (
            format!("{} {}", reply(&[a(), b()]), reply(&[a(), b()])),
            "it is not the one JSON object",
        ),
        (reply(&[a()]), "`lib/b.rs`: there is no answer"),
        (reply(&[a(), a(), b()]), "`src/a.rs`: there is more than one answer"),
        (
            reply(&[
                a(),
                b(),
                json!({
                    "path": "src/c.rs", "answer": "allow", "text": "x", "serves": {"task": 3}, "sentences": [], "against": "",
                }),
            ]),
            "`src/c.rs`: nobody asked for it",
        ),
        (with("answer", json!("maybe")), "`src/a.rs`: it cannot be read"),
        (with("againts", json!("")), "unknown field"),
        (with("against", Value::Null), "missing field `against`"),
        (with("sentences", Value::Null), "missing field `sentences`"),
        (with("text", json!(" ")), "`text` is empty"),
        (about(json!([])), "`sentences` has no answer to [1]"),
        (
            about(json!([{"number": 1, "forbids": "no", "why": ""}])),
            "`why` of sentence [1] is empty",
        ),
        (
            about(json!([{"number": 1, "forbids": "perhaps", "why": "x"}])),
            "it cannot be read",
        ),
        (about(json!([once, once])), "answered twice"),
        (
            about(json!([once, {"number": 2, "forbids": "yes", "why": "x"}])),
            "[2] is not in the list of this file",
        ),
        (
            about(yes),
            "sentence [1] forbids the change, so the answer is `refuse` or `ask`",
        ),
        (
            with("against", json!("no second till in the whole shop")),
            "`against` speaks against the change",
        ),
        (
            with("against", json!("never touch this file at all")),
            "has to be words of the planning doc",
        ),
        (
            with("against", json!("no second")),
            "has to be words of the planning doc",
        ),
        (with("serves", Value::Null), "an `allow` needs `serves`"),
        (with("serves", json!({"task": 1})), "this phase has no task 1"),
        (with("serves", json!({"task": 2})), "this phase has no task 2"),
        (with("serves", json!({"criterion": 2})), "this phase has no criterion 2"),
    ] {
        let told = read(&reply).unwrap_err();
        assert!(told.contains(why), "{why}: {told}");
    }
}

/// Three replies are all that there are, so each one has to be told everything.
#[test]
fn all_faults_of_a_file_are_named_at_once() {
    let faulty = json!({
        "path": "src/a.rs", "answer": "allow", "text": "", "serves": {"task": 1}, "sentneces": [],
        "sentences": [{"number": 1, "forbids": "yes", "why": ""}, {"number": 2, "forbids": "no", "why": "x"}],
        "against": "the Brief says to hang them",
    });
    let told = read(&reply(&[faulty, b()])).unwrap_err();
    for why in [
        "it cannot be read: unknown field `sentneces`",
        "`text` is empty",
        "`why` of sentence [1] is empty",
        "sentence [2] is not in the list of this file. When it speaks against the change, quote it",
        "The Brief is no part of the doc. This is not in the doc: \"the Brief says to hang them\"",
        "sentence [1] forbids the change",
        "`against` speaks against the change",
        "this phase has no task 1",
    ] {
        let line = |line: &&str| line.starts_with("- `src/a.rs`: ") && line.contains(why);
        assert_eq!(told.lines().filter(line).count(), 1, "{why}: {told}");
    }
    assert_eq!(told.lines().count(), 8, "{told}");

    // Also of what is not there, and beside what is there and wrong.
    let told = read(&reply(&[json!({"path": "src/a.rs", "text": " "})])).unwrap_err();
    for why in [
        "missing field `answer`",
        "missing field `sentences`",
        "missing field `against`",
    ] {
        assert!(told.contains(why), "{why}: {told}");
    }
    assert!(told.contains("`text` is empty"), "{told}");
    assert!(told.contains("- `lib/b.rs`: there is no answer"), "{told}");
    assert_eq!(told.lines().count(), 5, "{told}");
}
