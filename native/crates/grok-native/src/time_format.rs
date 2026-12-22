//! Port of `renderer/time-format.js`.
//! Shanghai is UTC+8 all year, so the quota chip does not need a timezone database.

use chrono::{DateTime, Datelike, FixedOffset, Local, TimeZone, Timelike, Weekday};

pub fn is_en(locale: &str) -> bool {
    locale.trim().to_ascii_lowercase().starts_with("en")
}

pub fn is_hant(locale: &str) -> bool {
    locale.trim().eq_ignore_ascii_case("zh-hant")
}

fn pad2(n: u32) -> String {
    format!("{n:02}")
}

fn shanghai_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("UTC+8")
}

pub fn parse_instant(iso: &str) -> Option<DateTime<FixedOffset>> {
    let text = iso.trim();
    if text.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(text).ok()
}

fn clock(hour: u32, minute: u32, en: bool) -> String {
    if en {
        let period = if hour >= 12 { "PM" } else { "AM" };
        let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
        format!("{h12}:{} {period}", pad2(minute))
    } else {
        format!("{}:{}", pad2(hour), pad2(minute))
    }
}

fn day_diff(now: DateTime<Local>, then: DateTime<Local>) -> i64 {
    match (start_of_local_day(now), start_of_local_day(then)) {
        (Some(start_now), Some(start_then)) => {
            let millis = start_now.timestamp_millis() - start_then.timestamp_millis();
            (millis as f64 / 86_400_000.0).round() as i64
        }
        _ => (now.date_naive() - then.date_naive()).num_days(),
    }
}

fn start_of_local_day(value: DateTime<Local>) -> Option<DateTime<Local>> {
    value
        .date_naive()
        .and_hms_opt(0, 0, 0)?
        .and_local_timezone(Local)
        .single()
}

const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn weekday_short(day: Weekday, locale: &str) -> &'static str {
    if is_en(locale) {
        return match day {
            Weekday::Sun => "Sun",
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
        };
    }
    if is_hant(locale) {
        return match day {
            Weekday::Sun => "週日",
            Weekday::Mon => "週一",
            Weekday::Tue => "週二",
            Weekday::Wed => "週三",
            Weekday::Thu => "週四",
            Weekday::Fri => "週五",
            Weekday::Sat => "週六",
        };
    }
    match day {
        Weekday::Sun => "周日",
        Weekday::Mon => "周一",
        Weekday::Tue => "周二",
        Weekday::Wed => "周三",
        Weekday::Thu => "周四",
        Weekday::Fri => "周五",
        Weekday::Sat => "周六",
    }
}

fn weekday_long(day: Weekday, en: bool) -> &'static str {
    if en {
        return match day {
            Weekday::Sun => "Sunday",
            Weekday::Mon => "Monday",
            Weekday::Tue => "Tuesday",
            Weekday::Wed => "Wednesday",
            Weekday::Thu => "Thursday",
            Weekday::Fri => "Friday",
            Weekday::Sat => "Saturday",
        };
    }
    match day {
        Weekday::Sun => "星期日",
        Weekday::Mon => "星期一",
        Weekday::Tue => "星期二",
        Weekday::Wed => "星期三",
        Weekday::Thu => "星期四",
        Weekday::Fri => "星期五",
        Weekday::Sat => "星期六",
    }
}

/// zh: 今天 14:32 | 昨天 09:05 | 7月22日 14:32 | 2025年7月22日 14:32
/// en: Today 2:32 PM | Yesterday 9:05 AM | Jul 22, 2:32 PM | Jul 22, 2025, 2:32 PM
pub fn format_absolute_time(iso: &str, locale: &str) -> String {
    format_absolute_time_at(iso, locale, Local::now())
}

pub fn format_absolute_time_at(iso: &str, locale: &str, now: DateTime<Local>) -> String {
    let Some(instant) = parse_instant(iso) else {
        return String::new();
    };
    let when = instant.with_timezone(&Local);
    let en = is_en(locale);
    let clock = clock(when.hour(), when.minute(), en);
    let diff = day_diff(now, when);
    if diff == 0 {
        return if en {
            format!("Today {clock}")
        } else {
            format!("今天 {clock}")
        };
    }
    if diff == 1 {
        return if en {
            format!("Yesterday {clock}")
        } else {
            format!("昨天 {clock}")
        };
    }
    let same_year = when.year() == now.year();
    if en {
        let month = MONTHS_SHORT[when.month0() as usize];
        return if same_year {
            format!("{month} {}, {clock}", when.day())
        } else {
            format!("{month} {}, {}, {clock}", when.day(), when.year())
        };
    }
    if same_year {
        format!("{}月{}日 {clock}", when.month(), when.day())
    } else {
        format!("{}年{}月{}日 {clock}", when.year(), when.month(), when.day())
    }
}

