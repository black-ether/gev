//! Shared provider usage extraction and aggregation.
//!
//! The research logger and the session's per-turn statistics both read the
//! provider's raw usage object through this one implementation, so the
//! provider field paths cannot drift apart.

/// Sums of provider usage components over one or more rounds.
///
/// A component is `Some` only when at least one contributing usage object
/// reported it. `incomplete` marks an overflow in a logger session total;
/// per-round addition saturates instead.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UsageSums {
    #[serde(skip)]
    incomplete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

fn u64_at(u: &serde_json::Value, paths: &[&str]) -> Option<u64> {
    paths.iter().find_map(|p| u.pointer(p).and_then(|v| v.as_u64()))
}

impl UsageSums {
    /// Extract one round's reported components.
    pub fn from_value(u: &serde_json::Value) -> Self {
        let mut sums = Self::default();
        sums.add(u);
        sums
    }

    /// Add one round's reported components into these sums.
    pub fn add(&mut self, u: &serde_json::Value) {
        fn acc(slot: &mut Option<u64>, v: Option<u64>) {
            if let Some(v) = v {
                *slot = Some(slot.unwrap_or(0).saturating_add(v));
            }
        }
        acc(&mut self.input, u64_at(u, &["/prompt_tokens", "/input_tokens"]));
        acc(
            &mut self.output,
            u64_at(u, &["/completion_tokens", "/output_tokens"]),
        );
        acc(
            &mut self.cache_read,
            u64_at(
                u,
                &[
                    "/prompt_tokens_details/cached_tokens",
                    "/cache_read_input_tokens",
                    "/cached_tokens",
                ],
            ),
        );
        acc(
            &mut self.cache_write,
            u64_at(
                u,
                &[
                    "/cache_creation_input_tokens",
                    "/prompt_tokens_details/cache_creation_tokens",
                    "/cache_write_tokens",
                ],
            ),
        );
        acc(
            &mut self.reasoning,
            u64_at(
                u,
                &["/completion_tokens_details/reasoning_tokens", "/reasoning_tokens"],
            ),
        );
        if let Some(c) = u.get("cost").and_then(|c| c.as_f64()) {
            self.cost = Some(self.cost.unwrap_or(0.0) + c);
        }
    }

    /// Merge another aggregate, checking for overflow in logger session totals.
    pub fn absorb(&mut self, other: &UsageSums) {
        if self.incomplete {
            return;
        }
        let mut failed = other.incomplete;
        let mut acc = |slot: &mut Option<u64>, v: Option<u64>| {
            if let Some(v) = v {
                *slot = slot.unwrap_or(0).checked_add(v);
                failed |= slot.is_none();
            }
        };
        acc(&mut self.input, other.input);
        acc(&mut self.output, other.output);
        acc(&mut self.cache_read, other.cache_read);
        acc(&mut self.cache_write, other.cache_write);
        acc(&mut self.reasoning, other.reasoning);
        if let Some(c) = other.cost {
            let sum = self.cost.unwrap_or(0.0) + c;
            failed |= !sum.is_finite();
            self.cost = Some(sum);
        }
        self.incomplete = failed;
    }

    /// Whether a logger aggregate overflowed and is no longer representable.
    pub fn is_incomplete(&self) -> bool {
        self.incomplete
    }

