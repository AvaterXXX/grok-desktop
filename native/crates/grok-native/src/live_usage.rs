//! ACP request spend and context occupancy are separate measurements.
use serde_json::Value;
use crate::usage::{DailyUsage, ModelBucket};

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Measurement {
    pub model: String,
    pub input: Option<f64>, pub output: Option<f64>, pub reasoning: Option<f64>, pub cache: Option<f64>,
    pub total: Option<f64>, pub used: Option<f64>, pub size: Option<f64>, pub duration: Option<f64>,
}
impl Measurement {
    /// Match paintTurnCost: only transport-reported model time may produce tok/s.
    pub fn footer(&self) -> (String, String) {
        let family = crate::model_info::model_family_of(&self.model);
        let model = if family == "unknown" { &self.model } else { &family };
        let label = model.strip_prefix("grok-").map(|name| format!("Grok {}", name.replace("-fast", " Fast"))).unwrap_or_else(|| model.clone());
        let mut bits = vec![label];
        if let Some(total) = self.total.filter(|value| *value > 0.) { bits.push(crate::usage::format_tokens(total)); }
        for (label, value) in [("入", self.input), ("出", self.output), ("缓存", self.cache), ("推理", self.reasoning)] {
            if let Some(value) = value.filter(|value| *value > 0.) { bits.push(format!("{label} {}", crate::usage::format_tokens(value))); }
        }
        let speed = self.duration.filter(|ms| *ms > 0.).map(|ms| crate::usage::format_speed((self.output.unwrap_or(0.) + self.reasoning.unwrap_or(0.)) / (ms / 1000.))).unwrap_or_default();
        if !speed.is_empty() { bits.push(format!("⚡ {speed}")); }
        let input = self.input.map(Value::from); let output = self.output.map(Value::from);
        let cache = self.cache.map(Value::from); let reasoning = self.reasoning.map(Value::from);
        if let Some(usd) = crate::model_info::estimate_api_usd(&self.model, input.as_ref(), output.as_ref(), cache.as_ref(), reasoning.as_ref(), input.as_ref()) {
            let money = crate::usage::format_usd(usd); if !money.is_empty() { bits.push(format!("约 {money}")); }
        }
        let mut tip = crate::model_info::api_rates_for_model(&self.model, self.input.unwrap_or(0.)).map(|rate|
            format!("{} 标价估算：未缓存入 ${}/M · 缓存 ${}/M · 出 ${}/M{} · 以官方账单为准", rate.name, rate.input, rate.cache, rate.output,
                if rate.long_context { " · 长上下文费率" } else { "" })).unwrap_or_else(|| "此模型费率未知，仅显示 token 用量".into());
        if !speed.is_empty() { tip.push_str(&format!("\n本轮 {speed}（出+推理 token / 模型耗时）")); }
        (bits.join(" · "), tip)
    }
}
fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str().and_then(|value| value.trim().parse().ok())).filter(|value| value.is_finite() && *value >= 0.)
}
fn field(node: &Value, keys: &[&str], target: &mut Option<f64>) {
    if target.is_none() { *target = keys.iter().find_map(|key| node.get(*key).and_then(number)); }
}
pub fn extract(value: &Value) -> Option<Measurement> {
    fn walk(node: &Value, usage: &mut Measurement, depth: usize) {
        if depth > 4 { return; }
        if let Some(items) = node.as_array() { for item in items { walk(item, usage, depth + 1); } return; }
        if !node.is_object() { return; }
        field(node, &["inputTokens", "input_tokens", "promptTokens", "prompt_tokens"], &mut usage.input);
        field(node, &["outputTokens", "output_tokens", "completionTokens", "completion_tokens"], &mut usage.output);
        field(node, &["reasoningTokens", "reasoning_tokens"], &mut usage.reasoning);
        field(node, &["cacheReadTokens", "cachedTokens", "cached_prompt_tokens", "cache_read_tokens"], &mut usage.cache);
        field(node, &["totalTokens", "total_tokens"], &mut usage.total);
        field(node, &["contextTokensUsed", "context_tokens_used", "used", "tokensUsed"], &mut usage.used);
        field(node, &["contextWindowTokens", "context_window_tokens", "size", "window"], &mut usage.size);
        field(node, &["apiDurationMs", "api_duration_ms", "modelElapsedMs", "model_elapsed_ms"], &mut usage.duration);
        if usage.model.is_empty() { usage.model = node["modelId"].as_str().or_else(|| node["model"].as_str()).unwrap_or("").into(); }
        for key in ["usage", "tokenUsage", "cost", "meta"] { if let Some(value) = node.get(key) { walk(value, usage, depth + 1); } }
    }
    let mut usage = Measurement::default(); walk(value, &mut usage, 0);
    if usage.total.is_none() && (usage.input.is_some() || usage.output.is_some()) {
        usage.total = Some(usage.input.unwrap_or(0.) + usage.output.unwrap_or(0.) + usage.reasoning.unwrap_or(0.));
    }
    (usage.total.is_some() || usage.used.is_some() || usage.size.is_some()).then_some(usage)
}

