//! Port of `src/model-info.js`.
//! Grok 4.7 Build and public API long-context thresholds checked 2026-12-23.

use serde_json::Value;

struct ModelRate {
    context: f64,
    input: f64,
    cache: f64,
    output: f64,
}

fn models(name: &str) -> Option<ModelRate> {
    Some(match name {
        "grok-4.5" => ModelRate { context: 500_000.0, input: 2.0, cache: 0.3, output: 6.0 },
        "grok-4.6" => ModelRate { context: 500_000.0, input: 2.0, cache: 0.5, output: 6.0 },
        "grok-4.7" => ModelRate { context: 500_000.0, input: 2.0, cache: 0.5, output: 6.0 },
        "grok-4.7-fast" => ModelRate { context: 500_000.0, input: 4.0, cache: 1.0, output: 12.0 },
        _ => return None,
    })
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// `\bgrok[-_ ]?4[.\-_ ]([567])(?:\b|_)`
fn grok_4_minor(value: &str) -> Option<char> {
    let chars: Vec<char> = value.to_ascii_lowercase().chars().collect();
    let len = chars.len();
    let mut index = 0;
    while index + 4 <= len {
        let boundary_before = chars[index].is_ascii_alphabetic() && (index == 0 || !is_word(chars[index - 1]));
        if boundary_before && chars[index..index + 4] == ['g', 'r', 'o', 'k'] {
            let mut cursor = index + 4;
            if cursor < len && matches!(chars[cursor], '-' | '_' | ' ') {
                cursor += 1;
            }
            if cursor < len && chars[cursor] == '4' {
                cursor += 1;
                if cursor < len && matches!(chars[cursor], '.' | '-' | '_' | ' ') {
                    cursor += 1;
                    if cursor < len && matches!(chars[cursor], '5' | '6' | '7') {
                        let digit = chars[cursor];
                        cursor += 1;
                        if cursor == len || !is_word(chars[cursor]) || chars[cursor] == '_' {
                            return Some(digit);
                        }
                    }
                }
            }
        }
        index += 1;
    }
    None
}

/// `(?:^|[-_ .])fast(?:$|[-_ .?])`
fn has_fast_token(value: &str) -> bool {
    let chars: Vec<char> = value.to_ascii_lowercase().chars().collect();
    let len = chars.len();
    let mut index = 0;
    while index + 4 <= len {
        if chars[index..index + 4] == ['f', 'a', 's', 't'] {
            let before_ok = index == 0 || matches!(chars[index - 1], '-' | '_' | ' ' | '.');
            let after = index + 4;
            let after_ok = after == len || matches!(chars[after], '-' | '_' | ' ' | '.' | '?');
            if before_ok && after_ok {
                return true;
            }
        }
        index += 1;
    }
    false
}

pub fn model_family_of(id: &str) -> String {
    let value = id.trim();
    match grok_4_minor(value) {
        Some(digit) => {
            let family = format!("grok-4.{digit}");
            if has_fast_token(value) {
                format!("{family}-fast")
            } else {
                family
            }
        }
        None if value.is_empty() => "unknown".to_string(),
        None => value.to_string(),
    }
}

pub fn number_or_null(value: &Value) -> Option<f64> {
    let value = if let Value::Object(map) = value {
        map.get("val")?
    } else {
        value
    };
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            text.parse::<f64>().ok()?
        }
        _ => return None,
    };
    if number.is_finite() && number >= 0.0 {
        Some(number)
    } else {
        None
    }
}

const CONTEXT_KEYS: [&str; 7] = [
    "context_window",
    "contextWindowTokens",
    "context_window_tokens",
    "contextWindow",
    "contextLength",
    "context_length",
    "maxContextTokens",
];

