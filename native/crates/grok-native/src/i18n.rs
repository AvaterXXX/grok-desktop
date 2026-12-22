//! Shared page copy, generated from the existing renderer's three locale catalogs.
use std::sync::OnceLock;

/// Same precedence as src/locale.js, including the historical unchosen "zh".
pub fn open_locale(saved: &serde_json::Value, system: &str) -> &'static str {
    match saved["locale"].as_str() {
        Some("en") => return "en",
        Some("zh-Hant") => return "zh-Hant",
        Some("zh") if saved["localeChosen"] == true => return "zh",
        _ => {}
    }
    let tag = system.trim().to_ascii_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    if parts.next() != Some("zh") { return "en"; }
    match parts.next() {
        Some("tw" | "hk" | "mo" | "hant") => "zh-Hant",
        None | Some("cn" | "sg" | "hans") => "zh",
        _ => "en",
    }
}

pub fn system_locale() -> &'static str {
    static SYSTEM: OnceLock<String> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
            let mut name = [0u16; 85];
            let len = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage().into(), name.as_mut_ptr(), name.len() as i32, 0) };
            if len > 1 { return String::from_utf16_lossy(&name[..(len - 1) as usize]); }
        }
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|key| std::env::var(key).ok()
            .filter(|tag| !tag.is_empty())).unwrap_or_default().split('.').next().unwrap_or("").into()
    })
}

pub fn text(locale: &str, key: &str) -> String {
    static CATALOG: OnceLock<serde_json::Value> = OnceLock::new();
    let catalog = CATALOG.get_or_init(|| serde_json::from_str(include_str!("../resources/ui-catalog.json"))
        .expect("generated UI catalog"));
    catalog.get(locale).and_then(|pack| pack.get(key)).or_else(|| catalog["zh"].get(key))
        .and_then(serde_json::Value::as_str).unwrap_or(key).to_string()
}

/// Store the message identity across background events and language changes.
/// External diagnostics remain literal; only values produced by the UI have keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice { Literal(String), Key(&'static str), Fields(&'static str, Vec<(&'static str, String)>) }
impl Default for Notice { fn default() -> Self { Self::Literal(String::new()) } }
impl From<String> for Notice { fn from(value: String) -> Self { Self::Literal(value) } }
impl From<&str> for Notice { fn from(value: &str) -> Self { Self::Literal(value.into()) } }
impl Notice {
    pub fn is_empty(&self) -> bool { matches!(self, Self::Literal(s) if s.is_empty()) }
    pub fn render(&self, locale: &str) -> String {
        match self {
            Self::Literal(value) => value.clone(), Self::Key(key) => text(locale, key),
            Self::Fields(key, fields) => {
                let template = text(locale, key); let mut out = String::new(); let mut rest = template.as_str();
                while let Some((prefix, tail)) = rest.split_once('{') {
                    out.push_str(prefix);
                    let Some((name, next)) = tail.split_once('}') else { out.push('{'); rest = tail; break; };
                    if let Some((_, value)) = fields.iter().find(|(k, _)| *k == name) { out.push_str(value); }
                    else { out.push('{'); out.push_str(name); out.push('}'); }
                    rest = next;
                }
                out.push_str(rest); out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_notices_follow_the_display_locale_and_preserve_diagnostics() {
        let notice = Notice::Fields("run.refresh", vec![("n", "3".into())]);
        assert_eq!(notice.render("en"), "Reloaded 3 sessions"); assert_eq!(notice.render("zh"), "已刷新 3 个会话");
        assert_eq!(notice.render("zh-Hant"), "已重新整理 3 個會話");
        let raw = "未知 {error} C:/资料";
        assert_eq!(Notice::Fields("run.applyFailed", vec![("error", raw.into())]).render("en"), format!("Could not apply selection: {raw}"));
        assert_eq!(Notice::Literal(raw.into()).render("en"), raw);
    }

    #[test]
    fn stored_locale_takes_precedence_only_after_a_choice() {
        let old = serde_json::json!({"locale":"zh"});
        assert_eq!(open_locale(&old, "zh_Hant_TW"), "zh-Hant");
        assert_eq!(open_locale(&old, "zh-Hans-SG"), "zh");
        assert_eq!(open_locale(&old, "de-DE"), "en");
        assert_eq!(open_locale(&serde_json::json!({"locale":"zh","localeChosen":true}), "en-US"), "zh");
        assert_eq!(open_locale(&serde_json::json!({"locale":"en"}), "zh-TW"), "en");
    }
}
