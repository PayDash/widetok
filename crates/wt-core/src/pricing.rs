//! Token pricing: bundled offline snapshot, optional LiteLLM cache, overrides.
//! Prices are USD per 1M tokens, which equals micro-USD per token.

use crate::canonical_model;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    const fn new(input: f64, output: f64, cache_read: f64, cache_write: f64) -> Self {
        Price {
            input,
            output,
            cache_read,
            cache_write,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Pricing {
    /// canonical model name -> price per 1M tokens
    pub models: HashMap<String, Price>,
}

const BUNDLED: &[(&str, Price)] = &[
    ("claude-opus-4", Price::new(15.0, 75.0, 1.5, 18.75)),
    ("claude-sonnet-4", Price::new(3.0, 15.0, 0.3, 3.75)),
    ("claude-haiku-4", Price::new(1.0, 5.0, 0.1, 1.25)),
    ("claude-3-5-haiku", Price::new(0.8, 4.0, 0.08, 1.0)),
    ("claude-3-5-sonnet", Price::new(3.0, 15.0, 0.3, 3.75)),
    ("gpt-6.1-sol", Price::new(2.0, 10.0, 0.1, 0.0)),
    ("gpt-6.2-sol", Price::new(2.0, 10.0, 0.1, 0.0)),
    ("gpt-5-codex", Price::new(1.25, 10.0, 0.125, 0.0)),
    ("gpt-5", Price::new(1.25, 10.0, 0.125, 0.0)),
    ("gpt-4.1", Price::new(2.0, 8.0, 0.5, 0.0)),
    ("gpt-4o", Price::new(2.5, 10.0, 1.25, 0.0)),
    ("o4-mini", Price::new(1.1, 4.4, 0.275, 0.0)),
    ("o3", Price::new(2.0, 8.0, 0.5, 0.0)),
    ("gemini-2.5-pro", Price::new(1.25, 10.0, 0.31, 0.0)),
    ("gemini-2.5-flash", Price::new(0.3, 2.5, 0.075, 0.0)),
    ("glm-5", Price::new(0.6, 2.2, 0.06, 0.0)),
    ("glm-4.6", Price::new(0.6, 2.2, 0.11, 0.0)),
    ("deepseek-v3", Price::new(0.27, 1.1, 0.07, 0.0)),
    ("deepseek-chat", Price::new(0.27, 1.1, 0.07, 0.0)),
    ("deepseek-reasoner", Price::new(0.55, 2.19, 0.14, 0.0)),
    ("kimi-k2", Price::new(0.6, 2.5, 0.15, 0.0)),
    ("qwen3", Price::new(0.3, 1.2, 0.05, 0.0)),
    ("grok-4", Price::new(3.0, 15.0, 0.75, 0.0)),
    ("grok-code", Price::new(0.2, 1.5, 0.02, 0.0)),
];

impl Pricing {
    pub fn bundled() -> Self {
        let mut models = HashMap::new();
        for (name, price) in BUNDLED {
            models.insert((*name).to_string(), *price);
        }
        Pricing { models }
    }

    pub fn load_cache(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut p: Pricing = serde_json::from_str(&text).ok()?;
        for (name, price) in BUNDLED {
            p.models.entry((*name).to_string()).or_insert(*price);
        }
        Some(p)
    }

    pub fn save_cache(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// Parses LiteLLM's `model_prices_and_context_window.json` into the compact cache form.
    pub fn from_litellm_json(raw: &str) -> Result<Self, serde_json::Error> {
        let root: serde_json::Value = serde_json::from_str(raw)?;
        let mut models = HashMap::new();
        if let Some(obj) = root.as_object() {
            for (name, v) in obj {
                let Some(o) = v.as_object() else { continue };
                let Some(input) = o.get("input_cost_per_token").and_then(|x| x.as_f64()) else {
                    continue;
                };
                let output = o
                    .get("output_cost_per_token")
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0);
                let cr = o
                    .get("cache_read_input_token_cost")
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0);
                let cw = o
                    .get("cache_creation_input_token_cost")
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0);
                models.insert(
                    canonical_model(name),
                    Price {
                        input: input * 1e6,
                        output: output * 1e6,
                        cache_read: cr * 1e6,
                        cache_write: cw * 1e6,
                    },
                );
            }
        }
        Ok(Pricing { models })
    }

    fn lookup(&self, raw: &str) -> Option<Price> {
        let m = canonical_model(raw);
        let m = m.split_whitespace().next().unwrap_or(&m);
        if let Some(p) = self.models.get(m) {
            return Some(*p);
        }
        // provider-prefixed ids: openrouter/anthropic/claude-...
        let suffix = m.rsplit('/').next()?;
        if suffix != m
            && let Some(p) = self.models.get(suffix)
        {
            return Some(*p);
        }
        // longest known prefix wins, so gpt-5-codex beats gpt-5
        let mut best: Option<(&str, Price)> = None;
        for candidate in [m, suffix] {
            for (key, price) in &self.models {
                if candidate.starts_with(key.as_str())
                    && candidate
                        .as_bytes()
                        .get(key.len())
                        .is_none_or(|b| matches!(b, b'-' | b'_' | b'.' | b'@' | b':' | b'['))
                    && best.is_none_or(|(k, _)| key.len() > k.len())
                {
                    best = Some((key.as_str(), *price));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// Returns None when nothing is known (record is stored as `unpriced`).
    pub fn cost_micros(
        &self,
        raw_model: &str,
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
    ) -> Option<i64> {
        let m = canonical_model(raw_model);
        if m.contains("free") {
            return Some(0);
        }
        let p = self.lookup(&m)?;
        let micros = input as f64 * p.input
            + output as f64 * p.output
            + cache_read as f64 * p.cache_read
            + cache_write as f64 * p.cache_write;
        Some(micros.round() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_models_cost_zero() {
        let p = Pricing::bundled();
        assert_eq!(
            p.cost_micros("glm-5.3-flash-free", 1_000_000, 500_000, 0, 0),
            Some(0)
        );
        assert_eq!(
            p.cost_micros("opencode/deepseek-v4.1-flash-free", 10, 10, 0, 0),
            Some(0)
        );
    }

    #[test]
    fn bundled_price_math_is_micro_usd() {
        let p = Pricing::bundled();
        // gpt-5-codex: 1.25 in / 10 out per 1M
        let c = p
            .cost_micros("gpt-5-codex", 1_000_000, 1_000_000, 0, 0)
            .unwrap();
        assert_eq!(c, 11_250_000);
        // cached input uses cache_read rate
        let c = p.cost_micros("gpt-5-codex", 0, 0, 1_000_000, 0).unwrap();
        assert_eq!(c, 125_000);
    }

    #[test]
    fn longest_prefix_wins() {
        let p = Pricing::bundled();
        assert_eq!(p.cost_micros("gpt-5", 1_000_000, 0, 0, 0), Some(1_250_000));
        assert_eq!(
            p.cost_micros("gpt-5-codex", 1_000_000, 0, 0, 0),
            Some(1_250_000)
        );
        assert_eq!(
            p.cost_micros("gpt-5-mini", 1_000_000, 0, 0, 0),
            Some(1_250_000)
        );
        assert_eq!(p.cost_micros("totally-unknown", 10, 10, 0, 0), None);
    }

    #[test]
    fn litellm_json_parses_per_token_costs() {
        let raw = r#"{
            "claude-sonnet-4-5": {"input_cost_per_token": 0.000003, "output_cost_per_token": 0.000015, "cache_read_input_token_cost": 0.0000003},
            "sample_spec": {"input_cost_per_token": 0.0}
        }"#;
        let p = Pricing::from_litellm_json(raw).unwrap();
        let c = p
            .cost_micros("claude-sonnet-4-5", 1_000_000, 0, 0, 0)
            .unwrap();
        assert_eq!(c, 3_000_000);
    }
}
