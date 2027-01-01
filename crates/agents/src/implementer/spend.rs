//! `Spend`: the model calls of one attempt, and what they cost.

use tracing::{debug, warn};

use domain::FailureCause;
use llm::{LlmClient, LlmError, Message, ToolSchema, Turn, Usage};
use telemetry::digest::cost::{cost_micros, priced_model};

use super::{ImplementerError, MICROS_PER_USD, over_work_budget};
use crate::config::ImplementerConfig;
use crate::reply::{self, Reply};
use crate::retry::{RetryPolicy, with_llm_retry};

#[derive(Default)]
pub(super) struct Spend {
    input_tokens: u64,
    output_tokens: u64,
    cost_micros: u64,
    /// Concrete model the provider echoed on the most recent call. Stamped onto
    /// the Bundle, so that records carry the model that actually ran. Stays
    /// `None` for stub-backed runs.
    pub(super) model: Option<String>,
}

impl Spend {
    /// One call of the conversation. The usage of every reply is added and
    /// checked against the cost cap of the Work before the caller sees it.
    pub(super) async fn converse<L: LlmClient>(
        &mut self,
        llm: &L,
        config: &ImplementerConfig,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
    ) -> Result<(Turn, Usage), ImplementerError> {
        let sent = with_llm_retry(&RetryPolicy::default(), || {
            llm.converse(system, messages, tools, Some(config.model.as_str()))
        })
        .await;
        let (turn, usage) = self.billed(sent, config)?;
        self.add(usage.clone(), config)?;
        Ok((turn, usage))
    }

    /// One call for plain text, counted the same way.
    pub(super) async fn call<L: LlmClient>(
        &mut self,
        llm: &L,
        config: &ImplementerConfig,
        system: &str,
        messages: &[Message],
    ) -> Result<Reply, ImplementerError> {
        let sent = reply::call(llm, system, messages, config.model.as_str()).await;
        let (reply, usage) = self.billed(sent, config)?;
        self.add(usage, config)?;
        Ok(reply)
    }

    /// One call of the Director's `model`, for files. It counts towards the cap of the Work.
    /// `self.model` stays, because it says who wrote the Bundle.
    pub(super) async fn ask_director<L: LlmClient>(
        &mut self,
        llm: &L,
        config: &ImplementerConfig,
        model: &str,
        system: &str,
        messages: &[Message],
    ) -> Result<Reply, ImplementerError> {
        let sent = reply::call(llm, system, messages, model).await;
        let usage = match &sent {
            Ok((_, usage)) => Some(usage),
            Err(e) => e.billed_usage(),
        };
        if let Some(usage) = usage {
            self.count(usage, model, config)?;
        }
        Ok(sent?.0)
    }

    /// A reply that cannot be used was paid for too, so its cost counts before
    /// the error goes on. A call that `with_llm_retry` repeated has none: only an
    /// error that ends the retries can carry usage (`LlmError::billed_usage`).
    fn billed<T>(&mut self, sent: Result<T, LlmError>, config: &ImplementerConfig) -> Result<T, ImplementerError> {
        if let Err(e) = &sent
            && let Some(usage) = e.billed_usage()
        {
            self.add(usage.clone(), config)?;
        }
        Ok(sent?)
    }

    /// An error when the cost cap of the Work is reached.
    fn add(&mut self, usage: Usage, config: &ImplementerConfig) -> Result<(), ImplementerError> {
        if usage.model.is_some() {
            self.model.clone_from(&usage.model);
        }
        self.count(&usage, config.model.as_str(), config)
    }

    /// Add the cost of a call of the model `asked`. An error when the cost cap of the
    /// Work is reached.
    fn count(&mut self, usage: &Usage, asked: &str, config: &ImplementerConfig) -> Result<(), ImplementerError> {
        self.input_tokens = self.input_tokens.saturating_add(usage.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(usage.output_tokens);
        self.cost_micros = self.cost_micros.saturating_add(cost_micros(
            priced_model(usage.model.as_deref(), asked),
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_creation_input_tokens,
            usage.cache_read_input_tokens,
        ));
        debug!(
            work_input_tokens = self.input_tokens,
            work_output_tokens = self.output_tokens,
            work_cost_usd = self.cost_micros as f64 / MICROS_PER_USD,
            "implementer: per-work usage"
        );
        if let Some(reason) = over_work_budget(config.per_work_cost_cap_usd, self.cost_micros) {
            warn!(%reason, "per-work budget exceeded; escalating");
            return Err(ImplementerError::ended(FailureCause::CostCap, reason));
        }
        Ok(())
    }
}
