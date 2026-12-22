use std::io::Read;
use std::path::{Path, PathBuf};

/// Match the existing desktop's attachment prompt: include a short text preview
/// when possible, and otherwise pass the selected absolute path to the agent.
pub fn prompt_with_files(text: &str, files: &[PathBuf]) -> Result<String, String> {
    let mut parts = Vec::with_capacity(files.len() + 1);
    for path in files {
        let metadata = std::fs::metadata(path)
            .map_err(|err| format!("无法读取附件 {}：{err}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!("附件不是文件：{}", path.display()));
        }
        let shown = path.display();
        let preview = if metadata.len() < 200_000 {
            let mut bytes = Vec::new();
            let mut file = std::fs::File::open(path)
                .map_err(|err| format!("无法读取附件 {shown}：{err}"))?;
            file.by_ref().take(4_000).read_to_end(&mut bytes)
                .map_err(|err| format!("无法读取附件 {shown}：{err}"))?;
            if bytes.contains(&0) { String::new() } else { String::from_utf8_lossy(&bytes).into_owned() }
        } else {
            String::new()
        };
        if preview.is_empty() {
            parts.push(format!("请参考文件：`{shown}`"));
        } else {
            parts.push(format!("<file path=\"{shown}\">\n{preview}\n</file>"));
        }
    }
    if !text.is_empty() { parts.push(text.to_string()); }
    Ok(parts.join("\n\n"))
}

/// Recover the file chips and user text from messages created by either UI.
pub fn split_attached_files(text: &str) -> (String, Vec<String>) {
    let mut rest = text;
    let mut files = Vec::new();
    loop {
        let trimmed = rest.trim_start_matches(['\r', '\n']);
        if let Some(after) = trimmed.strip_prefix("<file path=\"") {
            let Some((path, body)) = after.split_once("\">") else { break; };
            if !Path::new(path).is_absolute() { break; }
            let Some((_, tail)) = body.split_once("</file>") else { break; };
            files.push(path.to_string());
            rest = tail;
        } else if let Some(after) = trimmed.strip_prefix("请参考文件：`") {
            let Some((path, tail)) = after.split_once('`') else { break; };
            if !Path::new(path).is_absolute() { break; }
            files.push(path.to_string());
            rest = tail;
        } else {
            break;
        }
    }
    (if files.is_empty() { text.to_string() } else { rest.trim_start_matches(['\r', '\n']).to_string() }, files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_files_round_trip_as_chips_without_losing_the_user_message() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-attachments-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let text_file = dir.join("read me.txt");
        let binary_file = dir.join("binary.dat");
        std::fs::write(&text_file, "one\ntwo").unwrap();
        std::fs::write(&binary_file, [0, 1, 2]).unwrap();
        let prompt = prompt_with_files("请检查", &[text_file.clone(), binary_file.clone()]).unwrap();
        assert!(prompt.contains("one\ntwo"));
        let (message, files) = split_attached_files(&prompt);
        assert_eq!(message, "请检查");
        assert_eq!(files, vec![text_file.display().to_string(), binary_file.display().to_string()]);
        std::fs::remove_file(text_file).unwrap();
        std::fs::remove_file(binary_file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