pub fn model_context_size(id: &str, entry: Option<&Value>) -> Option<f64> {
    if let Some(entry) = entry {
        let meta = entry.get("_meta");
        for node in [Some(entry), meta] {
            let Some(node) = node else { continue };
            for key in CONTEXT_KEYS {
                if let Some(size) = node.get(key).and_then(number_or_null) {
                    if size > 0.0 {
                        return Some(size);
                    }
                }
            }
        }
    }
    models(&model_family_of(id)).map(|rate| rate.context)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiRates {
    pub name: String,
    pub input: f64,
    pub cache: f64,
    pub output: f64,
    pub long_context: bool,
}

pub fn api_rates_for_model(id: &str, prompt_tokens: f64) -> Option<ApiRates> {
    let name = model_family_of(id);
    let base = models(&name)?;
    let checked = if prompt_tokens.is_finite() && prompt_tokens >= 0.0 {
        prompt_tokens
    } else {
        0.0
    };
    // Build additional usage and direct API calls have different thresholds.
    // https://docs.grok.com/build/agents-window/models-and-pricing
    // https://docs.grok.com/developers/models/grok-4.7
    let build_47 = name == "grok-4.7-fast" || (name == "grok-4.7"
        && id.split(['-', '_', ' ', '.', '?']).any(|part| part.eq_ignore_ascii_case("build")));
    let long_context = checked > if build_47 { 256_000.0 } else { 200_000.0 };
    let multiplier = if long_context {
        if name == "grok-4.7-fast" { 1.5 } else { 2.0 }
    } else {
        1.0
    };
    Some(ApiRates {
        name,
        input: base.input * multiplier,
        cache: base.cache * multiplier,
        output: base.output * multiplier,
        long_context,
    })
}

pub fn estimate_api_usd(
    model_id: &str,
    input: Option<&Value>,
    output: Option<&Value>,
    cache: Option<&Value>,
    reasoning: Option<&Value>,
    prompt_tokens: Option<&Value>,
) -> Option<f64> {
    let in_all = input.and_then(number_or_null).unwrap_or(0.0);
    let prompt = prompt_tokens.and_then(number_or_null).unwrap_or(0.0);
    let prompt_len = if in_all > prompt { in_all } else { prompt };
    let rates = api_rates_for_model(model_id, prompt_len)?;
    let cached_raw = cache.and_then(number_or_null).unwrap_or(0.0);
    let cached = if cached_raw < in_all { cached_raw } else { in_all };
    let written = output.and_then(number_or_null).unwrap_or(0.0) + reasoning.and_then(number_or_null).unwrap_or(0.0);
    Some(((in_all - cached) * rates.input + cached * rates.cache + written * rates.output) / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn families_keep_fast_separate() {
        for id in ["grok-4.7-fast", "grok-4.7-build-fast", "Grok 4.7 build fast", "grok_4_7_build_fast"] {
            assert_eq!(model_family_of(id), "grok-4.7-fast", "{id}");
        }
        assert_eq!(model_family_of("grok-4.7-build"), "grok-4.7");
        assert_eq!(model_family_of("grok-4.7-build-fastest"), "grok-4.7");
        assert_eq!(model_family_of("grok-4.8-build"), "grok-4.8-build");
        assert_eq!(model_family_of(""), "unknown");
        assert!(api_rates_for_model("custom-model", 0.0).is_none());
        assert!(model_context_size("custom-model", None).is_none());
        assert!(estimate_api_usd("custom-model", Some(&json!(1000)), None, None, None, None).is_none());
    }

    #[test]
    fn official_short_and_long_context_rates() {
        let ordinary = ApiRates {
            name: "grok-4.7".into(),
            input: 2.0,
            cache: 0.5,
            output: 6.0,
            long_context: false,
        };
        let fast = ApiRates {
            name: "grok-4.7-fast".into(),
            input: 4.0,
            cache: 1.0,
            output: 12.0,
            long_context: false,
        };
        assert_eq!(api_rates_for_model("grok-4.7-build", 0.0), Some(ordinary.clone()));
        assert_eq!(api_rates_for_model("grok-4.7", 200_000.0), Some(ordinary.clone()));
        assert!(api_rates_for_model("grok-4.7", 200_001.0).unwrap().long_context);
        assert_eq!(api_rates_for_model("grok-4.7-build", 256_000.0), Some(ordinary));
        assert_eq!(api_rates_for_model("grok-4.7-build-fast", 256_000.0), Some(fast));
        assert_eq!(
            api_rates_for_model("grok-4.7-build", 256_001.0),
            Some(ApiRates {
                name: "grok-4.7".into(),
                input: 4.0,
                cache: 1.0,
                output: 12.0,
                long_context: true,
            })
        );
        assert_eq!(
            api_rates_for_model("grok-4.7-build-fast", 256_001.0),
            Some(ApiRates {
                name: "grok-4.7-fast".into(),
                input: 6.0,
                cache: 1.5,
                output: 18.0,
                long_context: true,
            })
        );
        assert_eq!(model_context_size("grok-4.7-build", None), Some(500_000.0));
        assert_eq!(model_context_size("grok-4.7-build-fast", None), Some(500_000.0));
    }

    #[test]
    fn cached_input_is_priced_apart_from_the_rest() {
        let input = json!(100_000);
        let cache = json!(20_000);
        let output = json!(10_000);
        let reasoning = json!(500);
        near(
            estimate_api_usd("grok-4.7", Some(&input), Some(&output), Some(&cache), Some(&reasoning), None).unwrap(),
            0.233,
        );
        near(
            estimate_api_usd("grok-4.7-build-fast", Some(&input), Some(&output), Some(&cache), Some(&reasoning), None)
                .unwrap(),
            0.466,
        );
        let prompt = json!(210_000);
        near(
            estimate_api_usd(
                "grok-4.7",
                Some(&input),
                Some(&output),
                Some(&cache),
                Some(&reasoning),
                Some(&prompt),
            )
            .unwrap(),
            0.466,
        );
        near(
            estimate_api_usd(
                "grok-4.7-fast",
                Some(&input),
                Some(&output),
                Some(&cache),
                Some(&reasoning),
                Some(&prompt),
            )
            .unwrap(),
            0.466,
        );
        near(
            estimate_api_usd("grok-4.7", Some(&json!(1000)), None, Some(&json!(2000)), None, None).unwrap(),
            0.0005,
        );
        near(
            estimate_api_usd("grok-4.7", Some(&json!(-100)), None, Some(&json!(true)), None, None).unwrap(),
            0.0,
        );
    }

    #[test]
    fn metadata_overrides_the_reference_capacity() {
        assert_eq!(model_context_size("grok-4.7-build-fast", Some(&json!({ "context_window": 256000 }))), Some(256000.0));
        assert_eq!(
            model_context_size("grok-4.7", Some(&json!({ "contextWindowTokens": { "val": 256000 } }))),
            Some(256_000.0)
        );
        assert_eq!(
            model_context_size("grok-4.7", Some(&json!({ "_meta": { "context_window_tokens": "300000" } }))),
            Some(300_000.0)
        );
        assert_eq!(
            model_context_size("custom-model", Some(&json!({ "contextLength": 64000 }))),
            Some(64_000.0)
        );
        assert_eq!(
            model_context_size("grok-4.7", Some(&json!({ "contextWindowTokens": 0, "contextWindow": -1 }))),
            Some(500_000.0)
        );
        assert_eq!(
            model_context_size("custom-model", Some(&json!({ "contextLength": null }))),
            None
        );
    }

    #[test]
    fn numbers_keep_zero_and_reject_the_rest() {
        for value in [json!(0), json!("0"), json!({ "val": 0 }), json!({ "val": "0" })] {
            assert_eq!(number_or_null(&value), Some(0.0));
        }
        for value in [
            json!(null),
            json!(""),
            json!(" "),
            json!(false),
            json!(true),
            json!(-1),
            json!([]),
            json!({}),
            json!({ "val": null }),
            json!({ "val": "" }),
            json!({ "val": false }),
        ] {
            assert_eq!(number_or_null(&value), None, "{value}");
        }
        assert_eq!(number_or_null(&json!("256000")), Some(256_000.0));
    }
}
