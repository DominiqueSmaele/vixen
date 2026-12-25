//! What a request cost, for providers whose prices Vixen knows. OpenRouter reports the cost
//! of each request itself; Anthropic's API doesn't, so its list prices are kept here. Other
//! providers show tokens only: a price list Vixen can't keep current would mislead.

use crate::agents::stream::Tokens;

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Price {
    input: f64,
    output: f64,
    cache_read: f64,
}

/// Anthropic's list prices, as of December 2026. Matched by the first marker the model id
/// contains, so a more specific marker comes before a shorter one ("opus-5-5" before "opus-5").
const ANTHROPIC: &[(&[&str], Price)] = &[
    (&["fable-5-2", "mythos-5-2"], Price { input: 8.0, output: 40.0, cache_read: 0.20 }),
    (&["fable-5-1", "mythos-5-1"], Price { input: 10.0, output: 50.0, cache_read: 0.25 }),
    (&["fable-5", "mythos-5"], Price { input: 10.0, output: 50.0, cache_read: 1.0 }),
    (&["opus-5-6", "opus-5-5"], Price { input: 4.0, output: 20.0, cache_read: 0.20 }),
    (&["opus-5", "opus-4-8", "opus-4-7", "opus-4-6", "opus-4-5"], Price { input: 5.0, output: 25.0, cache_read: 0.50 }),
    (&["opus-4", "claude-3-opus"], Price { input: 15.0, output: 75.0, cache_read: 1.50 }),
    (&["sonnet-5-6", "sonnet-5-5"], Price { input: 2.0, output: 10.0, cache_read: 0.10 }),
    (&["sonnet-5"], Price { input: 2.0, output: 10.0, cache_read: 0.20 }),
    (&["sonnet-4", "3-7-sonnet", "3-5-sonnet"], Price { input: 3.0, output: 15.0, cache_read: 0.30 }),
    (&["haiku-5-5"], Price { input: 0.10, output: 0.50, cache_read: 0.01 }),
    (&["haiku-4-5"], Price { input: 1.0, output: 5.0, cache_read: 0.10 }),
    (&["3-5-haiku"], Price { input: 0.80, output: 4.0, cache_read: 0.08 }),
    (&["3-haiku"], Price { input: 0.25, output: 1.25, cache_read: 0.03 }),
];

/// Claude Haiku 5.5 costs more for a request past this many input tokens.
const HAIKU_LONG_PROMPT: u64 = 100_000;
const HAIKU_LONG: Price = Price { input: 0.50, output: 2.50, cache_read: 0.05 };

/// Writing to Anthropic's cache (five-minute lifetime) costs a quarter more than plain input.
const CACHE_WRITE: f64 = 1.25;

/// The cost of one request in US dollars, if Vixen knows the provider's prices.
pub fn cost(kind: &str, model: &str, tokens: &Tokens) -> Option<f64> {
    if kind != "anthropic" {
        return None;
    }
    let model = model.to_ascii_lowercase();
    let mut price = ANTHROPIC.iter().find(|(markers, _)| markers.iter().any(|marker| model.contains(marker)))?.1;
    if model.contains("haiku-5-5") && tokens.prompt() > HAIKU_LONG_PROMPT {
        price = HAIKU_LONG;
    }
    #[expect(clippy::cast_precision_loss, reason = "token counts stay far below 2^52")]
    let millions = |count: u64| count as f64 / 1_000_000.0;
    Some(
        millions(tokens.input) * price.input
            + millions(tokens.cache_write) * price.input * CACHE_WRITE
            + millions(tokens.cache_read) * price.cache_read
            + millions(tokens.output) * price.output,
    )
}

/// Writing to the cache for an hour, as Claude Code may, costs twice as much as plain input.
const HOUR_CACHE_WRITE: f64 = 2.0;

/// What a Claude request cost, from its `usage` as Anthropic's API reports it, where Vixen knows
/// the model's price.
pub fn claude_request(model: &str, usage: &serde_json::Value) -> Option<f64> {
    let hour = Tokens { input: usage["cache_creation"]["ephemeral_1h_input_tokens"].as_u64().unwrap_or(0), ..Tokens::default() };
    let longer = cost("anthropic", model, &hour)? * (HOUR_CACHE_WRITE - CACHE_WRITE);
    Some(cost("anthropic", model, &Tokens::from_anthropic(usage))? + longer + web_searches(usage))
}

