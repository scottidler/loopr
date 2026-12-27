//! More files for the running attempt.

use std::path::Path;

use domain::{AnsweredBy, FailureCause, FileAnswer, FileRequest, Work, WorkStatus, scope_allows};
use tools::path::{invalid_file, on_disk};
use tracing::{debug, info, instrument, warn};

use super::{AttemptStore, AttemptStoreError, ImplementerError};

/// The write, and once more on what somebody else wrote in between.
const TRIES: usize = 2;

/// Save `requests`, which have their answers, on `work`, and the allowed ones in its files
/// too, all in one write. The result is what was saved: whatever the answer said, a path
/// that no Work may change is refused by code.
///
/// `work` is replaced only by what the store has. On an error nothing is allowed. When the
/// attempt is over in the store, because somebody stopped it, nothing is written, and the
/// error ends it here too.
#[instrument(level = "debug", skip_all, fields(work_id = %work.id, attempt = work.attempt_count, requests = requests.len()), err)]
pub(super) async fn save_requests<S: AttemptStore>(
    work: &mut Work,
    store: &S,
    worktree: &Path,
    denied: &[String],
    requests: Vec<FileRequest>,
) -> Result<Vec<FileRequest>, ImplementerError> {
    let requests: Vec<FileRequest> = requests.into_iter().map(|r| checked(r, worktree, denied)).collect();
    let mut current = work.clone();
    for _ in 0..TRIES {
        if !is_the_same_attempt(&current, work) {
            break;
        }
        let expected = current.updated_at;
        add(&mut current, &requests);
        match store.save_work(current.clone(), expected).await {
            Ok(updated_at) => {
                current.updated_at = updated_at;
                info!(
                    files = work.files.len(),
                    files_now = current.files.len(),
                    "the requests for files are saved"
                );
                *work = current;
                return Ok(requests);
            }
            Err(store::WorkUpdateError::Stale { .. }) => {
                debug!("the Work was written in between");
                current = store.current_work(&work.id).await?;
            }
            Err(e) => return Err(AttemptStoreError::Work(e.to_string()).into()),
        }
    }
    if !is_the_same_attempt(&current, work) {
        warn!(status = %current.status, attempt_now = current.attempt_count, "the attempt is over; no file is added");
        return Err(ImplementerError::ended(
            FailureCause::Interrupted,
            "somebody ended the attempt while it asked for a file",
        ));
    }
    // With the old version, the end of the attempt could not be saved either.
    *work = current;
    let why = "somebody else wrote it twice in between, and no file is added";
    Err(AttemptStoreError::Work(why.to_string()).into())
}

fn is_the_same_attempt(current: &Work, work: &Work) -> bool {
    current.status == WorkStatus::InProgress && current.attempt_count == work.attempt_count
}

fn checked(request: FileRequest, worktree: &Path, denied: &[String]) -> FileRequest {
    match invalid_file(&request.path, denied, |path| on_disk(worktree, path)) {
        Some(why) => FileRequest {
            answer: FileAnswer::Refuse,
            answer_text: why,
            answered_by: AnsweredBy::Code,
            ..request
        },
        None => request,
    }
}

fn add(work: &mut Work, requests: &[FileRequest]) {
    for request in requests {
        if request.answer == FileAnswer::Allow && !scope_allows(&work.files, &request.path) {
            work.files.push(request.path.clone());
        }
        work.file_requests.push(request.clone());
    }
}

#[cfg(test)]
mod tests;
