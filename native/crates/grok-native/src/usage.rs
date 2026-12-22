//! Port of `src/usage.js`, plus the cache reader `usageFromDesktop` and the
//! token / percent formatters the top bar uses (`renderer/app.js`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use chrono::{Datelike, DateTime, Duration, FixedOffset, Months, NaiveDate, Utc};
use serde_json::{Map, Value};

use crate::model_info;
use crate::time_format::{self, format_quota_reset};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelBucket {
    pub tokens: f64,
    pub input: f64,
    pub output: f64,
    pub reasoning: f64,
    pub cache: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DailyUsage {
    pub tokens: f64,
    pub input: f64,
    pub output: f64,
    pub reasoning: f64,
    pub cache: f64,
    pub by_model: BTreeMap<String, ModelBucket>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedStats {
    pub generated: f64,
    pub ms: f64,
    pub calls: u64,
    pub sessions: u64,
    pub rate: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Billing {
    pub percent: Option<f64>,
    pub reset_at: String,
    pub period_start: String,
    pub reset: String,
    pub subscription_tier: String,
    pub raw: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountUsage {
    pub percent: Option<f64>,
    pub reset: String,
    pub reset_at: String,
    pub subscription_tier: String,
    pub raw: String,
    pub daily_tokens: Option<f64>,
    pub daily_input: f64,
    pub daily_output: f64,
    pub daily_cache: f64,
    pub daily_reasoning: f64,
    pub week_tokens: f64,
    pub week_input: f64,
    pub week_output: f64,
    pub week_cache: f64,
    pub week_reasoning: f64,
    pub week_by_model: BTreeMap<String, ModelBucket>,
    pub week_cache_sample: Option<CacheSample>,
    /// Tokens per Shanghai day, from the `dailyHistory` cache Electron already wrote.
    pub history: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WeekChip {
    pub prefix: String,
    pub details: Option<String>,
    pub hit: Option<(String, String)>,
    pub money: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CacheSample {
    pub input: f64,
    pub cache: f64,
    pub partial: bool,
}

#[derive(Default)]
pub struct LoggedWeek {
    pub totals: DailyUsage,
    pub sample: CacheSample,
    pub covers_start: bool,
}

fn shanghai_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("UTC+8")
}

pub fn shanghai_date(instant: DateTime<Utc>) -> String {
    instant.with_timezone(&shanghai_offset()).format("%Y-%m-%d").to_string()
}

pub fn shanghai_today() -> String {
    shanghai_date(Utc::now())
}

/// JavaScript `Date.toISOString`: millisecond precision and a Z suffix.
pub fn js_iso(instant: DateTime<Utc>) -> String {
    format!("{}.{:03}Z", instant.format("%Y-%m-%dT%H:%M:%S"), instant.timestamp_subsec_millis())
}

fn parse_utc(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(text).ok().map(|value| value.with_timezone(&Utc))
}

pub fn format_reset_zh(iso: &str) -> String {
    if iso.is_empty() {
        return String::new();
    }
    let formatted = format_quota_reset(iso, "zh");
    if formatted.is_empty() { iso.to_string() } else { formatted }
}

fn fixed1(value: f64) -> String {
    let negative = value < 0.0;
    let scaled = (value.abs() * 10.0).round() as i64;
    let whole = scaled / 10;
    let frac = scaled % 10;
    if negative {
        format!("-{whole}.{frac}")
    } else {
        format!("{whole}.{frac}")
    }
}

const TOKENS_PER_BILLION: f64 = 1_000_000_000.0;

pub fn format_tokens(value: f64) -> String {
    if value.is_finite() && value >= TOKENS_PER_BILLION {
        return format!("{}B", fixed1(value / TOKENS_PER_BILLION));
    }
    format_tokens_detail(value)
}

pub fn token_hover(value: f64) -> Option<String> {
    (value.is_finite() && value >= TOKENS_PER_BILLION).then(|| format_tokens_detail(value))
}

pub fn format_tokens_detail(value: f64) -> String {
    let value = if value.is_finite() { value } else { 0.0 };
    if value >= 1_000_000.0 {
        return format!("{}M", fixed1(value / 1_000_000.0));
    }
    if value >= 1000.0 {
        return format!("{}k", fixed1(value / 1000.0));
    }
    format!("{}", value.round() as i64)
}

pub fn format_percent(percent: Option<f64>) -> String {
    let Some(value) = percent.filter(|value| value.is_finite()) else {
        return String::new();
    };
    if value >= 99.95 {
        "100%".to_string()
    } else {
        format!("{}%", fixed1(value))
    }
}

pub fn format_rate(tok_per_sec: f64) -> String {
    if !tok_per_sec.is_finite() || tok_per_sec <= 0.0 {
        return String::new();
    }
    if tok_per_sec >= 100.0 {
        format!("{}", tok_per_sec.round() as i64)
    } else {
        fixed1(tok_per_sec)
    }
}

pub fn format_speed(tok_per_sec: f64) -> String {
    let rate = format_rate(tok_per_sec);
    if rate.is_empty() { String::new() } else { format!("{rate} tok/s") }
}

pub fn format_usd(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return String::new();
    }
    if value < 0.01 {
        format!("${value:.3}")
    } else if value < 10.0 {
        format!("${value:.2}")
    } else if value < 100.0 {
        format!("${}", fixed1(value))
    } else {
        format!("${}", value.round() as i64)
    }
}

pub fn cache_hit_percent(cache: f64, input: f64) -> Option<f64> {
    if !cache.is_finite() || cache < 0.0 || !input.is_finite() || input <= 0.0 {
        return None;
    }
    Some((cache / input * 100.0).clamp(0.0, 100.0))
}

pub fn percent_label(percent: f64) -> String {
    let percent = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 };
    let text = fixed1(percent);
    text.strip_suffix(".0").unwrap_or(&text).to_string()
}

pub fn quota_reset_text(reset_at: &str, fallback: &str, locale: &str) -> String {
    let formatted = if reset_at.is_empty() { String::new() } else { format_quota_reset(reset_at, locale) };
    let when = if !formatted.is_empty() {
        formatted
    } else if !fallback.is_empty() {
        fallback.to_string()
    } else {
        reset_at.to_string()
    };
    if when.is_empty() {
        return String::new();
    }
    if time_format::is_en(locale) {
        format!("Resets {when}")
    } else if time_format::is_hant(locale) {
        format!("重新整理 {when}")
    } else {
        format!("刷新 {when}")
    }
}

fn zh_ui(locale: &str) -> bool {
    !time_format::is_en(locale)
}

pub fn week_chip(usage: &AccountUsage, locale: &str) -> Option<WeekChip> {
    if !usage.week_tokens.is_finite() {
        return None;
    }
    if !(usage.week_tokens > 0.0 || usage.week_input != 0.0 || usage.week_output != 0.0) {
        return None;
    }
    let zh = zh_ui(locale);
    let figures = [
        (if zh { "本周" } else { "This week" }, usage.week_tokens),
        (if zh { "入" } else { "In" }, usage.week_input),
        (if zh { "出" } else { "Out" }, usage.week_output),
        (if zh { "缓存" } else { "Cache" }, usage.week_cache),
    ];
    let format_figures = |format: fn(f64) -> String| {
        figures.iter().enumerate().filter(|(index, (_, value))| *index == 0 || *value != 0.0)
            .map(|(_, (label, value))| format!("{label} {}", format(*value)))
            .collect::<Vec<_>>().join(" · ")
    };
    let details = figures.iter().any(|(_, value)| value.is_finite() && *value >= TOKENS_PER_BILLION)
        .then(|| format_figures(format_tokens_detail));
    let hit = usage.week_cache_sample.as_ref().and_then(|sample| {
        let percent = format_percent(Some(cache_hit_percent(sample.cache, sample.input)?));
        let (label, scope, fields) = match (zh, sample.partial) {
            (true, false) => ("命中", "本机 CLI 日志 · 本周用量周期", "缓存读取 / 输入 Token"),
            (true, true) => ("样本命中", "本机 CLI 日志 · 仅统计有完整计数的记录", "缓存读取 / 样本输入 Token"),
            (false, false) => ("Hit", "Local CLI log · this weekly period", "Cache reads / input tokens"),
            (false, true) => ("Sample hit", "Local CLI log · records with both counts", "Cache reads / sampled input tokens"),
        };
        Some((format!("{label} {percent}"),
            format!("{scope}\n{fields}\n{:.0} / {:.0}", sample.cache, sample.input)))
    });
    let money = estimate_week_usd(usage).and_then(|value| {
        let text = format_usd(value);
        if text.is_empty() { None } else { Some(text) }
    });
    Some(WeekChip { prefix: format_figures(format_tokens), details, hit, money })
}

pub fn today_chip_text(usage: &AccountUsage, locale: &str) -> Option<String> {
    let tokens = usage.daily_tokens?;
    let label = format_tokens(tokens);
    if zh_ui(locale) {
        Some(format!("当日 {label}"))
    } else {
        Some(format!("Today {label}"))
    }
}

fn js_number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().filter(|number| number.is_finite()).unwrap_or(0.0),
        Some(Value::String(text)) => text.parse::<f64>().ok().filter(|number| number.is_finite()).unwrap_or(0.0),
        _ => 0.0,
    }
}

fn nonneg(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 { value } else { 0.0 }
}

fn cent_val(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64().filter(|number| number.is_finite()),
        Value::Object(map) => map.get("val").and_then(Value::as_f64).filter(|number| number.is_finite()),
        _ => None,
    }
}

