//! Per-model rate table for the LLM cost line in the per-process digest.
//!
//! Rates stored as **U.S. micro-dollars per 1M tokens** so the rest of
//! the digest math stays in `u64`. A `None` lookup means "model not in
//! table"; the caller should record the cost as zero and emit a
//! `debug!` so a future reader can update the table.
//!
//! Sourced from Anthropic's published pricing page; the digest body
//! includes a footnote `(rates as of <date>)` so a stale entry is
//! self-evident in the rendered file. An update changes the rates and
//! [`RATES_AS_OF`].

/// The `data_version` of <https://tatari-tv.github.io/clyde/pricing.json> that the table
/// was last compared with.
pub const RATES_AS_OF: &str = "2026-12-22";

/// Per-1M-token rate in U.S. micro-dollars (`u64`). Storing micros
/// keeps every downstream multiplication / addition in integer space;
/// the digest renderer divides once, at the end, to format dollars.
#[derive(Debug, Clone, Copy)]
pub struct ModelRate {
    pub input_per_million_micros: u64,
    pub output_per_million_micros: u64,
    /// Cache-write rate is typically 1.25x input; cache-read is
    /// typically 0.1x input. Stored as full per-1M micros rather than
    /// as a multiplier so the table is grep-able.
    pub cache_write_per_million_micros: u64,
    pub cache_read_per_million_micros: u64,
}

/// Look up a rate by concrete model id (e.g. `claude-opus-4-7`,
/// `claude-sonnet-4-6`, `claude-haiku-4-5-20251001`).
///
/// The API can answer with the dated form of an id, which has the same price.
///
/// Rates as of [`RATES_AS_OF`].
pub fn rate_for(model: &str) -> Option<ModelRate> {
    match undated(model) {
        "claude-opus-5-6" => Some(ModelRate {
            input_per_million_micros: 4_000_000,
            output_per_million_micros: 20_000_000,
            cache_write_per_million_micros: 5_000_000,
            cache_read_per_million_micros: 200_000,
        }),
        "claude-sonnet-5-6" => Some(ModelRate {
            input_per_million_micros: 2_000_000,
            output_per_million_micros: 10_000_000,
            cache_write_per_million_micros: 2_500_000,
            cache_read_per_million_micros: 100_000,
        }),
        "claude-haiku-5-5" => Some(ModelRate {
            input_per_million_micros: 100_000,
            output_per_million_micros: 500_000,
            cache_write_per_million_micros: 125_000,
            cache_read_per_million_micros: 10_000,
        }),
        "claude-opus-4-7" => Some(ModelRate {
            input_per_million_micros: 5_000_000,
            output_per_million_micros: 25_000_000,
            cache_write_per_million_micros: 6_250_000,
            cache_read_per_million_micros: 500_000,
        }),
        "claude-sonnet-4-6" => Some(ModelRate {
            input_per_million_micros: 3_000_000,
            output_per_million_micros: 15_000_000,
            cache_write_per_million_micros: 3_750_000,
            cache_read_per_million_micros: 300_000,
        }),
        "claude-haiku-4-5" => Some(ModelRate {
            input_per_million_micros: 1_000_000,
            output_per_million_micros: 5_000_000,
            cache_write_per_million_micros: 1_250_000,
            cache_read_per_million_micros: 100_000,
        }),
        _ => None,
    }
}