/// What Anthropic charges for one search its own web search tool makes: $10 per thousand.
const WEB_SEARCH: f64 = 0.01;

/// The cost of the web searches Anthropic's own tool made for a request, from its `usage`.
pub fn web_searches(usage: &serde_json::Value) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "search counts stay far below 2^52")]
    let searches = usage["server_tool_use"]["web_search_requests"].as_u64().unwrap_or(0) as f64;
    searches * WEB_SEARCH
}

/// What a model charges for a token of input, in US dollars, where Vixen knows its list price:
/// what a file read into its context would have cost. Matched by the model id alone, so a Claude
/// model through Claude Code or another provider counts too.
pub fn input_per_token(model: &str) -> Option<f64> {
    let model = model.to_ascii_lowercase();
    let price = ANTHROPIC.iter().find(|(markers, _)| markers.iter().any(|marker| model.contains(marker)))?.1;
    Some(price.input / 1_000_000.0)
}

/// What a model charges for a token of input it reads back from its cache, as `input_per_token`.
pub fn cached_per_token(model: &str) -> Option<f64> {
    let model = model.to_ascii_lowercase();
    let price = ANTHROPIC.iter().find(|(markers, _)| markers.iter().any(|marker| model.contains(marker)))?.1;
    Some(price.cache_read / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: u64, cache_read: u64, cache_write: u64, output: u64) -> Tokens {
        Tokens { input, cache_read, cache_write, output }
    }

    #[test]
    fn prices_each_kind_of_token() {
        let cost = cost("anthropic", "claude-opus-5-5", &tokens(1_000_000, 1_000_000, 1_000_000, 1_000_000)).unwrap();
        assert!((cost - (4.0 + 0.20 + 5.0 + 20.0)).abs() < 1e-9, "{cost}");
    }

    #[test]
    fn the_more_specific_model_wins() {
        let million_out = tokens(0, 0, 0, 1_000_000);
        assert_eq!(cost("anthropic", "claude-opus-5-5", &million_out), Some(20.0));
        assert_eq!(cost("anthropic", "claude-opus-5-6", &million_out), Some(20.0));
        assert_eq!(cost("anthropic", "claude-opus-5", &million_out), Some(25.0));
        let million_cached = tokens(0, 1_000_000, 0, 0);
        assert_eq!(cost("anthropic", "claude-sonnet-5-6", &million_cached), Some(0.10));
        assert_eq!(cost("anthropic", "claude-fable-5-1", &million_cached), Some(0.25));
        assert_eq!(cost("anthropic", "claude-opus-4-1-20250805", &million_out), Some(75.0));
        assert_eq!(cost("anthropic", "claude-opus-4-5-20251101", &million_out), Some(25.0));
        assert_eq!(cost("anthropic", "claude-sonnet-4-20250514", &million_out), Some(15.0));
        assert_eq!(cost("anthropic", "claude-fable-5-2", &million_out), Some(40.0));
        assert_eq!(cost("anthropic", "claude-fable-5-1", &million_out), Some(50.0));
    }

    #[test]
    fn long_haiku_prompts_cost_more() {
        let short = cost("anthropic", "claude-haiku-5-5", &tokens(100_000, 0, 0, 0)).unwrap();
        let long = cost("anthropic", "claude-haiku-5-5", &tokens(200_000, 0, 0, 0)).unwrap();
        assert!((short - 0.01).abs() < 1e-9 && (long - 0.10).abs() < 1e-9, "{short} {long}");
    }

    #[test]
    fn each_web_search_anthropic_makes_costs_a_cent() {
        assert!((web_searches(&serde_json::json!({"input_tokens": 5, "server_tool_use": {"web_search_requests": 3}})) - 0.03).abs() < 1e-12);
        assert!(web_searches(&serde_json::json!({"input_tokens": 5})).abs() < f64::EPSILON, "none made, none charged");
    }

    #[test]
    fn unknown_models_and_other_providers_have_no_price() {
        assert_eq!(cost("anthropic", "some-new-model", &tokens(1, 0, 0, 1)), None);
        assert_eq!(cost("deepseek", "claude-opus-5-5", &tokens(1, 0, 0, 1)), None);
        assert_eq!(cost("openai", "gpt-5", &tokens(1, 0, 0, 1)), None);
    }
}