#[derive(Default)]
pub struct TurnUsage { previous: Option<(String, Measurement)> }
impl TurnUsage {
    pub fn reset(&mut self) { self.previous = None; }
    pub fn latest(&self) -> Option<&Measurement> { self.previous.as_ref().map(|(_, usage)| usage) }
    pub fn delta(&mut self, next: &Measurement) -> ModelBucket {
        if next.input.is_none() && next.output.is_none() && next.reasoning.is_none() && next.cache.is_none() { return ModelBucket::default(); }
        let family = crate::model_info::model_family_of(&next.model);
        let subtract = self.previous.as_ref().filter(|(model, prev)| *model == family && next.total.unwrap_or(0.) >= prev.total.unwrap_or(0.)
            && next.input.unwrap_or(0.) >= prev.input.unwrap_or(0.)).map(|(_, prev)| prev);
        let delta = |next: Option<f64>, previous: Option<f64>| (next.unwrap_or(0.) - previous.unwrap_or(0.)).max(0.);
        let input = delta(next.input, subtract.and_then(|prev| prev.input));
        let output = delta(next.output, subtract.and_then(|prev| prev.output));
        let reasoning = delta(next.reasoning, subtract.and_then(|prev| prev.reasoning));
        let cache = delta(next.cache, subtract.and_then(|prev| prev.cache));
        self.previous = Some((family, next.clone()));
        ModelBucket { tokens: input + output + reasoning, input, output, reasoning, cache }
    }
}

#[derive(Clone)]
pub struct LiveTotals { pub date: String, pub day: DailyUsage, pub recorded: bool }
impl LiveTotals {
    pub fn new(date: String, day: DailyUsage) -> Self { Self { date, day, recorded: false } }
    pub fn add(&mut self, model: &str, parts: &ModelBucket) {
        let today = crate::usage::shanghai_today();
        if self.date != today { self.date = today; self.day = DailyUsage::default(); }
        self.recorded |= parts.tokens > 0. || parts.cache > 0.;
        self.day.tokens += parts.tokens; self.day.input += parts.input; self.day.output += parts.output;
        self.day.reasoning += parts.reasoning; self.day.cache += parts.cache;
        crate::usage::add_by_model(&mut self.day, &crate::model_info::model_family_of(model), parts);
    }
}

#[derive(Clone, Debug, Default)]
pub struct ContextUsage { pub used: f64, pub size: Option<f64>, pub estimated: bool, pub model: String, pub runtime_size: bool }
impl ContextUsage {
    pub fn apply(&mut self, usage: &Measurement, model: &str, model_entry: Option<&Value>) {
        if self.model != model { self.runtime_size = false; self.estimated = true; }
        self.model = model.into();
        if !self.runtime_size { self.size = crate::model_info::model_context_size(model, model_entry); }
        if !usage.model.is_empty() && crate::model_info::model_family_of(&usage.model) != crate::model_info::model_family_of(model) { return; }
        if let Some(used) = usage.used { self.used = used; self.estimated = false; }
        if let Some(size) = usage.size.filter(|size| *size > 0.) { self.size = Some(size); self.runtime_size = true; }
        if !self.runtime_size { self.size = crate::model_info::model_context_size(model, model_entry); }
    }
    pub fn from_session(dir: &std::path::Path, model: &str, chars: usize, model_entry: Option<&Value>) -> Self {
        let mut result = Self { used: (chars as f64 / 4.).ceil(), estimated: true, model: model.into(), ..Default::default() };
        let raw = std::fs::read_to_string(dir.join("signals.json")).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
        result.apply(&raw.as_ref().and_then(extract).unwrap_or_default(), model, model_entry); result
    }
}

