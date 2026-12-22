//! The CLI configuration shared by both desktop clients.
use std::path::Path;
use toml_edit::{DocumentMut, Item, Value};

pub static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Default)]
pub struct Summary {
    pub default_model: String,
    pub permission_mode: String,
    pub yolo: bool,
}

pub fn path() -> std::path::PathBuf { crate::paths::grok_home().join("config.toml") }

pub fn read(path: &Path) -> Result<DocumentMut, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    text.parse::<DocumentMut>().map_err(|error| format!("配置文件读取失败：{error}"))
}

pub fn summary() -> Result<Summary, String> { Ok(summarize(&read(&path())?)) }

fn summarize(doc: &DocumentMut) -> Summary {
    Summary {
        default_model: doc.get("models").and_then(|item| item.get("default")).and_then(Item::as_str).unwrap_or("").into(),
        permission_mode: doc.get("ui").and_then(|item| item.get("permission_mode")).and_then(Item::as_str).unwrap_or("default").into(),
        yolo: doc.get("ui").and_then(|item| item.get("yolo")).and_then(Item::as_bool).unwrap_or(false),
    }
}

pub fn set(doc: &mut DocumentMut, section: &str, key: &str, mut value: Value) -> Result<(), String> {
    if !doc.contains_key(section) { doc[section] = Item::Table(toml_edit::Table::new()); }
    let table = doc.get_mut(section).and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("配置项 {section} 不是表，未修改文件"))?;
    if let Some(previous) = table.get(key).and_then(Item::as_value) { *value.decor_mut() = previous.decor().clone(); }
    table.insert(key, Item::Value(value));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_round_trip_preserves_comments_and_escaped_model() {
        let mut doc: DocumentMut = "# keep\n[models] # models\ndefault = 'old' # chosen\n[other]\npath = 'C:\\work'\n".parse().unwrap();
        let model = "model\\path\"with\nnewline";
        set(&mut doc, "models", "default", model.into()).unwrap();
        set(&mut doc, "ui", "yolo", true.into()).unwrap();
        let rendered = doc.to_string();
        assert!(rendered.contains("# chosen"));
        assert!(rendered.contains("# models"));
        let reloaded: DocumentMut = rendered.parse().unwrap();
        assert_eq!(summarize(&reloaded).default_model, model);
        assert_eq!(reloaded["other"]["path"].as_str(), Some("C:\\work"));
        assert!(summarize(&reloaded).yolo);
        let mut invalid: DocumentMut = "ui = false".parse().unwrap();
        assert!(set(&mut invalid, "ui", "yolo", true.into()).is_err());
    }
}