/// Full tooltip. zh follows the source comment: 2026年7月22日 星期三 14:32:08
pub fn format_full_date_time(iso: &str, locale: &str) -> String {
    let Some(instant) = parse_instant(iso) else {
        return String::new();
    };
    let when = instant.with_timezone(&Local);
    let en = is_en(locale);
    let weekday = weekday_long(when.weekday(), en);
    let second = pad2(when.second());
    if en {
        let month = MONTHS_LONG[when.month0() as usize];
        let hour = when.hour();
        let period = if hour >= 12 { "PM" } else { "AM" };
        let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
        format!(
            "{weekday}, {month} {}, {}, {h12}:{}:{second} {period}",
            when.day(),
            when.year(),
            pad2(when.minute()),
        )
    } else {
        format!(
            "{}年{}月{}日 {weekday} {}:{}:{second}",
            when.year(),
            when.month(),
            when.day(),
            pad2(when.hour()),
            pad2(when.minute()),
        )
    }
}

pub fn format_message_time(iso: &str, locale: &str) -> String {
    format_message_time_at(iso, locale, Local::now())
}

pub fn format_message_time_at(iso: &str, locale: &str, now: DateTime<Local>) -> String {
    let Some(instant) = parse_instant(iso) else {
        return String::new();
    };
    let when = instant.with_timezone(&Local);
    let en = is_en(locale);
    let clock = clock(when.hour(), when.minute(), en);
    if when.date_naive() == now.date_naive() {
        return clock;
    }
    if en {
        format!("{}/{}/{} {clock}", when.year(), when.month(), when.day())
    } else {
        format!("{}年{}月{}日 {clock}", when.year(), when.month(), when.day())
    }
}

/// `precise == None` matches a missing `opts.precise`.
/// Minutes include seconds unless precise is explicitly false.
/// Hours include seconds only when precise is explicitly true.
pub fn format_duration(ms: f64, locale: &str, precise: Option<bool>) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return String::new();
    }
    let mut sec = (ms / 1000.0).floor() as i64;
    if sec < 1 {
        sec = 0;
    }
    let hour_count = sec / 3600;
    let minute_count = (sec % 3600) / 60;
    let second_count = sec % 60;
    if is_en(locale) {
        if hour_count > 0 {
            return if minute_count > 0 {
                format!("{hour_count}h {minute_count}m")
            } else {
                format!("{hour_count}h")
            };
        }
        if minute_count > 0 {
            return if second_count > 0 || precise == Some(true) {
                format!("{minute_count}m {second_count}s")
            } else {
                format!("{minute_count}m")
            };
        }
        return format!("{second_count}s");
    }
    let hour_word = if is_hant(locale) { "小時" } else { "小时" };
    if hour_count > 0 {
        if minute_count > 0 && second_count > 0 && precise == Some(true) {
            return format!("{hour_count}{hour_word}{minute_count}分{second_count}秒");
        }
        if minute_count > 0 {
            return format!("{hour_count}{hour_word}{minute_count}分");
        }
        return format!("{hour_count}{hour_word}");
    }
    if minute_count > 0 {
        if second_count > 0 || precise != Some(false) {
            return format!("{minute_count}分{second_count}秒");
        }
        return format!("{minute_count}分");
    }
    format!("{second_count}秒")
}

/// Quota reset in Asia/Shanghai.
/// zh: 周五 10/23 18:50
/// zh-Hant: 週五 10/23 18:50
/// en: Fri 10/23, 6:50 PM
pub fn format_quota_reset(iso: &str, locale: &str) -> String {
    let Some(instant) = parse_instant(iso) else {
        return String::new();
    };
    let when = instant.with_timezone(&shanghai_offset());
    let weekday = weekday_short(when.weekday(), locale);
    let month = when.month();
    let day = when.day();
    let minute = pad2(when.minute());
    if is_en(locale) {
        let hour = when.hour();
        let period = if hour >= 12 { "PM" } else { "AM" };
        let h12 = if hour % 12 == 0 { 12 } else { hour % 12 };
        format!("{weekday} {month}/{day}, {h12}:{minute} {period}")
    } else {
        format!("{weekday} {month}/{day} {}:{}", pad2(when.hour()), minute)
    }
}