/// `model` without the date at its end, as in `claude-haiku-4-5-20251001`.
fn undated(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((id, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => id,
        _ => model,
    }
}

/// The model that a call is priced by: the one that answered, and when its name has
/// no price, the one that was asked. A call that counts as free would lift every cap.
pub fn priced_model<'a>(answered: Option<&'a str>, asked: &'a str) -> &'a str {
    answered.filter(|model| rate_for(model).is_some()).unwrap_or(asked)
}

/// Compute the U.S. micro-dollar cost of one LLM call given the model
/// and the four per-call usage counts. Unknown models return 0.
pub fn cost_micros(
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_write_tokens: u64,
    cache_read_tokens: u64,
) -> u64 {
    let Some(rate) = rate_for(model) else {
        return 0;
    };
    // Each multiplication can overflow if a single call somehow
    // burned > 1.2e10 tokens; saturating math protects the digest from
    // a meaningless "cost: 18.4 quintillion dollars" rendered line.
    let input = (input_tokens.saturating_mul(rate.input_per_million_micros)) / 1_000_000;
    let output = (output_tokens.saturating_mul(rate.output_per_million_micros)) / 1_000_000;
    let cache_w = (cache_write_tokens.saturating_mul(rate.cache_write_per_million_micros)) / 1_000_000;
    let cache_r = (cache_read_tokens.saturating_mul(rate.cache_read_per_million_micros)) / 1_000_000;
    input
        .saturating_add(output)
        .saturating_add(cache_w)
        .saturating_add(cache_r)
}

/// Format a `u64` micro-dollar amount as `$X.XX` (always two decimal places).
pub fn format_dollars(micros: u64) -> String {
    let dollars = micros / 1_000_000;
    let cents = (micros % 1_000_000) / 10_000;
    format!("${}.{:02}", dollars, cents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_models_return_a_rate() {
        assert!(rate_for("claude-opus-4-7").is_some());
        assert!(rate_for("claude-sonnet-4-6").is_some());
        assert!(rate_for("claude-haiku-4-5-20251001").is_some());
    }

    #[test]
    fn only_a_date_may_follow_the_id_of_a_priced_model() {
        for (dated, id) in [
            ("claude-sonnet-4-6-20260115", "claude-sonnet-4-6"),
            ("claude-opus-5-6-20261101", "claude-opus-5-6"),
        ] {
            assert_eq!(
                cost_micros(dated, 1_000, 1_000, 0, 0),
                cost_micros(id, 1_000, 1_000, 0, 0)
            );
            assert!(cost_micros(dated, 1_000, 1_000, 0, 0) > 0, "{dated}");
        }
        for invented in [
            "claude-haiku-4-50",
            "claude-haiku-4-5-2025",
            "claude-haiku-4-5-latest-1",
        ] {
            assert!(rate_for(invented).is_none(), "{invented}");
        }
    }

    #[test]
    fn a_call_is_priced_by_the_model_that_was_asked_when_the_answering_one_has_no_price() {
        let asked = "claude-sonnet-5-6";
        assert_eq!(priced_model(Some("claude-opus-5-6"), asked), "claude-opus-5-6");
        assert_eq!(priced_model(Some("not-a-model"), asked), asked);
        assert_eq!(priced_model(None, asked), asked);
    }

    #[test]
    fn unknown_model_returns_none_and_zero_cost() {
        assert!(rate_for("not-a-model").is_none());
        assert_eq!(cost_micros("not-a-model", 1_000_000, 1_000_000, 0, 0), 0);
    }

    #[test]
    fn cost_micros_basic_input_output() {
        // 1M input tokens at $3/1M = $3 = 3_000_000 micros
        // 1M output tokens at $15/1M = $15 = 15_000_000 micros
        assert_eq!(cost_micros("claude-sonnet-4-6", 1_000_000, 1_000_000, 0, 0), 18_000_000);
    }

    #[test]
    fn cost_micros_includes_cache_columns() {
        // 1M cache_write at $3.75/1M + 1M cache_read at $0.30/1M
        let expected = 3_750_000 + 300_000;
        assert_eq!(cost_micros("claude-sonnet-4-6", 0, 0, 1_000_000, 1_000_000), expected);
    }

    /// Input, output, cache write and cache read, in dollars per 1M tokens.
    #[test]
    fn rates_match_the_price_list() {
        for (model, input, output, cache_write, cache_read) in [
            ("claude-opus-5-6", 4.0, 20.0, 5.0, 0.2),
            ("claude-sonnet-5-6", 2.0, 10.0, 2.5, 0.1),
            ("claude-haiku-5-5", 0.1, 0.5, 0.125, 0.01),
            ("claude-opus-4-7", 5.0, 25.0, 6.25, 0.5),
            ("claude-sonnet-4-6", 3.0, 15.0, 3.75, 0.3),
            ("claude-haiku-4-5-20251001", 1.0, 5.0, 1.25, 0.1),
        ] {
            let dollars = |i, o, w, r| cost_micros(model, i, o, w, r) as f64 / 1_000_000.0;
            let million = 1_000_000;
            assert_eq!(dollars(million, 0, 0, 0), input, "{model} input");
            assert_eq!(dollars(0, million, 0, 0), output, "{model} output");
            assert_eq!(dollars(0, 0, million, 0), cache_write, "{model} cache write");
            assert_eq!(dollars(0, 0, 0, million), cache_read, "{model} cache read");
        }
    }

    #[test]
    fn a_million_tokens_each_way_cost_30_dollars_on_opus_and_6_on_haiku() {
        assert_eq!(cost_micros("claude-opus-4-7", 1_000_000, 1_000_000, 0, 0), 30_000_000);
        assert_eq!(cost_micros("claude-haiku-4-5", 1_000_000, 1_000_000, 0, 0), 6_000_000);
    }

    #[test]
    fn format_dollars_two_decimal_places() {
        assert_eq!(format_dollars(0), "$0.00");
        assert_eq!(format_dollars(15_000), "$0.01");
        assert_eq!(format_dollars(1_000_000), "$1.00");
        assert_eq!(format_dollars(18_750_000), "$18.75");
    }
}
