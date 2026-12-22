//! Sidebar CLI chip and the bottom-left CMD button.
//! Version text comes from the real `grok --version` probe. Nothing here is invented.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct CliHealth {
    pub exists: bool,
    pub logged_in: bool,
    pub version: String,
    pub path: String,
    pub home: String,
}

pub fn probe() -> CliHealth {
    let home = grok_home();
    let logged_in = auth_present(&home);
    let Some(path) = find_cli() else {
        return CliHealth {
            exists: false,
            logged_in,
            version: String::new(),
            path: String::new(),
            home: home.display().to_string(),
        };
    };
    CliHealth {
        exists: true,
        logged_in,
        version: version_of(&path),
        path: path.display().to_string(),
        home: home.display().to_string(),
    }
}

pub fn sidebar_label(health: &CliHealth, zh: bool) -> String {
    if !health.exists {
        return if zh {
            "未检测到 grok CLI".into()
        } else {
            "grok CLI not found".into()
        };
    }
    let ver = health.version.trim().trim_start_matches(['v', 'V']);
    if !ver.is_empty() {
        if zh {
            format!("CLI 就绪 · {ver}")
        } else {
            format!("CLI ready · {ver}")
        }
    } else if health.logged_in {
        if zh {
            "CLI 就绪".into()
        } else {
            "CLI ready".into()
        }
    } else if zh {
        "CLI 已找到 · 未登录".into()
    } else {
        "CLI found · not signed in".into()
    }
}

pub fn open_workspace_cli(cwd: &Path, proxy_on: bool, proxy_url: &str) {
    let hint = if proxy_on && !proxy_url.is_empty() {
        "echo GitHub CLI 已带 HTTP/HTTPS 代理 && gh --version"
    } else {
        "echo GitHub CLI（未配置代理） && gh --version"
    };
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/c", "start", "GitHub CLI", "cmd.exe", "/k", hint]);
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    let keys = ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "ALL_PROXY", "all_proxy"];
    for key in keys {
        cmd.env_remove(key);
    }
    if proxy_on && !proxy_url.is_empty() {
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
            cmd.env(key, proxy_url);
        }
    }
    let _ = cmd.spawn();
}

pub fn apply_proxy(command: &mut Command, proxy: Option<&str>) {
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"] {
        command.env_remove(key);
        if let Some(url) = proxy.filter(|url| !url.trim().is_empty()) { command.env(key, url); }
    }
    if proxy.is_some() && std::env::var_os("NO_PROXY").is_none() && std::env::var_os("no_proxy").is_none() {
        command.env("NO_PROXY", "localhost,127.0.0.1");
    }
}

fn grok_home() -> PathBuf {
    crate::paths::grok_home()
}

fn auth_present(home: &Path) -> bool {
    std::fs::metadata(home.join("auth.json"))
        .map(|meta| meta.len() > 20)
        .unwrap_or(false)
}

fn find_cli() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("GROK_CLI") {
        let path = PathBuf::from(configured.to_string_lossy().trim().trim_matches('"'));
        if path.is_file() { return Some(path); }
        if !path.as_os_str().is_empty() {
            if path.components().count() == 1 { return find_on_path(path.to_string_lossy().as_ref()); }
            return None;
        }
    }
    for candidate in candidates() {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    #[cfg(windows)]
    { find_on_path("grok.exe").or_else(|| find_on_path("grok.cmd")) }
    #[cfg(not(windows))]
    { find_on_path("grok") }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    #[cfg(windows)] let finder = "where.exe";
    #[cfg(not(windows))] let finder = "which";
    let mut command = Command::new(finder);
    command.arg(name)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    let output = command.output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let path = PathBuf::from(line);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn candidates() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let app_data = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Roaming"));
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Local"));
    vec![
        grok_home().join("bin").join("grok.exe"),
        grok_home().join("bin").join("grok.cmd"),
        app_data.join("npm").join("grok.cmd"),
        app_data.join("npm").join("grok.exe"),
        local.join("Programs").join("grok").join("grok.exe"),
        local.join("grok").join("grok.exe"),
        home.join(".local").join("bin").join("grok.cmd"),
        home.join(".local").join("bin").join("grok.exe"),
    ]
}

fn version_of(path: &Path) -> String {
    let cwd = path.parent().unwrap_or_else(|| Path::new("."));
    crate::integrations::run(path, cwd, &["--version".into()], None, Duration::from_secs(4))
        .ok().and_then(|output| pick_version_line(&output)).unwrap_or_default()
}

fn pick_version_line(text: &str) -> Option<String> {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line_is_only_path(line) {
            continue;
        }
        return Some(line.to_string());
    }
    None
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountProfile {
    pub logged_in: bool,
    pub email: String,
    pub name: String,
    pub user_id: String,
    pub coding_retention_opt_out: Option<bool>,
}

pub fn read_profile() -> AccountProfile {
    let home = grok_home();
    let path = home.join("auth.json");
    let mut profile = AccountProfile::default();
    let Ok(meta) = std::fs::metadata(&path) else {
        return profile;
    };
    if meta.len() <= 20 {
        return profile;
    }
    profile.logged_in = true;
    let Ok(text) = std::fs::read_to_string(&path) else {
        return profile;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return profile;
    };
    fill_profile(&value, 0, &mut profile);
    profile
}

