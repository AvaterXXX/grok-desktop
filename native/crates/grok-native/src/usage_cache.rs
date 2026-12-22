//! Persist the same daily/weekly snapshots as Electron, from one read of the CLI log.
use std::collections::BTreeMap;
use serde_json::{json, Value};
use crate::usage::{self, Billing, DailyUsage};

pub fn day_value(day: &DailyUsage) -> Value {
    let models: serde_json::Map<String, Value> = day.by_model.iter().map(|(name, bucket)| (name.clone(), json!({
        "tokens": bucket.tokens, "input": bucket.input, "output": bucket.output, "reasoning": bucket.reasoning, "cache": bucket.cache,
    }))).collect();
    json!({ "tokens": day.tokens, "input": day.input, "output": day.output, "reasoning": day.reasoning, "cache": day.cache, "byModel": models })
}

pub fn merge_live(desk: &mut serde_json::Map<String, Value>, live: &crate::live_usage::LiveTotals, today: &str) {
    if !live.recorded || live.date != today { return; }
    let stored = desk.get("dailyUsage").filter(|value| value["date"].as_str() == Some(today)).map(usage::day_from_value).unwrap_or_default();
    let merged = usage::merge_day_max(&stored, &live.day);
    let difference = |a: f64, b: f64| (a - b).max(0.);
    let key = usage::week_start(desk.get("lastBilling")).map(usage::js_iso).unwrap_or_default();
    if !key.is_empty() {
        let mut week = desk.get("weekUsage").filter(|value| value["from"].as_str() == Some(&key)).map(usage::day_from_value).unwrap_or_default();
        week.tokens += difference(merged.tokens, stored.tokens); week.input += difference(merged.input, stored.input);
        week.output += difference(merged.output, stored.output); week.reasoning += difference(merged.reasoning, stored.reasoning);
        week.cache += difference(merged.cache, stored.cache);
        for (model, bucket) in &merged.by_model {
            let prev = stored.by_model.get(model).cloned().unwrap_or_default();
            usage::add_by_model(&mut week, model, &usage::ModelBucket { tokens: difference(bucket.tokens, prev.tokens),
                input: difference(bucket.input, prev.input), output: difference(bucket.output, prev.output),
                reasoning: difference(bucket.reasoning, prev.reasoning), cache: difference(bucket.cache, prev.cache) });
        }
        let mut value = day_value(&week); value["from"] = key.into(); desk.insert("weekUsage".into(), value);
    }
    let mut value = day_value(&merged); value["date"] = today.into(); desk.insert("dailyUsage".into(), value);
}

