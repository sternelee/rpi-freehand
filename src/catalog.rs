//! A small read-only view of the model catalog in `models.json` (agent home):
//! rates for `PRICE_AS` estimates, rates for token-only providers whose cost
//! fields are empty, and the context window shown in the meter.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tier {
    pub input_tokens_above: i64,
    pub rates: Rates,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelInfo {
    pub rates: Rates,
    pub tiers: Vec<Tier>,
    pub context_window: Option<u64>,
}

impl ModelInfo {
    pub fn has_positive_rates(&self) -> bool {
        self.rates.input > 0.0 || self.rates.output > 0.0
    }

    /// Cost of one request's usage under these rates, mirroring rpi-ai's
    /// tiered calculator (including the 2x input rate for 1h cache writes).
    pub fn calculate_cost(&self, usage: &crate::pricing::Usage) -> f64 {
        let input_tokens = usage.input as i64 + usage.cache_read as i64 + usage.cache_write as i64;
        let mut rates = self.rates;
        let mut matched_threshold = -1i64;
        for tier in &self.tiers {
            if input_tokens > tier.input_tokens_above && tier.input_tokens_above > matched_threshold
            {
                rates = tier.rates;
                matched_threshold = tier.input_tokens_above;
            }
        }
        let long_write = usage.cache_write_1h.unwrap_or(0).min(usage.cache_write);
        let short_write = usage.cache_write.saturating_sub(long_write);
        let input_cost = (rates.input / 1_000_000.0) * usage.input as f64;
        let output_cost = (rates.output / 1_000_000.0) * usage.output as f64;
        let cache_read_cost = (rates.cache_read / 1_000_000.0) * usage.cache_read as f64;
        let cache_write_cost = (rates.cache_write * short_write as f64
            + rates.input * 2.0 * long_write as f64)
            / 1_000_000.0;
        input_cost + output_cost + cache_read_cost + cache_write_cost
    }
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    models: HashMap<(String, String), ModelInfo>,
}

impl Catalog {
    pub fn from_value(root: &Value) -> Self {
        let mut models = HashMap::new();
        let Some(providers) = root.get("providers").and_then(Value::as_object) else {
            return Self { models };
        };
        for (provider, entry) in providers {
            let Some(list) = entry.get("models").and_then(Value::as_array) else {
                continue;
            };
            for model in list {
                let Some(id) = model.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if id.is_empty() {
                    continue;
                }
                let info = parse_model(model);
                models.insert((provider.clone(), id.to_string()), info);
            }
        }
        Self { models }
    }

    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(value) => Self::from_value(&value),
                Err(_) => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    /// Load the agent home's `models.json` (and the legacy flat location).
    pub fn load_process() -> Self {
        let mut catalog = Self::default();
        for path in candidate_paths() {
            if !path.is_file() {
                continue;
            }
            let loaded = Self::load(&path);
            for (key, value) in loaded.models {
                catalog.models.entry(key).or_insert(value);
            }
        }
        catalog
    }

    pub fn find(&self, provider: &str, id: &str) -> Option<&ModelInfo> {
        self.models.get(&(provider.to_string(), id.to_string()))
    }

    #[cfg(test)]
    pub fn insert(&mut self, provider: &str, id: &str, info: ModelInfo) {
        self.models
            .insert((provider.to_string(), id.to_string()), info);
    }
}

fn candidate_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let agent_dir = std::env::var_os("RPI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".rpi/agent")));
    if let Some(dir) = agent_dir {
        paths.push(dir.join("models.json"));
    }
    if let Some(home) = home {
        paths.push(home.join(".rpi/models.json"));
    }
    paths
}

