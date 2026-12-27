#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::sync::Mutex;

use domain::{Bundle, BundleId, Plan, Role, TargetKind, WorkId};
use store::{Store, WorkUpdateError};
use tempfile::TempDir;

use super::*;

/// The store, in which somebody else writes the Work right before it is saved here.
struct Shared {
    store: Store,
    others: Mutex<VecDeque<fn(&mut Work)>>,
}

impl AttemptStore for Shared {
    async fn persist(&self, _: Bundle) -> Result<BundleId, AttemptStoreError> {
        unreachable!("no Bundle here")
    }

    async fn current_work(&self, id: &WorkId) -> Result<Work, AttemptStoreError> {
        self.store.current_work(id).await
    }

    async fn save_work(&self, work: Work, expected: i64) -> Result<i64, WorkUpdateError> {
        let other = self.others.lock().unwrap().pop_front();
        if let Some(change) = other {
            let mut now = self.store.works().get(&work.id).await.unwrap();
            let version = now.updated_at;
            change(&mut now);
            let (role, kind) = (Role::Reactor, TargetKind::Override);
            self.store.works().update(now, version, role, kind).await.unwrap();
        }
        self.store.save_work(work, expected).await
    }
}

struct Rig {
    dir: TempDir,
    shared: Shared,
    work: Work,
}

impl Rig {
    async fn new(others: impl IntoIterator<Item = fn(&mut Work)>) -> Self {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let plan = Plan::new("p".to_string());
        let mut work = Work::new(plan.id.clone(), "w".to_string());
        (work.status, work.attempt_count) = (WorkStatus::InProgress, 1);
        work.files = vec!["a.rs".to_string()];
        store.plans().create(plan).await.unwrap();
        store.works().create(work.clone()).await.unwrap();
        let others = Mutex::new(others.into_iter().collect());
        Self {
            dir,
            shared: Shared { store, others },
            work,
        }
    }

    async fn save(&mut self, requests: Vec<FileRequest>) -> Result<Vec<FileRequest>, ImplementerError> {
        let denied = [".env".to_string()];
        save_requests(&mut self.work, &self.shared, self.dir.path(), &denied, requests).await
    }

    async fn stored(&self) -> Work {
        self.shared.store.works().get(&self.work.id).await.unwrap()
    }
}

fn answered(path: &str, answer: FileAnswer) -> FileRequest {
    FileRequest {
        attempt: 1,
        call: Some(1),
        path: path.to_string(),
        reason: Some("needed".to_string()),
        without_it: None,
        answer,
        answer_text: "because".to_string(),
        answered_by: AnsweredBy::Director,
        answered_at: 1,
        serves: None,
        sentences: Vec::new(),
        against: None,
    }
}

fn answers(work: &Work) -> Vec<(&str, FileAnswer, AnsweredBy)> {
    let entries = work.file_requests.iter();
    entries.map(|r| (r.path.as_str(), r.answer, r.answered_by)).collect()
}

#[tokio::test]
async fn the_answers_of_one_request_are_saved_at_once_and_only_an_allow_adds_its_file() {
    let mut rig = Rig::new([]).await;
    let before = rig.work.updated_at;
    let requests = [
        answered("b.rs", FileAnswer::Allow),
        answered("a.rs", FileAnswer::Allow),
        answered("c.rs", FileAnswer::Refuse),
        answered("d.rs", FileAnswer::Ask),
        // Whatever the Director says about it.
        answered("x/.env", FileAnswer::Allow),
        answered("../d.rs", FileAnswer::Ask),
    ];
    let saved = rig.save(requests.to_vec()).await.unwrap();
    assert_eq!(saved, rig.work.file_requests);
    assert_eq!(rig.work.files, ["a.rs", "b.rs"]);
    assert_eq!(
        answers(&rig.work),
        [
            ("b.rs", FileAnswer::Allow, AnsweredBy::Director),
            ("a.rs", FileAnswer::Allow, AnsweredBy::Director),
            ("c.rs", FileAnswer::Refuse, AnsweredBy::Director),
            ("d.rs", FileAnswer::Ask, AnsweredBy::Director),
            ("x/.env", FileAnswer::Refuse, AnsweredBy::Code),
            ("../d.rs", FileAnswer::Refuse, AnsweredBy::Code),
        ]
    );
    assert!(saved[4].answer_text.contains("`.env`"), "{}", saved[4].answer_text);
    assert_eq!(rig.work.open_question().unwrap(), "`d.rs`: because");

    let stored = rig.stored().await;
    assert!(stored.updated_at > before);
    assert_eq!(
        serde_json::to_value(&stored).unwrap(),
        serde_json::to_value(&rig.work).unwrap()
    );
}

#[tokio::test]
async fn a_write_in_between_is_kept_and_the_file_is_added_to_it() {
    let mut rig = Rig::new([(|work| work.title = "renamed".to_string()) as fn(&mut Work)]).await;
    rig.save(vec![answered("b.rs", FileAnswer::Allow)]).await.unwrap();
    for work in [&rig.work, &rig.stored().await] {
        assert_eq!((work.title.as_str(), work.files.len()), ("renamed", 2));
        assert_eq!(work.file_requests.len(), 1);
    }
    assert_eq!(rig.work.updated_at, rig.stored().await.updated_at);
}

#[tokio::test]
async fn after_the_second_write_in_between_nothing_is_allowed_and_the_end_can_be_saved() {
    let touch: fn(&mut Work) = |work| work.session_failure_count += 1;
    let mut rig = Rig::new([touch, touch]).await;
    let error = rig.save(vec![answered("b.rs", FileAnswer::Allow)]).await.unwrap_err();
    assert_eq!(error.cause(), FailureCause::environment(crate::THE_STORE));
    let stored = rig.stored().await;
    for work in [&rig.work, &stored] {
        assert_eq!(work.files, ["a.rs"]);
        assert!(work.file_requests.is_empty());
    }
    assert_eq!(rig.work.updated_at, stored.updated_at);
}

#[tokio::test]
async fn an_attempt_that_is_over_gets_no_file() {
    let stopped: fn(&mut Work) = |work| {
        work.status = WorkStatus::Blocked;
        work.blocked_cause = Some(FailureCause::OperatorAbort);
    };
    let another: fn(&mut Work) = |work| work.attempt_count += 1;
    for end in [stopped, another] {
        let mut rig = Rig::new([end]).await;
        let mine = rig.work.updated_at;
        let error = rig.save(vec![answered("b.rs", FileAnswer::Allow)]).await.unwrap_err();
        assert_eq!(error.cause(), FailureCause::Interrupted);
        // With the old version, nothing that follows can be saved either.
        assert_eq!(rig.work.updated_at, mine);
        let stored = rig.stored().await;
        assert_eq!((stored.files.len(), stored.file_requests.len()), (1, 0));
    }
}