/// A zero preference means no window was chosen. Only an explicit 500K
/// preference may opt a dual-window model into long context.
pub const CONTEXT_CAP_256K: u64 = 256_000;
pub const CONTEXT_WINDOW_500K: u64 = 500_000;
/// Compact once measured usage reaches this size, while the prompt is still under the selected cap.
pub const CONTEXT_CAP_256K_COMPACT_AT: f64 = 230_400.;

pub fn normalize_context_cap(value: u64) -> u64 {
    match value {
        CONTEXT_CAP_256K | CONTEXT_WINDOW_500K => value,
        _ => 0,
    }
}

pub fn should_auto_compact(cap: u64, used: f64, latched: bool, busy: bool) -> bool {
    cap == CONTEXT_CAP_256K && used.is_finite() && used >= CONTEXT_CAP_256K_COMPACT_AT && !latched && !busy
}

/// Stay latched after an automatic compact until measured usage falls back under the line.
pub fn auto_compact_latched(cap: u64, used: f64, latched: bool) -> bool {
    cap == CONTEXT_CAP_256K && used.is_finite() && used >= CONTEXT_CAP_256K_COMPACT_AT && latched
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn spend_does_not_become_context_and_duplicate_turn_reports_do_not_add_twice() {
        let first = extract(&json!({"usage":{"input_tokens":100,"output_tokens":10,"reasoning_tokens":5},"model":"grok-4.7"})).unwrap();
        assert_eq!(first.total, Some(115.)); assert_eq!(first.used, None);
        let mut tracker = TurnUsage::default(); assert_eq!(tracker.delta(&first).tokens, 115.);
        assert_eq!(tracker.delta(&first).tokens, 0.);
        tracker.reset(); assert_eq!(tracker.delta(&first).tokens, 115.);
        let mut context = ContextUsage::default(); context.apply(&first, "grok-4.7", None);
        assert_eq!(context.used, 0.);
        context.apply(&extract(&json!({"used":200,"size":300000})).unwrap(), "grok-4.7", None);
        assert_eq!(context.used, 200.); assert_eq!(context.size, Some(300000.));
        context.apply(&first, "grok-4.7-fast", None); assert!(!context.runtime_size);
        assert!(!first.footer().0.contains("tok/s"));
        let measured = Measurement { duration: Some(1500.), ..first.clone() };
        assert!(measured.footer().0.contains("10.0 tok/s"));
        assert!(measured.footer().0.contains("约 $"));
        assert!(!Measurement { model: "unknown-model".into(), ..measured }.footer().0.contains("约 $"));
    }

    #[test]
    fn auto_compact_starts_near_256k_and_does_not_repeat_until_usage_drops() {
        assert!(!should_auto_compact(0, 240_000., false, false));
        assert!(!should_auto_compact(CONTEXT_WINDOW_500K, 240_000., false, false));
        assert!(!should_auto_compact(CONTEXT_CAP_256K, CONTEXT_CAP_256K_COMPACT_AT - 1., false, false));
        assert!(should_auto_compact(CONTEXT_CAP_256K, CONTEXT_CAP_256K_COMPACT_AT, false, false));
        assert!(!should_auto_compact(CONTEXT_CAP_256K, 240_000., false, true));
        assert!(!should_auto_compact(CONTEXT_CAP_256K, 240_000., true, false));
        assert!(!auto_compact_latched(CONTEXT_CAP_256K, 100_000., true));
        assert!(auto_compact_latched(CONTEXT_CAP_256K, CONTEXT_CAP_256K_COMPACT_AT, true));
        assert_eq!(normalize_context_cap(CONTEXT_CAP_256K), CONTEXT_CAP_256K);
        assert_eq!(normalize_context_cap(CONTEXT_WINDOW_500K), CONTEXT_WINDOW_500K);
        assert_eq!(normalize_context_cap(200_000), 0);
    }
}
