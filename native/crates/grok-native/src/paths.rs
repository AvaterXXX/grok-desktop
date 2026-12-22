//! Home directories shared by the Electron app and this GPU client.
//! Session files stay under `~/.grok`. Desktop settings stay under `%APPDATA%\grok-desktop`.

use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("USERPROFILE") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(value) = std::env::var_os("HOME") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    PathBuf::from(".")
}

pub fn grok_home() -> PathBuf {
    if let Some(value) = std::env::var_os("GROK_HOME") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    home_dir().join(".grok")
}

pub fn sessions_root() -> PathBuf {
    grok_home().join("sessions")
}

pub fn app_config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"));
    base.join("grok-desktop")
}

pub fn desktop_settings_path() -> PathBuf {
    app_config_dir().join("settings.json")
}

pub fn memory_entries_path() -> PathBuf {
    grok_home().join("memory").join("entries.json")
}