pub fn refresh(desk: &mut serde_json::Map<String, Value>, log: &str, billing: Option<Billing>, today: &str) {
    if let Some(billing) = billing.or_else(|| usage::billing_from_log(log)) {
        desk.insert("lastBilling".into(), json!({ "percent": billing.percent, "reset": billing.reset, "resetAt": billing.reset_at,
            "periodStart": billing.period_start, "subscriptionTier": billing.subscription_tier, "raw": billing.raw,
            "fetchedAt": chrono::Utc::now().timestamp_millis() }));
    }
    let stored = desk.get("dailyUsage").filter(|day| day.get("date").and_then(Value::as_str) == Some(today))
        .map(usage::day_from_value).unwrap_or_default();
    let log_days = usage::daily_history_from_log(log);
    let daily = usage::merge_day_max(&stored, log_days.get(today).unwrap_or(&DailyUsage::default()));
    let mut history: BTreeMap<String, DailyUsage> = desk.get("dailyHistory").and_then(Value::as_object).into_iter().flatten()
        .map(|(date, day)| (date.clone(), usage::day_from_value(day))).collect();
    for (date, day) in &log_days {
        history.insert(date.clone(), usage::merge_day_max(history.get(date).unwrap_or(&DailyUsage::default()), day));
    }
    history.insert(today.into(), usage::merge_day_max(history.get(today).unwrap_or(&DailyUsage::default()), &daily));
    let history = usage::prune_history(&history, 400);
    let start = usage::week_start(desk.get("lastBilling"));
    let key = start.map(usage::js_iso).unwrap_or_default();
    let from = start.map(usage::shanghai_date).unwrap_or_else(|| chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d")
        .ok().and_then(|date| date.checked_sub_signed(chrono::Duration::days(6))).map(|date| date.to_string()).unwrap_or_default());
    let logged_week = start.map(|start| usage::usage_since_from_log(log, start.timestamp_millis())).unwrap_or_default();
    let stored_week = desk.get("weekUsage").filter(|week| !key.is_empty() && week.get("from").and_then(Value::as_str) == Some(&key))
        .map(usage::day_from_value).unwrap_or_default();
    // Logged observations can also be present in the live snapshot under a
    // model name the CLI log did not report.
    let mut week = if logged_week.covers_start && (logged_week.totals.tokens > 0. || logged_week.totals.cache > 0.) {
        logged_week.totals
    } else {
        usage::merge_usage_snapshots(&logged_week.totals, &stored_week)
    };
    if week.tokens <= 0. && week.cache <= 0. {
        let mut days = DailyUsage::default();
        for (date, slot) in &history {
            if date.as_str() < from.as_str() || date.as_str() > today || start.is_some() && date <= &from { continue; }
            days.tokens += slot.tokens; days.input += slot.input; days.output += slot.output; days.reasoning += slot.reasoning; days.cache += slot.cache;
            for (family, bucket) in &slot.by_model { usage::add_by_model(&mut days, family, bucket); }
        }
        week = usage::merge_usage_snapshots(&days, &DailyUsage::default());
    }
    let mut value = day_value(&daily); value["date"] = today.into(); desk.insert("dailyUsage".into(), value);
    desk.insert("dailyHistory".into(), Value::Object(history.iter().map(|(date, slot)| (date.clone(), day_value(slot))).collect()));
    let mut value = day_value(&week);
    value["from"] = key.into();
    let sample = logged_week.sample;
    if sample.input > 0. {
        value["cacheSample"] = json!({ "input": sample.input, "cache": sample.cache, "partial": sample.partial });
    }
    desk.insert("weekUsage".into(), value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hit_uses_one_cli_observation_per_call_and_marks_partial_logs() {
        let today = "2026-11-22";
        let mut desk = json!({
            "lastBilling": {"periodStart": "2026-11-20T10:50:00Z"},
            "weekUsage": {"from": "2026-11-20T10:50:00.000Z", "tokens": 204, "input": 200, "cache": 92,
                "byModel": {"unknown": {"tokens": 102, "input": 100, "cache": 92},
                    "grok-4.6": {"tokens": 102, "input": 100}}}
        }).as_object().unwrap().clone();
        let period_log = [
            json!({"ts": "2026-11-20T10:49:00Z","msg": "shell.started"}),
            json!({"ts": "2026-11-21T00:00:00Z","msg": "shell.turn.inference_done",
                "ctx": {"prompt_tokens": 100, "completion_tokens": 2, "cached_prompt_tokens": 92}}),
        ].map(|record| record.to_string()).join("\n");
        refresh(&mut desk, &period_log, None, today);
        let account = usage::usage_from_desktop(&Value::Object(desk.clone()), today).unwrap();
        assert_eq!((account.week_input, account.week_cache), (100.0, 92.0));
        assert_eq!(usage::week_chip(&account, "zh").unwrap().hit.unwrap().0, "命中 92.0%");

        let partial_log = [
            json!({"ts": "2026-11-22T00:00:00Z","msg": "shell.turn.inference_done",
                "ctx": {"prompt_tokens": 80, "completion_tokens": 1}}),
            json!({"ts": "2026-11-22T00:01:00Z","msg": "shell.turn.inference_done",
                "ctx": {"prompt_tokens": 10, "completion_tokens": 1, "cached_prompt_tokens": 0}}),
        ].map(|record| record.to_string()).join("\n");
        refresh(&mut desk, &partial_log, None, today);
        let account = usage::usage_from_desktop(&Value::Object(desk), today).unwrap();
        assert_eq!(account.week_cache_sample.as_ref().unwrap().input, 10.0);
        assert_eq!(usage::week_chip(&account, "zh").unwrap().hit.unwrap().0, "样本命中 0.0%");
    }

    #[test]
    fn live_and_log_snapshots_merge_once_in_daily_and_weekly_totals() {
        let today = "2026-11-16";
        let mut desk = json!({"lastBilling": {"periodStart":"2026-11-12T00:00:00Z"},
            "dailyUsage": {"date": today, "tokens":100, "input":100},
            "weekUsage": {"from":"2026-11-12T00:00:00.000Z", "tokens":300,"input":300}}).as_object().unwrap().clone();
        let live = crate::live_usage::LiveTotals { date: today.into(), recorded: true,
            day: DailyUsage { tokens:150., input:150., ..Default::default() } };
        merge_live(&mut desk, &live, today); merge_live(&mut desk, &live, today);
        assert_eq!(desk["dailyUsage"]["tokens"], 150.); assert_eq!(desk["weekUsage"]["tokens"], 350.);
        refresh(&mut desk, "", None, today); merge_live(&mut desk, &live, today);
        assert_eq!(desk["weekUsage"]["tokens"], 350.);
    }
    #[test]
    fn refresh_rolls_today_without_double_counting_or_overwriting_unrelated_settings() {
        let mut desk = json!({ "theme": "dark", "dailyUsage": { "date": "2026-11-15", "tokens": 999 },
            "dailyHistory": { "2026-10-01": {"tokens": 1000}, "2026-11-15": {"tokens": 20} } }).as_object().unwrap().clone();
        let log = concat!("{\"timestamp\":\"2026-11-16T01:00:00Z\",\"message\":\"Inference done\",\"ctx\":{\"input_tokens\":10,\"output_tokens\":5}}\n");
        refresh(&mut desk, log, None, "2026-11-16");
        let first = desk.clone(); refresh(&mut desk, log, None, "2026-11-16");
        assert_eq!(desk, first);
        assert_eq!(desk["theme"], "dark");
        assert_eq!(desk["dailyUsage"]["date"], "2026-11-16");
        assert_eq!(desk["dailyUsage"]["tokens"], 15.);
        assert_eq!(desk["weekUsage"]["tokens"], 35.);
        assert_eq!(desk["dailyHistory"]["2026-10-01"]["tokens"], 1000.);
    }
}