fn parse_model(model: &Value) -> ModelInfo {
    let cost = model.get("cost");
    let base_rates = cost.map(parse_rates).unwrap_or_default();
    let tiers = cost
        .and_then(|c| c.get("tiers"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|tier| {
                    let above = tier.get("inputTokensAbove").and_then(as_i64).unwrap_or(-1);
                    Tier {
                        input_tokens_above: above,
                        rates: parse_rates(tier),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let context_window = model
        .get("contextWindow")
        .and_then(as_u64)
        .or_else(|| model.get("context_window").and_then(as_u64));
    ModelInfo {
        rates: base_rates,
        tiers,
        context_window,
    }
}

fn parse_rates(value: &Value) -> Rates {
    let get = |name: &str| -> f64 {
        value
            .get(name)
            .and_then(as_f64)
            .filter(|n| n.is_finite())
            .unwrap_or(0.0)
    };
    Rates {
        input: get("input"),
        output: get("output"),
        cache_read: get("cacheRead").max(get("cache_read")),
        cache_write: get("cacheWrite").max(get("cache_write")),
    }
}

fn as_f64(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_i64().map(|n| n as f64))
}

fn as_i64(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().map(|n| n as i64))
}

fn as_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::Usage;
    use serde_json::json;

    fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Usage {
        Usage {
            input,
            output,
            cache_read,
            cache_write,
            cache_write_1h: None,
            total_tokens: input + output + cache_read + cache_write,
            cost: 0.0,
        }
    }

    #[test]
    fn parses_providers_models_rates_and_window() {
        let root = json!({
            "providers": {
                "magpie": {
                    "models": [{
                        "id": "auto/glm-5.3-flash",
                        "contextWindow": 1048576,
                        "cost": {
                            "input": 0.11952,
                            "output": 0.41831,
                            "cacheRead": 0.03436,
                            "cacheWrite": 0
                        }
                    }]
                }
            }
        });
        let catalog = Catalog::from_value(&root);
        let info = catalog.find("magpie", "auto/glm-5.3-flash").unwrap();
        assert_eq!(info.context_window, Some(1048576));
        assert!((info.rates.input - 0.11952).abs() < 1e-12);
        assert!(info.has_positive_rates());
        // 1M input tokens at 0.11952 $/Mtok.
        let cost = info.calculate_cost(&Usage {
            input: 1_000_000,
            ..usage(0, 0, 0, 0)
        });
        assert!((cost - 0.11952).abs() < 1e-9);
        assert!(catalog.find("magpie", "missing").is_none());
    }

    #[test]
    fn tiered_rates_apply_above_threshold() {
        let root = json!({
            "providers": {
                "p": {
                    "models": [{
                        "id": "m",
                        "cost": {
                            "input": 1.0,
                            "output": 2.0,
                            "cacheRead": 0.1,
                            "cacheWrite": 1.25,
                            "tiers": [{
                                "inputTokensAbove": 1000,
                                "input": 2.0,
                                "output": 4.0,
                                "cacheRead": 0.2,
                                "cacheWrite": 2.5
                            }]
                        }
                    }]
                }
            }
        });
        let info = Catalog::from_value(&root).find("p", "m").cloned().unwrap();
        assert_eq!(info.tiers.len(), 1);
        let under = info.calculate_cost(&usage(1000, 1_000_000, 0, 0));
        // input_tokens 1000 is not > 1000, so base rates apply to output.
        assert!((under - (1000.0 * 1.0 / 1e6 + 1_000_000.0 * 2.0 / 1e6)).abs() < 1e-9);
        let over = info.calculate_cost(&usage(1001, 1_000_000, 0, 0));
        assert!((over - (1001.0 * 2.0 / 1e6 + 1_000_000.0 * 4.0 / 1e6)).abs() < 1e-9);
    }

    #[test]
    fn long_cache_write_is_charged_twice_input_rate() {
        let info = ModelInfo {
            rates: Rates {
                input: 5.0,
                output: 25.0,
                cache_read: 0.5,
                cache_write: 6.25,
            },
            tiers: Vec::new(),
            context_window: None,
        };
        let cost = info.calculate_cost(&Usage {
            cache_write: 1_000_000,
            cache_write_1h: Some(400_000),
            ..usage(0, 0, 0, 0)
        });
        let expected = (6.25 * 600_000.0 + 5.0 * 2.0 * 400_000.0) / 1_000_000.0;
        assert!((cost - expected).abs() < 1e-9);
    }
}