fn object_str(map: &Map<String, Value>, key: &str) -> String {
    map.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn parse_billing_payload(data: &Value) -> Option<Billing> {
    let data = data.as_object()?;
    let cfg = data.get("config").and_then(Value::as_object).unwrap_or(data);
    let percent_raw = ["creditUsagePercent", "credit_usage_percent", "percent", "usagePercent"]
        .into_iter()
        .find_map(|key| cfg.get(key));
    let used = cent_val(cfg.get("used"));
    let limit = cent_val(cfg.get("monthlyLimit").or_else(|| cfg.get("monthly_limit")).or_else(|| cfg.get("limit")));
    let mut percent = match percent_raw {
        Some(Value::Number(number)) => number.as_f64().filter(|number| number.is_finite()),
        Some(Value::String(text)) if !text.trim().is_empty() => text.trim().parse::<f64>().ok().filter(|number| number.is_finite()),
        _ => None,
    };
    if percent.is_none() {
        if let (Some(used), Some(limit)) = (used, limit) {
            if limit != 0.0 {
                percent = Some(((used / limit) * 1000.0).round() / 10.0);
            }
        }
    }
    let period = cfg
        .get("currentPeriod")
        .or_else(|| cfg.get("current_period"))
        .and_then(Value::as_object);
    let reset_at = period
        .and_then(|period| period.get("end"))
        .and_then(Value::as_str)
        .or_else(|| cfg.get("billingPeriodEnd").and_then(Value::as_str))
        .or_else(|| cfg.get("billing_period_end").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let period_start = period
        .and_then(|period| period.get("start").or_else(|| period.get("begin")))
        .and_then(Value::as_str)
        .or_else(|| cfg.get("billingPeriodStart").and_then(Value::as_str))
        .or_else(|| cfg.get("billing_period_start").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    if percent.is_none() && !reset_at.is_empty() {
        percent = Some(0.0);
    }
    if percent.is_none() && reset_at.is_empty() {
        return None;
    }
    let subscription_tier = if object_str(data, "subscriptionTier").is_empty() {
        object_str(data, "subscription_tier")
    } else {
        object_str(data, "subscriptionTier")
    };
    let reset = format_reset_zh(&reset_at);
    let percent_text = match percent {
        Some(value) => {
            if value.fract() == 0.0 {
                format!("{}", value as i64)
            } else {
                fixed1(value).trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
        None => "—".to_string(),
    };
    let refresh = if !reset.is_empty() {
        reset.clone()
    } else if !reset_at.is_empty() {
        reset_at.clone()
    } else {
        "—".to_string()
    };
    Some(Billing {
        percent,
        reset_at,
        period_start,
        reset: reset.clone(),
        subscription_tier,
        raw: format!("周限额 {percent_text}% · 刷新 {refresh}"),
    })
}

fn looks_like_billing(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("creditusagepercent") || lower.contains("currentperiod") {
        return true;
    }
    if let Some(index) = lower.find("billing:") {
        let rest = lower[index + "billing:".len()..].trim_start();
        if rest.starts_with("fetched credits config") {
            return true;
        }
    }
    false
}

fn parse_json_value(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => serde_json::from_str(text).ok(),
        other => Some(other.clone()),
    }
}

pub fn billing_from_log(text: &str) -> Option<Billing> {
    let lines: Vec<&str> = text.split('\n').collect();
    for line in lines.into_iter().rev() {
        if line.is_empty() || !looks_like_billing(line) {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim_end_matches('\r')) else {
            continue;
        };
        for key in [None, Some("ctx"), Some("context"), Some("data"), Some("config")] {
            let candidate = match key {
                None => Some(&event),
                Some(key) => event.get(key),
            };
            let Some(candidate) = candidate else { continue };
            let Some(value) = parse_json_value(candidate) else { continue };
            if let Some(parsed) = parse_billing_payload(&value) {
                return Some(parsed);
            }
        }
    }
    None
}

pub fn read_log_tail(path: &Path, max_bytes: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(meta) = file.metadata() else {
        return String::new();
    };
    let size = meta.len().min(max_bytes);
    if file.seek(SeekFrom::Start(meta.len().saturating_sub(size))).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn as_finite(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|number| number.is_finite()),
        Value::String(text) => text.parse::<f64>().ok().filter(|number| number.is_finite()),
        _ => None,
    }
}

fn pick_token(object: Option<&Value>, keys: &[&str]) -> f64 {
    let Some(Value::Object(map)) = object else {
        return 0.0;
    };
    for key in keys {
        if let Some(value) = map.get(*key).and_then(as_finite) {
            if value > 0.0 {
                return value;
            }
        }
    }
    0.0
}

fn token_parts_of(context: &Value, event: &Value) -> (ModelBucket, Option<f64>) {
    let sources = [
        Some(context),
        Some(event),
        event.get("usage"),
        event.get("tokenUsage"),
        context.get("usage"),
    ];
    let get = |keys: &[&str]| {
        for source in sources {
            let value = pick_token(source, keys);
            if value > 0.0 {
                return value;
            }
        }
        0.0
    };
    let input = get(&["prompt_tokens", "promptTokens", "inputTokens", "input_tokens"]);
    let output = get(&["completion_tokens", "completionTokens", "outputTokens", "output_tokens"]);
    let reasoning = get(&["reasoning_tokens", "reasoningTokens"]);
    let cache_keys = &[
        "cached_prompt_tokens",
        "cachedPromptTokens",
        "cache_read_tokens",
        "cacheReadTokens",
        "cached_tokens",
        "cachedTokens",
    ];
    let cache = get(cache_keys);
    let reports_cache = cache > 0.0 || sources.iter().flatten().any(|source| {
        cache_keys.iter().any(|&key| source.get(key).and_then(as_finite) == Some(0.0))
    });
    (ModelBucket {
        tokens: input + output + reasoning,
        input,
        output,
        reasoning,
        cache,
    }, reports_cache.then_some(cache))
}

fn add_token_parts(bucket: &mut ModelBucket, total: f64, parts: &ModelBucket) {
    bucket.tokens += if total.is_finite() { total } else { 0.0 };
    bucket.input += if parts.input.is_finite() { parts.input } else { 0.0 };
    bucket.output += if parts.output.is_finite() { parts.output } else { 0.0 };
    bucket.reasoning += if parts.reasoning.is_finite() { parts.reasoning } else { 0.0 };
    bucket.cache += if parts.cache.is_finite() { parts.cache } else { 0.0 };
}

pub fn add_by_model(day: &mut DailyUsage, family: &str, parts: &ModelBucket) {
    let bucket = day.by_model.entry(family.to_string()).or_default();
    add_token_parts(bucket, parts.tokens, parts);
}

pub fn merge_by_model_max(
    left: &BTreeMap<String, ModelBucket>,
    right: &BTreeMap<String, ModelBucket>,
) -> BTreeMap<String, ModelBucket> {
    let mut out: BTreeMap<String, ModelBucket> = BTreeMap::new();
    for source in [left, right] {
        let mut canonical: BTreeMap<String, ModelBucket> = BTreeMap::new();
        for (key, slot) in source {
            let family = model_info::model_family_of(key);
            let bucket = canonical.entry(family).or_default();
            add_token_parts(bucket, slot.tokens, slot);
        }
        for (family, slot) in canonical {
            let replace = match out.get(&family) {
                None => true,
                Some(current) => slot.tokens > current.tokens,
            };
            if replace {
                out.insert(family, slot);
            }
        }
    }
    out
}

fn event_time_ms(event: &Value) -> i64 {
    let timestamp = event
        .get("ts")
        .or_else(|| event.get("time"))
        .or_else(|| event.get("timestamp"))
        .or_else(|| event.get("t"))
        .or_else(|| event.get("ctx").and_then(|ctx| ctx.get("ts")))
        .or_else(|| event.get("ctx").and_then(|ctx| ctx.get("time")));
    match timestamp {
        Some(Value::Number(number)) => {
            let number = number.as_f64().unwrap_or(0.0);
            if !number.is_finite() {
                0
            } else if number > 1e12 {
                number as i64
            } else {
                (number * 1000.0) as i64
            }
        }
        Some(Value::String(text)) if !text.is_empty() => parse_utc(text).map(|instant| instant.timestamp_millis()).unwrap_or(0),
        _ => 0,
    }
}

fn event_message(event: &Value) -> String {
    for key in ["msg", "message", "event", "name", "kind"] {
        if let Some(text) = event.get(key).and_then(Value::as_str) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn contains_inference_done(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("inference_done") || lower.contains("inference done")
}

fn has_non_null(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn is_inference_event(event: &Value, context: &Value) -> bool {
    contains_inference_done(&event_message(event))
        || has_non_null(context, "prompt_tokens")
        || has_non_null(event, "prompt_tokens")
        || has_non_null(context, "promptTokens")
}

fn model_id_of(context: &Value, event: &Value) -> String {
    for value in [
        context.get("model"),
        event.get("model"),
        event.get("modelId"),
        event.get("model_id"),
        context.get("modelId"),
        context.get("model_id"),
    ] {
        if let Some(text) = value.and_then(Value::as_str) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn add_event_to_daily(day: &mut DailyUsage, event: &Value) -> Option<(f64, Option<f64>)> {
    let context = event.get("ctx").or_else(|| event.get("data")).unwrap_or(event);
    if !is_inference_event(event, context) {
        return None;
    }
    let (parts, measured_cache) = token_parts_of(context, event);
    if parts.tokens == 0.0 && parts.cache == 0.0 {
        return None;
    }
    day.tokens += parts.tokens;
    day.input += parts.input;
    day.output += parts.output;
    day.reasoning += parts.reasoning;
    day.cache += parts.cache;
    add_by_model(day, &model_info::model_family_of(&model_id_of(context, event)), &parts);
    Some((parts.input, measured_cache))
}

pub fn usage_since_from_log(text: &str, since_ms: i64) -> LoggedWeek {
    let mut week = LoggedWeek::default();
    if since_ms == 0 { return week; }
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim_end_matches('\r')) else {
            continue;
        };
        let time = event_time_ms(&event);
        if time == 0 { continue; }
        week.covers_start |= time <= since_ms;
        if time >= since_ms {
            if let Some((input, Some(cache))) = add_event_to_daily(&mut week.totals, &event) {
                if input > 0.0 && cache <= input {
                    week.sample.input += input;
                    week.sample.cache += cache;
                }
            }
        }
    }
    week.sample.partial = !week.covers_start || week.sample.input < week.totals.input;
    week
}

pub fn daily_history_from_log(text: &str) -> BTreeMap<String, DailyUsage> {
    let mut days = BTreeMap::new();
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim_end_matches('\r')) else {
            continue;
        };
        let time = event_time_ms(&event);
        if time == 0 {
            continue;
        }
        let Some(instant) = DateTime::<Utc>::from_timestamp_millis(time) else {
            continue;
        };
        let key = shanghai_date(instant);
        let added = {
            let day = days.entry(key.clone()).or_default();
            add_event_to_daily(day, &event).is_some()
        };
        let empty = match days.get(&key) {
            Some(day) => day.tokens == 0.0 && day.cache == 0.0,
            None => true,
        };
        if !added && empty {
            days.remove(&key);
        }
    }
    days
}

fn bucket_from_value(value: &Value) -> ModelBucket {
    ModelBucket {
        tokens: nonneg(js_number(value.get("tokens"))),
        input: nonneg(js_number(value.get("input"))),
        output: nonneg(js_number(value.get("output"))),
        reasoning: nonneg(js_number(value.get("reasoning"))),
        cache: nonneg(js_number(value.get("cache"))),
    }
}

fn map_from_value(value: Option<&Value>) -> BTreeMap<String, ModelBucket> {
    let Some(Value::Object(map)) = value else {
        return BTreeMap::new();
    };
    map.iter().map(|(key, slot)| (key.clone(), bucket_from_value(slot))).collect()
}

pub fn slim_day(slot: &DailyUsage) -> DailyUsage {
    DailyUsage {
        tokens: nonneg(slot.tokens),
        input: nonneg(slot.input),
        output: nonneg(slot.output),
        reasoning: nonneg(slot.reasoning),
        cache: nonneg(slot.cache),
        by_model: merge_by_model_max(&BTreeMap::new(), &slot.by_model),
    }
}

pub fn merge_day_max(left: &DailyUsage, right: &DailyUsage) -> DailyUsage {
    let left = slim_day(left);
    let right = slim_day(right);
    DailyUsage {
        tokens: left.tokens.max(right.tokens),
        input: left.input.max(right.input),
        output: left.output.max(right.output),
        reasoning: left.reasoning.max(right.reasoning),
        cache: left.cache.max(right.cache),
        by_model: merge_by_model_max(&left.by_model, &right.by_model),
    }
}

pub fn merge_usage_snapshots(left: &DailyUsage, right: &DailyUsage) -> DailyUsage {
    let mut merged = DailyUsage::default();
    for source in [left, right] {
        merged.tokens = merged.tokens.max(nonneg(source.tokens));
        merged.input = merged.input.max(nonneg(source.input));
        merged.output = merged.output.max(nonneg(source.output));
        merged.reasoning = merged.reasoning.max(nonneg(source.reasoning));
        merged.cache = merged.cache.max(nonneg(source.cache));
        for (family, snapshot) in merge_by_model_max(&BTreeMap::new(), &source.by_model) {
            let bucket = merged.by_model.entry(family).or_default();
            bucket.tokens = bucket.tokens.max(nonneg(snapshot.tokens));
            bucket.input = bucket.input.max(nonneg(snapshot.input));
            bucket.output = bucket.output.max(nonneg(snapshot.output));
            bucket.reasoning = bucket.reasoning.max(nonneg(snapshot.reasoning));
            bucket.cache = bucket.cache.max(nonneg(snapshot.cache));
            let summed = bucket.input + bucket.output + bucket.reasoning;
            if summed > bucket.tokens {
                bucket.tokens = summed;
            }
        }
    }
    // An unlabelled bucket may overlap any named model in the other snapshot.
    if !merged.by_model.contains_key("unknown") {
        merged.tokens = merged.tokens.max(merged.by_model.values().map(|bucket| bucket.tokens).sum());
        merged.input = merged.input.max(merged.by_model.values().map(|bucket| bucket.input).sum());
        merged.output = merged.output.max(merged.by_model.values().map(|bucket| bucket.output).sum());
        merged.reasoning = merged.reasoning.max(merged.by_model.values().map(|bucket| bucket.reasoning).sum());
        merged.cache = merged.cache.max(merged.by_model.values().map(|bucket| bucket.cache).sum());
    }
    let summed = merged.input + merged.output + merged.reasoning;
    if summed > merged.tokens {
        merged.tokens = summed;
    }
    merged
}

pub fn prune_history(map: &BTreeMap<String, DailyUsage>, keep_days: usize) -> BTreeMap<String, DailyUsage> {
    let keys: Vec<&String> = map.keys().collect();
    let start = keys.len().saturating_sub(keep_days);
    keys[start..]
        .iter()
        .map(|key| ((*key).clone(), slim_day(&map[*key])))
        .collect()
}

pub fn speed_stats_from_log(text: &str, since_ms: i64) -> SpeedStats {
    let mut stats = SpeedStats::default();
    let mut sessions = BTreeMap::<String, ()>::new();
    for line in text.split('\n') {
        if line.is_empty() || !line.contains("inference_done") {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim_end_matches('\r')) else {
            continue;
        };
        if !event_message(&event).to_ascii_lowercase().contains("inference_done") {
            continue;
        }
        let time = event_time_ms(&event);
        if since_ms != 0 && (time == 0 || time < since_ms) {
            continue;
        }
        let context = event.get("ctx").or_else(|| event.get("data")).unwrap_or(&event);
        let output = pick_token(Some(context), &["completion_tokens", "completionTokens", "output_tokens", "outputTokens"]);
        let reasoning = pick_token(Some(context), &["reasoning_tokens", "reasoningTokens"]);
        let elapsed = pick_token(
            Some(context),
            &["model_elapsed_ms", "modelElapsedMs", "apiDurationMs", "api_duration_ms", "elapsed_ms"],
        );
        if elapsed == 0.0 || output + reasoning == 0.0 {
            continue;
        }
        stats.generated += output + reasoning;
        stats.ms += elapsed;
        stats.calls += 1;
        if let Some(sid) = event.get("sid").and_then(Value::as_str) {
            if !sid.is_empty() {
                sessions.insert(sid.to_string(), ());
            }
        }
    }
    stats.sessions = sessions.len() as u64;
    stats.rate = if stats.ms > 0.0 { stats.generated / (stats.ms / 1000.0) } else { 0.0 };
    stats
}

pub fn session_speed_from_updates(text: &str) -> SpeedStats {
    let mut stats = SpeedStats::default();
    for line in text.split('\n') {
        if line.is_empty() || !line.contains("turn_completed") {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim_end_matches('\r')) else {
            continue;
        };
        let update = event
            .get("params")
            .and_then(|params| params.get("update"))
            .or_else(|| event.get("update"))
            .unwrap_or(&event);
        let kind = update
            .get("sessionUpdate")
            .or_else(|| update.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if kind != "turn_completed" {
            continue;
        }
        let usage = update.get("usage").unwrap_or(&Value::Null);
        let output = js_number(usage.get("outputTokens"));
        let reasoning = js_number(usage.get("reasoningTokens"));
        let ms = js_number(usage.get("apiDurationMs"));
        if ms == 0.0 || output + reasoning == 0.0 {
            continue;
        }
        stats.generated += output + reasoning;
        stats.ms += ms;
        stats.calls += 1;
    }
    stats.sessions = if stats.calls == 0 { 0 } else { 1 };
    stats.rate = if stats.ms > 0.0 { stats.generated / (stats.ms / 1000.0) } else { 0.0 };
    stats
}

pub(crate) fn week_start(billing: Option<&Value>) -> Option<DateTime<Utc>> {
    let billing = billing?.as_object()?;
    if let Some(start) = billing.get("periodStart").and_then(Value::as_str) {
        if let Some(instant) = parse_utc(start) {
            return Some(instant);
        }
    }
    let reset_at = billing.get("resetAt").and_then(Value::as_str)?;
    let end = parse_utc(reset_at)?;
    Some(end - Duration::milliseconds(7 * 24 * 3600 * 1000))
}

pub(crate) fn day_from_value(value: &Value) -> DailyUsage {
    DailyUsage {
        tokens: js_number(value.get("tokens")),
        input: js_number(value.get("input")),
        output: js_number(value.get("output")),
        reasoning: js_number(value.get("reasoning")),
        cache: js_number(value.get("cache")),
        by_model: map_from_value(value.get("byModel")),
    }
}

/// Port of `usageFromDesktop`. Reads the cache Electron already wrote.
/// Used for the initial cache and after a background refresh.
pub fn usage_from_desktop(desk: &Value, today: &str) -> Option<AccountUsage> {
    let billing = desk.get("lastBilling").and_then(Value::as_object);
    let daily_value = desk.get("dailyUsage");
    let daily = match daily_value {
        Some(value) if !value.is_null() => day_from_value(value),
        _ => DailyUsage::default(),
    };
    let daily_tokens = daily_value.and_then(|value| match value.get("tokens") {
        None | Some(Value::Null) => None,
        Some(_) => Some(js_number(value.get("tokens"))),
    });
    let percent = billing.and_then(|billing| billing.get("percent")).and_then(as_finite);
    let reset = billing.map(|billing| object_str(billing, "reset")).unwrap_or_default();
    if percent.is_none() && reset.is_empty() && daily_tokens.is_none() {
        return None;
    }
    let start = week_start(desk.get("lastBilling"));
    let week_from = start.map(shanghai_date).unwrap_or_else(|| NaiveDate::parse_from_str(today, "%Y-%m-%d").ok()
        .and_then(|date| date.checked_sub_signed(Duration::days(6))).map(|date| date.to_string()).unwrap_or_default());
    let week_key = start.map(js_iso).unwrap_or_default();
    let stored = desk.get("weekUsage").and_then(Value::as_object);
    let stored_from = stored.and_then(|stored| stored.get("from")).and_then(Value::as_str).unwrap_or("");
    let (week, week_by_model) = if !stored_from.is_empty() && stored_from == week_key {
        let stored = stored.unwrap();
        let week = DailyUsage {
            tokens: js_number(stored.get("tokens")),
            input: js_number(stored.get("input")),
            output: js_number(stored.get("output")),
            reasoning: js_number(stored.get("reasoning")),
            cache: js_number(stored.get("cache")),
            by_model: BTreeMap::new(),
        };
        (week, map_from_value(stored.get("byModel")))
    } else {
        let mut week = DailyUsage::default();
        let mut by_model: BTreeMap<String, ModelBucket> = BTreeMap::new();
        if let Some(Value::Object(history)) = desk.get("dailyHistory") {
            for (day, slot) in history {
                if start.is_some() && day.as_str() <= week_from.as_str() {
                    continue;
                }
                if !week_from.is_empty() && day.as_str() < week_from.as_str() {
                    continue;
                }
                if !today.is_empty() && day.as_str() > today {
                    continue;
                }
                week.tokens += js_number(slot.get("tokens"));
                week.input += js_number(slot.get("input"));
                week.output += js_number(slot.get("output"));
                week.cache += js_number(slot.get("cache"));
                week.reasoning += js_number(slot.get("reasoning"));
                if let Some(Value::Object(models)) = slot.get("byModel") {
                    for (model, parts) in models {
                        let family = model_info::model_family_of(model);
                        let target = by_model.entry(family).or_default();
                        target.input += js_number(parts.get("input"));
                        target.output += js_number(parts.get("output"));
                        target.reasoning += js_number(parts.get("reasoning"));
                        target.cache += js_number(parts.get("cache"));
                    }
                }
            }
        }
        (week, by_model)
    };
    Some(AccountUsage {
        percent,
        reset: reset.clone(),
        reset_at: billing.map(|billing| object_str(billing, "resetAt")).unwrap_or_default(),
        subscription_tier: billing.map(|billing| object_str(billing, "subscriptionTier")).unwrap_or_default(),
        raw: billing.map(|billing| object_str(billing, "raw")).unwrap_or_default(),
        daily_tokens,
        daily_input: daily.input,
        daily_output: daily.output,
        daily_cache: daily.cache,
        daily_reasoning: daily.reasoning,
        week_tokens: week.tokens,
        week_input: week.input,
        week_output: week.output,
        week_cache: week.cache,
        week_reasoning: week.reasoning,
        week_by_model,
        week_cache_sample: stored.filter(|_| !stored_from.is_empty() && stored_from == week_key)
            .and_then(|week| week.get("cacheSample"))
            .and_then(|sample| {
                let input = sample.get("input").and_then(as_finite)?;
                let cache = sample.get("cache").and_then(as_finite)?;
                (input > 0.0 && cache >= 0.0 && cache <= input)
                    .then(|| CacheSample { input, cache, partial: sample["partial"].as_bool().unwrap_or(true) })
            }),
        history: history_tokens(desk.get("dailyHistory")),
    })
}

fn history_tokens(value: Option<&Value>) -> BTreeMap<String, f64> {
    let Some(Value::Object(days)) = value else {
        return BTreeMap::new();
    };
    let mut history = BTreeMap::new();
    for (day, slot) in days {
        if day.len() == 10 {
            history.insert(day.clone(), js_number(slot.get("tokens")));
        }
    }
    history
}

pub fn history_totals(history: &BTreeMap<String, f64>) -> (f64, f64) {
    let mut sum = 0.0;
    let mut peak = 0.0;
    for value in history.values() {
        if !value.is_finite() || *value <= 0.0 {
            continue;
        }
        sum += *value;
        if *value > peak {
            peak = *value;
        }
    }
    (sum, peak)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityMode {
    Day,
    Week,
    Total,
}

impl ActivityMode {
    pub fn id(self) -> &'static str {
        match self { Self::Day => "day", Self::Week => "week", Self::Total => "total" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActivityPoint {
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub tokens: f64,
}

pub fn month_start(date: NaiveDate) -> NaiveDate {
    date.with_day(1).expect("calendar month starts on day 1")
}

pub fn earliest_activity(history: &BTreeMap<String, f64>, today: NaiveDate) -> Option<NaiveDate> {
    history.iter().filter(|(_, value)| value.is_finite() && **value > 0.)
        .filter_map(|(day, _)| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        .find(|day| *day <= today)
}

fn cached_day_tokens(history: &BTreeMap<String, f64>, day: NaiveDate) -> f64 {
    history.get(&day.to_string()).copied().filter(|v| v.is_finite() && *v > 0.).unwrap_or_default()
}

pub fn activity_series(history: &BTreeMap<String, f64>, today: NaiveDate, month: NaiveDate, mode: ActivityMode) -> Vec<ActivityPoint> {
    let month = month_start(month.min(today));
    match mode {
        ActivityMode::Day => {
            let last = (month + Months::new(1) - Duration::days(1)).min(today);
            month.iter_days().take_while(|day| *day <= last).map(|day| ActivityPoint {
                first: day, last: day, tokens: cached_day_tokens(history, day),
            }).collect()
        }
        ActivityMode::Week => {
            let first = month.with_month(1).expect("January 1");
            let last = NaiveDate::from_ymd_opt(month.year(), 12, 31).expect("December 31").min(today);
            let mut weeks: Vec<ActivityPoint> = Vec::new();
            for day in first.iter_days().take_while(|day| *day <= last) {
                if day == first || day.weekday() == chrono::Weekday::Mon {
                    weeks.push(ActivityPoint { first: day, last: day, tokens: 0. });
                }
                if let Some(week) = weeks.last_mut() {
                    week.last = day;
                    week.tokens += cached_day_tokens(history, day);
                }
            }
            weeks
        }
        ActivityMode::Total => {
            // Keep all recorded tokens, including dates before the current year. One point per
            // month (today for the current month) keeps the curve readable at smaller widths.
            let Some(start) = earliest_activity(history, today).map(month_start) else { return Vec::new(); };
            let mut monthly = BTreeMap::<NaiveDate, f64>::new();
            for (key, value) in history.iter().filter(|(_, v)| v.is_finite() && **v > 0.) {
                let Ok(day) = NaiveDate::parse_from_str(key, "%Y-%m-%d") else { continue; };
                if day <= today { *monthly.entry(month_start(day)).or_default() += value; }
            }
            let mut first = start;
            let mut points = Vec::new();
            let mut tokens = 0.;
            while first <= today {
                tokens += monthly.get(&first).copied().unwrap_or_default();
                let next = first + Months::new(1);
                points.push(ActivityPoint { first, last: (next - Duration::days(1)).min(today), tokens });
                first = next;
            }
            points
        }
    }
}

pub fn estimate_week_usd(usage: &AccountUsage) -> Option<f64> {
    if usage.week_by_model.is_empty() {
        return None;
    }
    let mut usd = 0.0;
    let mut covered = ModelBucket::default();
    for (model_id, parts) in &usage.week_by_model {
        let rates = model_info::api_rates_for_model(model_id, 0.0)?;
        let input = parts.input.max(0.0);
        let output = parts.output.max(0.0);
        let reasoning = parts.reasoning.max(0.0);
        let cache = input.min(parts.cache.max(0.0));
        usd += ((input - cache) * rates.input + cache * rates.cache + (output + reasoning) * rates.output) / 1_000_000.0;
        covered.input += input;
        covered.output += output;
        covered.reasoning += reasoning;
        covered.cache += cache;
    }
    let totals = [usage.week_input, usage.week_output, usage.week_reasoning, usage.week_cache];
    let counts = [covered.input, covered.output, covered.reasoning, covered.cache];
    for (total, count) in totals.into_iter().zip(counts) {
        if (total - count).abs() > 0.5 {
            return None;
        }
    }
    Some(usd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_billions_keep_millions_available_on_hover() {
        assert_eq!(format_tokens(579_100_000.0), "579.1M");
        assert_eq!(format_tokens(1_000_000_000.0), "1.0B");
        assert_eq!(format_tokens(7_837_600_000.0), "7.8B");
        assert_eq!(token_hover(7_837_600_000.0).as_deref(), Some("7837.6M"));
        assert_eq!(token_hover(579_100_000.0), None);
    }
    use serde_json::json;

    fn bucket(tokens: f64, input: f64, output: f64, reasoning: f64, cache: f64) -> ModelBucket {
        ModelBucket { tokens, input, output, reasoning, cache }
    }

    fn day_with(tokens: f64, input: f64, output: f64, cache: f64, by_model: BTreeMap<String, ModelBucket>) -> DailyUsage {
        DailyUsage { tokens, input, output, cache, by_model, reasoning: 0.0 }
    }

    #[test]
    fn billing_payload_and_the_latest_log_line() {
        let first = parse_billing_payload(&json!({
            "config": {
                "used": { "val": 25 },
                "monthlyLimit": { "val": 100 },
                "currentPeriod": { "start": "2026-08-22T00:00:00Z", "end": "2026-08-29T00:00:00Z" }
            },
            "subscriptionTier": "pro"
        }))
        .unwrap();
        assert_eq!(first.percent, Some(25.0));
        assert_eq!(first.subscription_tier, "pro");
        let log = [
            json!({
                "msg": "billing: fetched credits config",
                "data": { "creditUsagePercent": 10, "currentPeriod": { "end": "2026-08-28T00:00:00Z" } }
            }),
            json!({
                "msg": "billing: fetched credits config",
                "data": { "creditUsagePercent": 42, "currentPeriod": { "end": "2026-08-29T00:00:00Z" } }
            }),
        ]
        .map(|value| value.to_string())
        .join("\n");
        assert_eq!(billing_from_log(&log).unwrap().percent, Some(42.0));
    }

    #[test]
    fn shanghai_days_and_ranges() {
        let events = [
            json!({
                "ts": "2026-08-28T17:00:00Z",
                "msg": "inference_done",
                "ctx": { "model": "grok-4.6", "prompt_tokens": 100, "completion_tokens": 20, "cached_tokens": 8 }
            }),
            json!({
                "ts": "2026-08-29T02:00:00Z",
                "msg": "inference_done",
                "ctx": { "model": "grok-4.5", "prompt_tokens": 50, "completion_tokens": 10, "reasoning_tokens": 5 }
            }),
            json!({ "ts": "2026-08-29T03:00:00Z", "msg": "not_usage", "ctx": {} }),
        ]
        .map(|value| value.to_string())
        .join("\n");
        let days = daily_history_from_log(&events);
        let day = &days["2026-08-29"];
        assert_eq!(day.tokens, 185.0);
        assert_eq!(day.cache, 8.0);
        assert_eq!(day.by_model["grok-4.6"].tokens, 120.0);
        assert_eq!(day.by_model["grok-4.5"].tokens, 65.0);
        let since = usage_since_from_log(&events, parse_utc("2026-08-29T00:00:00Z").unwrap().timestamp_millis());
        assert_eq!(since.totals.tokens, 65.0);
        assert!(since.covers_start);
        assert!(since.sample.partial);
        assert_eq!(since.sample.input, 0.0);
    }

    #[test]
    fn prune_keeps_the_newest_days() {
        let mut history = BTreeMap::new();
        history.insert("2026-08-27".into(), DailyUsage { tokens: 1.0, ..DailyUsage::default() });
        history.insert("2026-08-28".into(), DailyUsage { tokens: 2.0, ..DailyUsage::default() });
        history.insert("2026-08-29".into(), DailyUsage { tokens: 3.0, ..DailyUsage::default() });
        let keys: Vec<_> = prune_history(&history, 2).into_keys().collect();
        assert_eq!(keys, vec!["2026-08-28".to_string(), "2026-08-29".to_string()]);
    }

    #[test]
    fn fast_buckets_survive_merge_and_prune() {
        let log = [
            json!({
                "ts": "2026-10-02T12:00:00Z",
                "msg": "inference_done",
                "ctx": { "model": "grok-4.7-build", "prompt_tokens": 100, "completion_tokens": 20 }
            }),
            json!({
                "ts": "2026-10-02T12:01:00Z",
                "msg": "inference_done",
                "ctx": { "model": "grok-4.7-build-fast", "prompt_tokens": 200, "completion_tokens": 30 }
            }),
        ]
        .map(|value| value.to_string())
        .join("\n");
        let days = daily_history_from_log(&log);
        let merged = merge_day_max(&days["2026-10-02"], &DailyUsage { tokens: 200.0, ..DailyUsage::default() });
        let mut stored = BTreeMap::new();
        stored.insert("2026-10-02".into(), merged);
        let restored = prune_history(&stored, 400);
        assert_eq!(restored["2026-10-02"].by_model["grok-4.7"].tokens, 120.0);
        assert_eq!(restored["2026-10-02"].by_model["grok-4.7-fast"].tokens, 230.0);
    }

    #[test]
    fn aliases_add_inside_one_source_and_dedupe_across_snapshots() {
        let mut first = BTreeMap::new();
        first.insert("grok-4.7-build".into(), bucket(100.0, 80.0, 20.0, 0.0, 0.0));
        first.insert("grok-4.7".into(), bucket(200.0, 160.0, 40.0, 0.0, 0.0));
        first.insert("grok-4.7-build-fast".into(), bucket(50.0, 40.0, 10.0, 0.0, 0.0));
        let mut second = BTreeMap::new();
        second.insert("grok-4.7".into(), bucket(300.0, 240.0, 60.0, 0.0, 0.0));
        let merged = merge_by_model_max(&first, &second);
        assert_eq!(merged["grok-4.7"].tokens, 300.0);
        assert_eq!(merged["grok-4.7"].input, 240.0);
        assert_eq!(merged["grok-4.7-fast"].tokens, 50.0);
    }

    #[test]
    fn snapshots_keep_fast_and_unknown_without_double_counting() {
        let mut stored_models = BTreeMap::new();
        stored_models.insert("grok-4.7-build".into(), bucket(110.0, 100.0, 10.0, 0.0, 20.0));
        stored_models.insert("grok-4.7-build-fast".into(), bucket(220.0, 180.0, 40.0, 0.0, 60.0));
        stored_models.insert("unknown".into(), bucket(20.0, 20.0, 0.0, 0.0, 0.0));
        let stored = day_with(350.0, 300.0, 50.0, 80.0, stored_models);
        let mut partial_models = BTreeMap::new();
        partial_models.insert("grok-4.7".into(), bucket(110.0, 100.0, 10.0, 0.0, 20.0));
        let partial = day_with(110.0, 100.0, 10.0, 20.0, partial_models);
        let merged = merge_usage_snapshots(&stored, &partial);
        assert_eq!(merged.tokens, 350.0);
        assert_eq!(merged.input, 300.0);
        assert_eq!(merged.output, 50.0);
        assert_eq!(merged.cache, 80.0);
        assert_eq!(merged.by_model["grok-4.7-fast"].tokens, 220.0);
        assert_eq!(merged.by_model["unknown"].tokens, 20.0);
        assert_eq!(merge_usage_snapshots(&merged, &partial).tokens, 350.0);
    }

    #[test]
    fn complementary_models_sum_once() {
        let mut ordinary_models = BTreeMap::new();
        ordinary_models.insert("grok-4.7".into(), bucket(120.0, 100.0, 20.0, 0.0, 0.0));
        let ordinary = day_with(120.0, 100.0, 20.0, 0.0, ordinary_models);
        let mut fast_models = BTreeMap::new();
        fast_models.insert("grok-4.7-fast".into(), bucket(240.0, 200.0, 40.0, 0.0, 0.0));
        let fast = day_with(240.0, 200.0, 40.0, 0.0, fast_models);
        let merged = merge_usage_snapshots(&ordinary, &fast);
        assert_eq!(merged.tokens, 360.0);
        assert_eq!(merged.input, 300.0);
        assert_eq!(merged.output, 60.0);
        let summed: f64 = merged.by_model.values().map(|bucket| bucket.tokens).sum();
        assert_eq!(merged.tokens, summed);
        let with_unknown = merge_usage_snapshots(&day_with(500.0, 400.0, 100.0, 0.0, BTreeMap::new()), &merged);
        assert_eq!(with_unknown.tokens, 500.0);
        assert_eq!(with_unknown.input, 400.0);
        assert_eq!(with_unknown.output, 100.0);
    }

    #[test]
    fn malformed_aggregates_are_ignored() {
        let mut left_models = BTreeMap::new();
        left_models.insert("grok-4.7".into(), bucket(110.0, 100.0, 10.0, 0.0, 0.0));
        let left = day_with(110.0, 100.0, 10.0, 0.0, left_models);
        let mut right_models = BTreeMap::new();
        right_models.insert("grok-4.7-build".into(), bucket(100.0, 100.0, 0.0, 0.0, 50.0));
        let right = DailyUsage {
            tokens: f64::INFINITY,
            input: -1.0,
            cache: 50.0,
            by_model: right_models,
            ..DailyUsage::default()
        };
        let merged = merge_usage_snapshots(&left, &right);
        assert_eq!(merged.tokens, 110.0);
        assert_eq!(merged.input, 100.0);
        assert_eq!(merged.output, 10.0);
        assert_eq!(merged.cache, 50.0);
        assert_eq!(merged.by_model["grok-4.7"].cache, 50.0);
    }

    #[test]
    fn cache_hit_is_clamped() {
        assert_eq!(cache_hit_percent(80.0, 100.0), Some(80.0));
        assert_eq!(cache_hit_percent(50.0, 10.0), Some(100.0));
        assert_eq!(cache_hit_percent(0.0, 100.0), Some(0.0));
        assert_eq!(cache_hit_percent(10.0, 0.0), None);
        assert_eq!(cache_hit_percent(-5.0, 40.0), None);
    }

    #[test]
    fn speed_uses_model_time() {
        let log = [
            json!({
                "ts": "2026-10-02T12:00:00Z",
                "sid": "a",
                "msg": "shell.turn.inference_done",
                "ctx": { "completion_tokens": 100, "reasoning_tokens": 20, "model_elapsed_ms": 2000, "ttft_ms": 900 }
            }),
            json!({
                "ts": "2026-10-02T12:01:00Z",
                "sid": "b",
                "msg": "shell.turn.inference_done",
                "ctx": { "completion_tokens": 180, "reasoning_tokens": 0, "model_elapsed_ms": 3000 }
            }),
            json!({
                "ts": "2026-10-02T12:02:00Z",
                "sid": "b",
                "msg": "shell.tool.exec_done",
                "ctx": { "elapsed_ms": 60000 }
            }),
            json!({
                "ts": "2026-10-02T12:03:00Z",
                "sid": "b",
                "msg": "shell.turn.inference_done",
                "ctx": { "completion_tokens": 0 }
            }),
        ]
        .map(|value| value.to_string())
        .join("\n");
        let stats = speed_stats_from_log(&log, 0);
        assert_eq!(stats.calls, 2);
        assert_eq!(stats.sessions, 2);
        assert_eq!(stats.generated, 300.0);
        assert_eq!(stats.ms, 5000.0);
        assert_eq!(stats.rate, 60.0);
        let since = parse_utc("2026-10-02T12:00:30Z").unwrap().timestamp_millis();
        assert_eq!(speed_stats_from_log(&log, since).rate, 60.0);
        let later = parse_utc("2026-10-03T00:00:00Z").unwrap().timestamp_millis();
        assert_eq!(speed_stats_from_log(&log, later).calls, 0);
        assert_eq!(speed_stats_from_log("", 0).rate, 0.0);
    }

    #[test]
    fn session_speed_uses_finished_turns() {
        let updates = [
            json!({
                "method": "_x.ai/session/update",
                "params": { "update": { "sessionUpdate": "turn_completed", "usage": { "outputTokens": 300, "reasoningTokens": 100, "apiDurationMs": 4000 } } }
            }),
            json!({
                "method": "_x.ai/session/update",
                "params": { "update": { "sessionUpdate": "turn_completed", "usage": { "outputTokens": 100, "reasoningTokens": 0, "apiDurationMs": 1000 } } }
            }),
            json!({
                "method": "_x.ai/session/update",
                "params": { "update": { "sessionUpdate": "turn_completed", "usage": { "outputTokens": 5000 } } }
            }),
        ]
        .map(|value| value.to_string())
        .join("\n");
        let stats = session_speed_from_updates(&updates);
        assert_eq!(stats.calls, 2);
        assert_eq!(stats.sessions, 1);
        assert_eq!(stats.generated, 500.0);
        assert_eq!(stats.rate, 100.0);
        assert_eq!(session_speed_from_updates("").calls, 0);
    }

    #[test]
    fn desktop_cache_matches_the_visible_quota_line() {
        let value = json!({
            "lastBilling": {
                "percent": 11,
                "resetAt": "2026-11-13T10:50:05.246261+00:00",
                "periodStart": "2026-11-06T10:50:05.246261+00:00",
                "reset": "周五 11/13 18:50"
            },
            "weekUsage": {
                "from": "2026-11-06T10:50:05.246Z",
                "tokens": 117742783,
                "input": 116866476,
                "output": 551348,
                "reasoning": 324959,
                "cache": 110376448,
                "cacheSample": { "input": 116866476, "cache": 110376448, "partial": false },
                "byModel": {
                    "unknown": {
                        "tokens": 117742783,
                        "input": 116866476,
                        "output": 551348,
                        "reasoning": 324959,
                        "cache": 110376448
                    }
                }
            },
            "dailyUsage": {
                "date": "2026-11-09",
                "tokens": 52822344,
                "input": 52315398,
                "output": 313675,
                "reasoning": 193271,
                "cache": 50567552
            }
        });
        let usage = usage_from_desktop(&value, "2026-11-09").unwrap();
        assert_eq!(usage.percent, Some(11.0));
        assert_eq!(format_tokens(usage.week_tokens), "117.7M");
        assert_eq!(format_tokens(usage.week_input), "116.9M");
        assert_eq!(format_tokens(usage.week_output), "551.3k");
        assert_eq!(format_tokens(usage.week_cache), "110.4M");
        assert_eq!(format_percent(cache_hit_percent(usage.week_cache, usage.week_input)), "94.4%");
        assert_eq!(quota_reset_text(&usage.reset_at, &usage.reset, "zh"), "刷新 周五 11/13 18:50");
        assert_eq!(percent_label(11.0), "11");
        let chip = week_chip(&usage, "zh").unwrap();
        assert_eq!(chip.prefix, "本周 117.7M · 入 116.9M · 出 551.3k · 缓存 110.4M");
        assert_eq!(chip.hit.as_ref().map(|(label, _)| label.as_str()), Some("命中 94.4%"));
        assert_eq!(chip.money, None);
        assert_eq!(today_chip_text(&usage, "zh").as_deref(), Some("当日 52.8M"));
        assert!(estimate_week_usd(&usage).is_none());
    }

    #[test]
    fn activity_series_distinguishes_days_weeks_and_cumulative_months() {
        let date = |s| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let history = BTreeMap::from([
            ("2025-12-31".into(), 12.), ("2026-01-01".into(), 1.), ("2026-01-04".into(), 3.),
            ("2026-01-05".into(), 8.), ("2026-01-06".into(), 20.), ("2026-01-07".into(), 99.),
        ]);
        let today = date("2026-01-06");
        let daily = activity_series(&history, today, today, ActivityMode::Day);
        assert_eq!(daily.len(), 6);
        assert_eq!(daily.iter().map(|day| day.tokens).collect::<Vec<_>>(), [1., 0., 0., 3., 8., 20.]);
        let weekly = activity_series(&history, today, today, ActivityMode::Week);
        assert_eq!(weekly, [
            ActivityPoint { first: date("2026-01-01"), last: date("2026-01-04"), tokens: 4. },
            ActivityPoint { first: date("2026-01-05"), last: today, tokens: 28. },
        ]);
        let december = date("2025-12-01");
        assert_eq!(activity_series(&history, today, december, ActivityMode::Day).last().unwrap().tokens, 12.);
        let total = activity_series(&history, today, today, ActivityMode::Total);
        assert_eq!(total, [
            ActivityPoint { first: december, last: date("2025-12-31"), tokens: 12. },
            ActivityPoint { first: date("2026-01-01"), last: today, tokens: 44. },
        ]);
    }

    #[test]
    fn an_old_week_snapshot_falls_back_to_daily_history() {
        let value = json!({
            "lastBilling": {
                "percent": 1,
                "periodStart": "2026-11-06T10:50:05.246Z",
                "resetAt": "2026-11-13T10:50:05.246Z"
            },
            "weekUsage": { "from": "2026-10-01T00:00:00.000Z", "tokens": 9 },
            "dailyHistory": {
                "2026-11-06": { "tokens": 10, "input": 10 },
                "2026-11-07": { "tokens": 20, "input": 20, "output": 1 },
                "2026-11-10": { "tokens": 99 }
            }
        });
        let usage = usage_from_desktop(&value, "2026-11-09").unwrap();
        assert_eq!(usage.week_tokens, 20.0);
        assert_eq!(usage.week_input, 20.0);
        assert_eq!(usage.week_output, 1.0);
        assert_eq!(usage.history.get("2026-11-10").copied(), Some(99.0));
        let (sum, peak) = history_totals(&usage.history);
        assert_eq!(sum, 129.0);
        assert_eq!(peak, 99.0);
        let today = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let daily = activity_series(&usage.history, today, today, ActivityMode::Day);
        assert_eq!(daily.len(), 9);
        assert!(daily.iter().any(|day| day.tokens > 0.));
    }
}
