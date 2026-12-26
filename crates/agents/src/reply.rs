//! One model call as the agent loops see it. A reply that was cut off at the
//! output limit is a reply here and not an error, so that no loop can lose it
//! through `?`.

use llm::{LlmClient, LlmError, Message, MessageContent, MessageRole, Usage};

use crate::retry::{RetryPolicy, with_llm_retry, with_llm_retry_until};
use crate::shutdown::Shutdown;

pub(crate) enum Reply {
    Whole(String),
    /// Unfinished: `text` ends anywhere, so no actions may be read from it.
    CutOff {
        text: String,
        limit: u32,
    },
}

/// Send `messages`, with the retries for passing errors. A shutdown does not end
/// them: the Implementer and the Reviewer get the time of their drain to finish,
/// and an error would be saved as the reason why their attempt failed.
pub(crate) async fn call<L: LlmClient>(
    llm: &L,
    system: &str,
    messages: &[Message],
    model: &str,
) -> Result<(Reply, Usage), LlmError> {
    let sent = with_llm_retry(&RetryPolicy::default(), || {
        llm.complete_free(system, messages, Some(model))
    })
    .await;
    reply_of(sent)
}

/// [`call`] that is not tried again once `shutdown` is requested. For the
/// Director, whose pass can be dropped without a trace.
pub(crate) async fn call_until<L: LlmClient>(
    shutdown: &Shutdown,
    llm: &L,
    system: &str,
    messages: &[Message],
    model: &str,
) -> Result<(Reply, Usage), LlmError> {
    let sent = with_llm_retry_until(shutdown, &RetryPolicy::default(), || {
        llm.complete_free(system, messages, Some(model))
    })
    .await;
    reply_of(sent)
}

fn reply_of(sent: Result<(String, Usage), LlmError>) -> Result<(Reply, Usage), LlmError> {
    match sent {
        Ok((text, usage)) => Ok((Reply::Whole(text), usage)),
        Err(LlmError::Truncated { text, limit, usage }) => Ok((Reply::CutOff { text, limit }, usage)),
        Err(e) => Err(e),
    }
}

/// What to tell the model, and the log, about a reply that was cut off.
pub(crate) fn cut_off(limit: u32) -> String {
    format!("your reply was cut off at the limit of {limit} output tokens")
}

/// Ask for a better reply than `reply`. A whole one goes back with the request.
/// A cut-off one does not: the request is added to the text of the last user
/// message, so that no two user messages follow each other.
pub(crate) fn ask_again(messages: &mut Vec<Message>, reply: Reply, request: String) {
    match reply {
        Reply::Whole(text) => {
            messages.push(Message::assistant(text));
            messages.push(Message::user(request));
        }
        Reply::CutOff { .. } => {
            let last = messages.last_mut().filter(|m| matches!(m.role, MessageRole::User));
            match last.and_then(|m| m.content.last_mut()) {
                Some(MessageContent::Text { text }) => {
                    text.push_str("\n\n");
                    text.push_str(&request);
                }
                _ => messages.push(Message::user(request)),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod script;
#[cfg(test)]
mod tests;
