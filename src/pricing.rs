//! Turn one assistant message's usage into a Tally, pricing it where the
//! provider or the catalog allows.

use crate::catalog::Catalog;
use crate::tally::{CostMode, Tally};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cache_write_1h: Option<u64>,
    pub total_tokens: u64,
    pub cost: f64,
}

fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|n| n as f64))
        .filter(|n| n.is_finite())
}

fn count(value: Option<&Value>) -> u64 {
    number(value).map(|n| n.max(0.0) as u64).unwrap_or(0)
}

/// Extract the `usage` block of a serialized assistant message.
pub fn usage_from_message(msg: &Value) -> Usage {
    let u = msg.get("usage");
    let input = count(u.and_then(|u| u.get("input")));
    let output = count(u.and_then(|u| u.get("output")));
    let cache_read = count(u.and_then(|u| u.get("cacheRead")));
    let cache_write = count(u.and_then(|u| u.get("cacheWrite")));
    let cache_write_1h = number(u.and_then(|u| u.get("cacheWrite1h")))
        .or_else(|| number(u.and_then(|u| u.get("cacheWrite1H"))))
        .map(|n| n.max(0.0) as u64);
    let total_tokens = number(u.and_then(|u| u.get("totalTokens")))
        .map(|n| n.max(0.0) as u64)
        .filter(|n| *n > 0)
        .unwrap_or(input + output + cache_read + cache_write);
    let cost = number(u.and_then(|u| u.get("cost")).and_then(|c| c.get("total"))).unwrap_or(0.0);
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        cache_write_1h,
        total_tokens,
        cost: if cost.is_finite() { cost } else { 0.0 },
    }
}

pub fn tally_message(msg: &Value, catalog: &Catalog, price_as: Option<&(String, String)>) -> Tally {
    let u = usage_from_message(msg);
    let mut tally = Tally {
        input: u.input,
        output: u.output,
        cache_read: u.cache_read,
        cache_write: u.cache_write,
        tokens: u.total_tokens,
        cost: u.cost,
        cost_mode: CostMode::Known,
    };
    if tally.cost > 0.0 || tally.tokens == 0 {
        return tally;
    }
    let provider = msg.get("provider").and_then(Value::as_str).unwrap_or("");
    let model = msg.get("model").and_then(Value::as_str).unwrap_or("");
    // Tokens but no dollars: either the provider left cost empty for a priced
    // model (use the catalog, as the host does), or the model has zero rates
    // (a subscription bridge: estimate if asked, else unknown).
    if let Some(info) = catalog.find(provider, model) {
        if info.has_positive_rates() {
            tally.cost = info.calculate_cost(&u);
            tally.cost_mode = CostMode::Known;
            return tally;
        }
    }
    if let Some((ref_provider, ref_id)) = price_as {
        if let Some(info) = catalog.find(ref_provider, ref_id) {
            tally.cost = info.calculate_cost(&u);
            tally.cost_mode = CostMode::Estimated;
            return tally;
        }
    }
    tally.cost = 0.0;
    tally.cost_mode = CostMode::Unknown;
    tally
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ModelInfo, Rates};
    use serde_json::json;

    fn msg(provider: &str, model: &str, cost_total: f64, tokens: u64) -> Value {
        json!({
            "kind": "assistant",
            "role": "assistant",
            "provider": provider,
            "model": model,
            "usage": {
                "input": tokens,
                "output": 0,
                "cacheRead": 0,
                "cacheWrite": 0,
                "totalTokens": tokens,
                "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0, "total": cost_total}
            },
            "content": [],
            "stopReason": "stop"
        })
    }

    #[test]
    fn provider_reported_cost_is_known() {
        let catalog = Catalog::default();
        let t = tally_message(&msg("p", "m", 0.41, 1000), &catalog, None);
        assert_eq!(t.cost_mode, CostMode::Known);
        assert!((t.cost - 0.41).abs() < 1e-12);
        assert_eq!(t.tokens, 1000);
    }

    #[test]
    fn zero_tokens_and_zero_cost_is_known_zero() {
        let catalog = Catalog::default();
        let t = tally_message(&msg("p", "m", 0.0, 0), &catalog, None);
        assert_eq!(t.cost_mode, CostMode::Known);
        assert_eq!(t.cost, 0.0);
    }

    #[test]
    fn priced_catalog_model_fills_missing_cost() {
        let mut catalog = Catalog::default();
        catalog.insert(
            "p",
            "m",
            ModelInfo {
                rates: Rates {
                    input: 2.0,
                    output: 0.0,
                    cache_read: 0.0,
                    cache_write: 0.0,
                },
                tiers: Vec::new(),
                context_window: None,
            },
        );
        let t = tally_message(&msg("p", "m", 0.0, 1_000_000), &catalog, None);
        assert_eq!(t.cost_mode, CostMode::Known);
        assert!((t.cost - 2.0).abs() < 1e-9);
    }

    #[test]
    fn price_as_prices_zero_rate_usage_as_estimated() {
        let mut catalog = Catalog::default();
        catalog.insert(
            "ref",
            "cheap",
            ModelInfo {
                rates: Rates {
                    input: 1.0,
                    output: 0.0,
                    cache_read: 0.0,
                    cache_write: 0.0,
                },
                tiers: Vec::new(),
                context_window: None,
            },
        );
        let price_as = ("ref".to_string(), "cheap".to_string());
        let t = tally_message(
            &msg("bridge", "free", 0.0, 1_000_000),
            &catalog,
            Some(&price_as),
        );
        assert_eq!(t.cost_mode, CostMode::Estimated);
        assert!((t.cost - 1.0).abs() < 1e-9);
    }

    #[test]
    fn unknown_when_no_cost_and_no_rate_source() {
        let t = tally_message(&msg("bridge", "free", 0.0, 100), &Catalog::default(), None);
        assert_eq!(t.cost_mode, CostMode::Unknown);
        assert_eq!(t.cost, 0.0);
    }
}