pub fn format_elapsed_clock(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return "0:00".to_string();
    }
    let sec = (ms / 1000.0).floor() as i64;
    let hour_count = sec / 3600;
    let minute_count = (sec % 3600) / 60;
    let second_count = sec % 60;
    if hour_count > 0 {
        format!("{hour_count}:{}:{}", pad2(minute_count as u32), pad2(second_count as u32))
    } else {
        format!("{minute_count}:{}", pad2(second_count as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, second)
            .single()
            .expect("local time")
    }

    #[test]
    fn quota_reset_matches_the_electron_fixture() {
        let iso = "2026-10-23T10:50:05.246Z";
        assert_eq!(format_quota_reset(iso, "en"), "Fri 10/23, 6:50 PM");
        assert_eq!(format_quota_reset(iso, "zh"), "周五 10/23 18:50");
        assert_eq!(format_quota_reset(iso, "zh-Hant"), "週五 10/23 18:50");
        assert_eq!(format_quota_reset("", "zh"), "");
        assert_eq!(format_quota_reset("not-a-date", "zh"), "");
    }

    #[test]
    fn absolute_time_uses_calendar_words() {
        let now = at(2026, 11, 9, 15, 0, 0);
        let today = at(2026, 11, 9, 12, 59, 0).to_rfc3339();
        let yesterday = at(2026, 11, 8, 9, 5, 0).to_rfc3339();
        let same_year = at(2026, 10, 23, 18, 29, 0).to_rfc3339();
        let older = at(2025, 7, 22, 14, 32, 0).to_rfc3339();
        assert_eq!(format_absolute_time_at(&today, "zh", now), "今天 12:59");
        assert_eq!(format_absolute_time_at(&today, "en", now), "Today 12:59 PM");
        assert_eq!(format_absolute_time_at(&yesterday, "zh", now), "昨天 09:05");
        assert_eq!(format_absolute_time_at(&yesterday, "en", now), "Yesterday 9:05 AM");
        assert_eq!(format_absolute_time_at(&same_year, "zh", now), "10月23日 18:29");
        assert_eq!(format_absolute_time_at(&same_year, "en", now), "Oct 23, 6:29 PM");
        assert_eq!(format_absolute_time_at(&older, "zh", now), "2025年7月22日 14:32");
        assert_eq!(format_absolute_time_at(&older, "en", now), "Jul 22, 2025, 2:32 PM");
        assert_eq!(format_absolute_time_at("", "zh", now), "");
    }

    #[test]
    fn full_and_message_times() {
        let now = at(2026, 11, 9, 15, 0, 0);
        let older = at(2026, 7, 22, 14, 32, 8).to_rfc3339();
        assert_eq!(format_full_date_time(&older, "zh"), "2026年7月22日 星期三 14:32:08");
        assert_eq!(
            format_full_date_time(&older, "en"),
            "Wednesday, July 22, 2026, 2:32:08 PM"
        );
        let same_day = at(2026, 11, 9, 14, 5, 0).to_rfc3339();
        assert_eq!(format_message_time_at(&same_day, "zh", now), "14:05");
        assert_eq!(format_message_time_at(&same_day, "en", now), "2:05 PM");
        let yesterday = at(2026, 11, 8, 23, 59, 0).to_rfc3339();
        assert_eq!(format_message_time_at(&yesterday, "zh", now), "2026年11月8日 23:59");
        assert_eq!(format_message_time_at(&older, "zh-Hant", now), "2026年7月22日 14:32");
        assert_eq!(format_message_time_at(&older, "en", now), "2026/7/22 2:32 PM");
        let last_year = at(2025, 11, 9, 14, 5, 0).to_rfc3339();
        assert_eq!(format_message_time_at(&last_year, "zh", now), "2025年11月9日 14:05");
    }

    #[test]
    fn durations_follow_the_precise_defaults() {
        assert_eq!(format_duration(12_000.0, "zh", None), "12秒");
        assert_eq!(format_duration(83_000.0, "zh", None), "1分23秒");
        assert_eq!(format_duration(3.0 * 60_000.0 + 49_000.0, "zh", None), "3分49秒");
        assert_eq!(format_duration(60_000.0, "zh", None), "1分0秒");
        assert_eq!(format_duration(60_000.0, "zh", Some(false)), "1分");
        assert_eq!(format_duration(3_600_000.0 + 2.0 * 60_000.0, "zh", None), "1小时2分");
        assert_eq!(
            format_duration(2.0 * 3_600_000.0 + 5.0 * 60_000.0 + 12_000.0, "zh", Some(true)),
            "2小时5分12秒"
        );
        assert_eq!(format_duration(3_600_000.0 + 2.0 * 60_000.0, "zh-Hant", None), "1小時2分");
        assert_eq!(format_duration(12_000.0, "en", None), "12s");
        assert_eq!(format_duration(83_000.0, "en", None), "1m 23s");
        assert_eq!(format_duration(60_000.0, "en", None), "1m");
        assert_eq!(format_duration(-1.0, "zh", None), "");
        assert_eq!(format_elapsed_clock(12_000.0), "0:12");
        assert_eq!(format_elapsed_clock(83_000.0), "1:23");
        assert_eq!(format_elapsed_clock(3_600_000.0 + 2.0 * 60_000.0 + 5_000.0), "1:02:05");
        assert_eq!(format_elapsed_clock(-1.0), "0:00");
    }
}
