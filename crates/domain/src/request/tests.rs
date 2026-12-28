#![allow(clippy::unwrap_used)]

use super::*;
use crate::{FailureCause, NoRetry, PlanId};

fn answered(attempt: u32, path: &str, answer: FileAnswer) -> FileRequest {
    FileRequest {
        attempt,
        call: Some(1),
        path: path.to_string(),
        reason: Some("the caller is there".to_string()),
        without_it: None,
        answer,
        answer_text: "may it?".to_string(),
        answered_by: AnsweredBy::Director,
        answered_at: 7,
        serves: None,
        sentences: Vec::new(),
        against: None,
    }
}

fn asked() -> Work {
    let mut work = Work::new(PlanId::new(), "w".to_string());
    work.attempt_count = 2;
    work.blocked_cause = Some(FailureCause::AskedForHelp);
    work.file_requests = vec![
        answered(1, "old.rs", FileAnswer::Ask),
        answered(2, "no.rs", FileAnswer::Refuse),
        answered(2, "a.rs", FileAnswer::Ask),
        answered(2, "b.rs", FileAnswer::Ask),
    ];
    work
}

#[test]
fn a_question_is_open_until_its_file_is_allowed_or_another_attempt_begins() {
    let mut work = asked();
    assert_eq!(work.open_question().unwrap(), "`a.rs`: may it?\n`b.rs`: may it?");
    work.files.push("a.rs".to_string());
    assert_eq!(work.open_question().unwrap(), "`b.rs`: may it?");
    work.attempt_count += 1;
    assert_eq!(work.open_question(), None);
}

/// It was asked although the folder is on the list, so the folder is no answer.
#[test]
fn a_folder_on_the_list_does_not_close_a_question() {
    let mut work = asked();
    work.file_requests.push(answered(2, "src/new.rs", FileAnswer::Ask));
    work.files = vec!["a.rs".to_string(), "b.rs".to_string(), "src/".to_string()];
    assert_eq!(work.open_question().unwrap(), "`src/new.rs`: may it?");
    work.files.push("src/new.rs".to_string());
    assert_eq!(work.open_question(), None);
}

#[test]
fn an_open_question_is_a_reason_against_another_attempt() {
    let mut work = asked();
    let Some(why @ NoRetry::OpenQuestion(_)) = work.no_retry() else {
        panic!("{:?}", work.no_retry());
    };
    assert!(why.to_string().contains("`a.rs`: may it?"), "{why}");
    // Whatever ended the attempt after the question was saved.
    work.blocked_cause = Some(FailureCause::OperatorAbort);
    assert!(matches!(work.no_retry(), Some(NoRetry::OpenQuestion(_))));
    work.files = vec!["a.rs".to_string(), "b.rs".to_string()];
    assert_eq!(work.no_retry(), Some(NoRetry::OperatorAbort));
}

#[test]
fn a_request_survives_the_store_and_a_row_from_before_has_none() {
    let row = serde_json::to_value(asked()).unwrap();
    assert_eq!(row["file_requests"][1]["answer"], "refuse");
    assert_eq!(row["file_requests"][1]["answered_by"], "director");
    let back: Work = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(back.file_requests, asked().file_requests);

    let mut old = row;
    old.as_object_mut().unwrap().remove("file_requests").unwrap();
    let old: Work = serde_json::from_value(old).unwrap();
    assert!(old.file_requests.is_empty());
}

#[test]
fn what_the_director_says_about_the_doc_is_kept_and_a_row_from_before_has_none() {
    let mut request = answered(1, "a.rs", FileAnswer::Refuse);
    request.serves = Some("task [2] build it".to_string());
    request.against = Some("no second till".to_string());
    request.sentences = vec![FileSentence {
        number: 7,
        text: "a.rs stays".to_string(),
        forbids: true,
        why: "it says so".to_string(),
    }];
    let mut row = serde_json::to_value(&request).unwrap();
    assert_eq!(serde_json::from_value::<FileRequest>(row.clone()).unwrap(), request);
    for new in ["serves", "against", "sentences"] {
        row.as_object_mut().unwrap().remove(new);
    }
    let old: FileRequest = serde_json::from_value(row).unwrap();
    assert_eq!(old, answered(1, "a.rs", FileAnswer::Refuse));
}

#[test]
fn only_an_allow_adds_a_file() {
    let mut work = asked();
    assert_eq!(work.added_files().count(), 0);
    work.file_requests.push(answered(2, "c.rs", FileAnswer::Allow));
    let added: Vec<&str> = work.added_files().map(|request| request.path.as_str()).collect();
    assert_eq!(added, ["c.rs"]);
}

/// Nobody has said yes to it, and it is on the list like every added file.
#[test]
fn a_new_file_is_an_allow_of_code() {
    let new = FileRequest::new_file(2, "new.rs".to_string(), 9);
    assert!(new.is_new_file());
    assert_eq!((new.attempt, new.call, new.answered_at), (2, None, 9));
    for (answer, answered_by) in [
        (FileAnswer::Refuse, AnsweredBy::Code),
        (FileAnswer::Allow, AnsweredBy::Director),
        (FileAnswer::Allow, AnsweredBy::Operator),
    ] {
        let other = FileRequest {
            answered_by,
            ..answered(1, "a.rs", answer)
        };
        assert!(!other.is_new_file(), "{answered_by:?}");
    }
    let mut work = asked();
    work.file_requests.push(new);
    let added: Vec<&str> = work.added_files().map(|added| added.path.as_str()).collect();
    assert_eq!(added, ["new.rs"]);
}
