//! What a call costs at list price. The paid tests share it.

use llm::Usage;
use telemetry::digest::cost::cost_micros;

/// In millionths of a dollar, 0 for a model without a known price.
pub fn price(model: &str, usage: &Usage) -> u64 {
    cost_micros(
        model,
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_read_input_tokens,
    )
}