fn fill_profile(value: &serde_json::Value, depth: usize, profile: &mut AccountProfile) {
    let Some(object) = value.as_object() else {
        return;
    };
    if depth > 5 {
        return;
    }
    for (key, item) in object {
        let lower = key.to_ascii_lowercase();
        if secret_key(&lower) {
            continue;
        }
        if lower == "coding_data_retention_opt_out" {
            if let Some(enabled) = item.as_bool() { profile.coding_retention_opt_out = Some(enabled); }
        }
        if let Some(text) = item.as_str() {
            let text = text.trim();
            if text.is_empty() || text.chars().count() > 120 {
                continue;
            }
            if profile.email.is_empty() && lower.contains("email") && text.contains('@') {
                profile.email = text.to_string();
            }
            if profile.name.is_empty() && name_key(&lower) {
                profile.name = text.to_string();
            }
            if profile.user_id.is_empty() && user_key(&lower) {
                profile.user_id = text.to_string();
            }
        } else if item.is_object() || item.is_array() {
            if let Some(list) = item.as_array() {
                for child in list {
                    fill_profile(child, depth + 1, profile);
                }
            } else {
                fill_profile(item, depth + 1, profile);
            }
        }
    }
}

fn secret_key(key: &str) -> bool {
    key.contains("token")
        || key.contains("secret")
        || key.contains("password")
        || key.contains("refresh")
        || key.contains("access")
        || key.contains("id_token")
        || key.contains("jwt")
        || key.contains("api_key")
        || key.contains("api-key")
        || key.contains("apikey")
}

fn name_key(key: &str) -> bool {
    matches!(key, "name" | "display_name" | "displayname" | "username" | "user_name" | "preferred_username")
}

fn user_key(key: &str) -> bool {
    matches!(key, "user_id" | "userid" | "sub")
}

fn line_is_only_path(line: &str) -> bool {
    let text = line.trim().trim_matches(|ch: char| ch == '"' || ch == '\'');
    let token = text.split_whitespace().next().unwrap_or(text);
    let token = token.trim_matches(|ch: char| ch == '"' || ch == '\'');
    token.contains(":\\") || token.contains(":/") || token.starts_with('/') || token.starts_with('\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_cli_uses_the_electron_sentence() {
        let health = CliHealth {
            exists: false,
            logged_in: false,
            version: String::new(),
            path: String::new(),
            home: String::new(),
        };
        assert_eq!(sidebar_label(&health, true), "未检测到 grok CLI");
    }

    #[test]
    fn version_chip_strips_a_leading_v() {
        let health = CliHealth {
            exists: true,
            logged_in: true,
            version: "v1.0.63".into(),
            path: String::new(),
            home: String::new(),
        };
        assert_eq!(sidebar_label(&health, true), "CLI 就绪 · 1.0.63");
    }

    #[test]
    fn version_line_skips_a_bare_directory() {
        let text = "C:\\Users\\demo\\.grok\\bin\ngrok 1.0.79 (ce7632526177) [alpha]\n";
        assert_eq!(
            pick_version_line(text).as_deref(),
            Some("grok 1.0.79 (ce7632526177) [alpha]")
        );
    }

    #[test]
    fn version_line_keeps_the_cli_sentence() {
        assert_eq!(
            pick_version_line("grok 1.0.79 (ce7632526177) [alpha]\n").as_deref(),
            Some("grok 1.0.79 (ce7632526177) [alpha]")
        );
    }

    #[test]
    fn profile_reads_email_and_id_and_skips_secrets() {
        let value = serde_json::json!({
            "access_token": "secret-value",
            "user": {
                "email": "person@example.com",
                "name": "Ada",
                "user_id": "11111111-2222-3333-4444-555555555555",
                "refresh_token": "nope"
            }
        });
        let mut profile = AccountProfile { logged_in: true, ..AccountProfile::default() };
        fill_profile(&value, 0, &mut profile);
        assert_eq!(profile.email, "person@example.com");
        assert_eq!(profile.name, "Ada");
        assert_eq!(profile.user_id, "11111111-2222-3333-4444-555555555555");
        assert!(!profile.user_id.contains("nope"));
        assert_eq!(profile.coding_retention_opt_out, None);
        fill_profile(&serde_json::json!({"user": {"coding_data_retention_opt_out": false}}), 0, &mut profile);
        assert_eq!(profile.coding_retention_opt_out, Some(false));
        fill_profile(&serde_json::json!({"user": {"coding_data_retention_opt_out": true}, "access_token": {"coding_data_retention_opt_out": false}}), 0, &mut profile);
        assert_eq!(profile.coding_retention_opt_out, Some(true));
    }

    #[test]
    fn version_line_skips_a_quoted_path_and_the_cmd_error() {
        let quoted = "\"C:\\Users\\demo\\.grok\\bin\\grok.exe\"\ngrok 1.0.81 (5dab6cf6789f) [alpha]\n";
        assert_eq!(
            pick_version_line(quoted).as_deref(),
            Some("grok 1.0.81 (5dab6cf6789f) [alpha]")
        );
        let error = "'\"C:\\Users\\demo\\.grok\\bin\\grok.exe\"' 不是内部或外部命令，也不是可运行的程序\ngrok 1.0.81 (5dab6cf6789f) [alpha]\n";
        assert_eq!(
            pick_version_line(error).as_deref(),
            Some("grok 1.0.81 (5dab6cf6789f) [alpha]")
        );
    }

    #[test]
    fn found_but_signed_out_is_distinct() {
        let health = CliHealth {
            exists: true,
            logged_in: false,
            version: String::new(),
            path: String::new(),
            home: String::new(),
        };
        assert_eq!(sidebar_label(&health, true), "CLI 已找到 · 未登录");
    }
}