    /// The sums as a JSON object; a component appears
    /// only when at least one usage object reported it.
    pub fn to_json(&self) -> serde_json::Value {
        if self.incomplete {
            return serde_json::Value::Null;
        }
        let mut o = serde_json::Map::new();
        if let Some(v) = self.input {
            o.insert("input_tokens".into(), v.into());
        }
        if let Some(v) = self.output {
            o.insert("output_tokens".into(), v.into());
        }
        if let Some(v) = self.cache_read {
            o.insert("cache_read_tokens".into(), v.into());
        }
        if let Some(v) = self.cache_write {
            o.insert("cache_write_tokens".into(), v.into());
        }
        if let Some(v) = self.reasoning {
            o.insert("reasoning_tokens".into(), v.into());
        }
        if let Some(v) = self.cost {
            o.insert("cost".into(), serde_json::json!(v));
        }
        serde_json::Value::Object(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_usage_dialects_extract_their_reported_components() {
        let openai = UsageSums::from_value(&json!({
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "prompt_tokens_details": {
                "cached_tokens": 30,
                "cache_creation_tokens": 5
            },
            "completion_tokens_details": {"reasoning_tokens": 7},
            "cost": 0.125
        }));
        assert_eq!(openai.input, Some(100));
        assert_eq!(openai.output, Some(20));
        assert_eq!(openai.cache_read, Some(30));
        assert_eq!(openai.cache_write, Some(5));
        assert_eq!(openai.reasoning, Some(7));
        assert_eq!(openai.cost, Some(0.125));

        let anthropic = UsageSums::from_value(&json!({
            "input_tokens": 80,
            "output_tokens": 10,
            "cache_read_input_tokens": 24,
            "cache_creation_input_tokens": 4
        }));
        assert_eq!(anthropic.input, Some(80));
        assert_eq!(anthropic.output, Some(10));
        assert_eq!(anthropic.cache_read, Some(24));
        assert_eq!(anthropic.cache_write, Some(4));
        assert_eq!(anthropic.reasoning, None);
        assert_eq!(anthropic.cost, None);

        let top_level = UsageSums::from_value(&json!({
            "prompt_tokens": 50,
            "completion_tokens": 5,
            "cached_tokens": 11,
            "cache_write_tokens": 2,
            "reasoning_tokens": 3
        }));
        assert_eq!(top_level.input, Some(50));
        assert_eq!(top_level.output, Some(5));
        assert_eq!(top_level.cache_read, Some(11));
        assert_eq!(top_level.cache_write, Some(2));
        assert_eq!(top_level.reasoning, Some(3));
        assert_eq!(top_level.cost, None);
    }

    #[test]
    fn rounds_sum_reported_components_and_leave_unreported_ones_absent() {
        let mut sums = UsageSums::default();
        sums.add(&json!({"prompt_tokens": 10, "completion_tokens": 4}));
        sums.add(&json!({
            "prompt_tokens": 20,
            "completion_tokens": 6,
            "prompt_tokens_details": {"cached_tokens": 8},
            "completion_tokens_details": {"reasoning_tokens": 2},
            "cost": 0.5
        }));
        assert_eq!(sums.input, Some(30));
        assert_eq!(sums.output, Some(10));
        assert_eq!(sums.cache_read, Some(8));
        assert_eq!(sums.cache_write, None);
        assert_eq!(sums.reasoning, Some(2));
        assert_eq!(sums.cost, Some(0.5));
        let json = sums.to_json();
        assert_eq!(json["input_tokens"], 30);
        assert_eq!(json["output_tokens"], 10);
        assert_eq!(json["cache_read_tokens"], 8);
        assert_eq!(json["reasoning_tokens"], 2);
        assert_eq!(json["cost"], 0.5);
        assert!(json.get("cache_write_tokens").is_none());
    }

    #[test]
    fn usage_sums_round_trip_plain_data_with_absent_components_omitted() {
        let sums = UsageSums::from_value(&json!({
            "input_tokens": 12,
            "output_tokens": 3,
            "cache_read_input_tokens": 4
        }));
        let encoded = serde_json::to_value(&sums).unwrap();
        assert_eq!(encoded["input"], 12);
        assert_eq!(encoded["output"], 3);
        assert_eq!(encoded["cache_read"], 4);
        assert!(encoded.get("cache_write").is_none());
        assert!(encoded.get("reasoning").is_none());
        assert!(encoded.get("cost").is_none());
        let decoded: UsageSums = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, sums);
    }
}
