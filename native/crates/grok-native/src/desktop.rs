//! `%APPDATA%\grok-desktop\settings.json` and the session summary fields the composer edits.
//! Access mode, model, and effort are written in place. Other keys stay as they are.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use crate::paths::desktop_settings_path;
use crate::projects::{clean_projects, clean_session_projects, Project};
use crate::usage::{self, AccountUsage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkspaceTheme {
    #[default]
    Classic,
    Dispatch,
    Storyboard,
    Review,
    Cyberpunk,
}

#[derive(Clone, Copy)]
pub enum WorkspaceColor {
    Background,
    Accent,
    Text,
}

impl WorkspaceColor {
    pub const ALL: [Self; 3] = [Self::Background, Self::Accent, Self::Text];

    pub fn id(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Accent => "accent",
            Self::Text => "text",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceColors {
    pub background: Option<u32>,
    pub accent: Option<u32>,
    pub text: Option<u32>,
}

impl WorkspaceColors {
    pub fn get(self, role: WorkspaceColor) -> Option<u32> {
        match role {
            WorkspaceColor::Background => self.background,
            WorkspaceColor::Accent => self.accent,
            WorkspaceColor::Text => self.text,
        }
    }

    pub fn set(&mut self, role: WorkspaceColor, color: Option<u32>) {
        match role {
            WorkspaceColor::Background => self.background = color,
            WorkspaceColor::Accent => self.accent = color,
            WorkspaceColor::Text => self.text = color,
        }
    }
}

impl WorkspaceTheme {
    pub const ALL: [Self; 5] = [Self::Classic, Self::Dispatch, Self::Storyboard, Self::Review, Self::Cyberpunk];

    pub fn id(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Dispatch => "dispatch",
            Self::Storyboard => "storyboard",
            Self::Review => "review",
            Self::Cyberpunk => "cyberpunk",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|theme| theme.id() == id).unwrap_or_default()
    }
}

pub const PALETTE_OPTIONS: [&str; 6] = ["paper", "stone", "ink", "sage", "dusk", "clay"];

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceAppearance {
    pub palette: String,
    pub wallpaper: WorkspaceWallpaper,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceWallpaper {
    pub kind: String,
    pub path: String,
    pub data_url: String,
    pub dim: u8,
}

impl Default for WorkspaceWallpaper {
    fn default() -> Self {
        Self { kind: "none".into(), path: String::new(), data_url: String::new(), dim: 18 }
    }
}

impl WorkspaceAppearance {
    pub fn palette_id(&self) -> Option<&'static str> {
        PALETTE_OPTIONS.into_iter().find(|id| self.palette == *id)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GeneralSettings {
    pub show_thinking: bool,
    pub collapse_thinking: bool,
    pub enter_to_send: bool,
    pub notify_on_done: bool,
    pub close_to_tray: bool,
    pub minimize_to_tray: bool,
    pub open_at_login: bool,
    pub check_updates: bool,
}

impl GeneralSettings {
    fn write(self, obj: &mut serde_json::Map<String, Value>) {
        for (key, value) in [
            ("enterToSend", self.enter_to_send), ("showThinking", self.show_thinking),
            ("collapseThinking", self.collapse_thinking),
            ("notifyOnDone", self.notify_on_done), ("closeToTray", self.close_to_tray),
            ("minimizeToTray", self.minimize_to_tray), ("openAtLogin", self.open_at_login),
            ("checkUpdates", self.check_updates),
        ] { obj.insert(key.into(), Value::Bool(value)); }
    }
}

#[derive(Clone, Debug)]
pub struct DesktopSettings {
    pub window_state: Option<WindowState>,
    pub window_zoom: f32,
    pub locale: String,
    pub theme: String,
    pub workspace_theme: WorkspaceTheme,
    pub workspace_colors: HashMap<WorkspaceTheme, WorkspaceColors>,
    pub workspace_appearance: HashMap<WorkspaceTheme, WorkspaceAppearance>,
    pub palette: String,
    pub density: String,
    pub sidebar_width: f32,
    pub nickname: String,
    pub profile_avatar: String,
    pub access_mode: String,
    pub general: GeneralSettings,
    pub setup_dismissed: bool,
    pub experience_memory: bool,
    pub proxy_enabled: bool,
    pub proxy_url: String,
    pub wallpaper: String,
    pub wallpaper_path: String,
    pub wallpaper_data_url: String,
    pub wallpaper_dim: u8,
    pub wallpaper_auto_theme: bool,
    pub text_color: Option<u32>,
    pub app_icon: String,
    pub project_order: Vec<String>,
    pub session_order: Vec<String>,
    pub archived: HashSet<String>,
    pub pinned: Vec<String>,
    pub projects: Vec<Project>,
    pub session_projects: HashMap<String, String>,
    pub last_active_id: Option<String>,
    pub open_tabs: Vec<String>,
    pub usage: Option<AccountUsage>,
    pub daily_usage: crate::usage::DailyUsage,
    pub daily_date: String,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            window_state: None,
            window_zoom: 1.0,
            locale: crate::i18n::open_locale(&Value::Null, crate::i18n::system_locale()).into(),
            theme: "dark".into(),
            workspace_theme: WorkspaceTheme::Classic,
            workspace_colors: HashMap::new(),
            workspace_appearance: HashMap::new(),
            palette: "paper".into(),
            density: "comfortable".into(),
            sidebar_width: 280.,
            nickname: String::new(),
            profile_avatar: String::new(),
            access_mode: "full".into(),
            general: GeneralSettings {
                show_thinking: true, collapse_thinking: false, enter_to_send: true, notify_on_done: true,
                close_to_tray: cfg!(not(target_os = "macos")), minimize_to_tray: false,
                open_at_login: false, check_updates: true,
            },
            setup_dismissed: false,
            experience_memory: true,
            proxy_enabled: false,
            proxy_url: String::new(),
            wallpaper: "none".into(),
            wallpaper_path: String::new(), wallpaper_data_url: String::new(), wallpaper_dim: 18, text_color: None,
            wallpaper_auto_theme: true,
            app_icon: "new".into(),
            project_order: Vec::new(),
            session_order: Vec::new(),
            archived: HashSet::new(),
            pinned: Vec::new(),
            projects: Vec::new(),
            session_projects: HashMap::new(),
            last_active_id: None,
            open_tabs: Vec::new(),
            usage: None,
            daily_usage: Default::default(), daily_date: crate::usage::shanghai_today(),
        }
    }
}

impl DesktopSettings {
    pub fn load() -> Self {
        Self::load_from(&desktop_settings_path())
    }

    pub(crate) fn load_from(path: &std::path::Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let mut settings = Self::default();
        settings.window_state = window_state(&value);
        settings.window_zoom = crate::window_zoom::from_setting(value["nativeWindowZoom"].as_f64());
        if let Some(width) = value.get("nativeSidebarWidth").and_then(Value::as_f64).filter(|width| width.is_finite()) {
            settings.sidebar_width = width.round().clamp(280., 480.) as f32;
        }
        settings.locale = crate::i18n::open_locale(&value, crate::i18n::system_locale()).into();
        if let Some(theme) = value.get("theme").and_then(Value::as_str) {
            if matches!(theme, "light" | "dark" | "system") {
                settings.theme = theme.to_string();
            }
        }
        settings.workspace_theme = WorkspaceTheme::from_id(value["nativeWorkspaceTheme"].as_str().unwrap_or_default());
        for theme in WorkspaceTheme::ALL.into_iter().filter(|theme| *theme != WorkspaceTheme::Classic) {
            let saved = &value["nativeWorkspaceColors"][theme.id()];
            let mut colors = WorkspaceColors::default();
            for role in WorkspaceColor::ALL {
                colors.set(role, saved[role.id()].as_str().and_then(parse_text_color));
            }
            if colors != WorkspaceColors::default() { settings.workspace_colors.insert(theme, colors); }
            if let Some(appearance) = value["nativeWorkspaceAppearance"].get(theme.id()) {
                let mut appearance: WorkspaceAppearance = serde_json::from_value(appearance.clone()).unwrap_or_default();
                appearance.wallpaper.dim = appearance.wallpaper.dim.min(80);
                settings.workspace_appearance.insert(theme, appearance);
            }
        }
        if let Some(palette) = value.get("palette").and_then(Value::as_str) {
            if matches!(palette, "paper" | "stone" | "ink" | "sage" | "dusk" | "clay") {
                settings.palette = palette.to_string();
            }
        }
        if let Some(density) = value.get("density").and_then(Value::as_str) {
            if matches!(density, "comfortable" | "compact") {
                settings.density = density.to_string();
            }
        }
        if let Some(name) = value.get("profileNickname").and_then(Value::as_str) {
            settings.nickname = name.trim().to_string();
        }
        if let Some(path) = value.get("profileAvatar").and_then(Value::as_str) {
            settings.profile_avatar = path.trim().to_string();
        }
        settings.general.show_thinking = flag(&value, "showThinking", true);
        settings.general.collapse_thinking = flag(&value, "collapseThinking", false);
        settings.general.enter_to_send = flag(&value, "enterToSend", true);
        settings.general.notify_on_done = flag(&value, "notifyOnDone", settings.general.notify_on_done);
        settings.general.close_to_tray = flag(&value, "closeToTray", settings.general.close_to_tray);
        settings.general.minimize_to_tray = flag(&value, "minimizeToTray", false);
        settings.general.open_at_login = flag(&value, "openAtLogin", false);
        settings.general.check_updates = flag(&value, "checkUpdates", true);
        settings.daily_date = crate::usage::shanghai_today();
        if value["dailyUsage"]["date"].as_str() == Some(&settings.daily_date) { settings.daily_usage = crate::usage::day_from_value(&value["dailyUsage"]); }
        settings.setup_dismissed = flag(&value, "setupDismissed", false);
        settings.experience_memory = flag(&value, "experienceMemory", true);
        settings.proxy_enabled = flag(&value, "proxyEnabled", false);
        if let Some(url) = value.get("proxyUrl").and_then(Value::as_str) {
            settings.proxy_url = url.trim().to_string();
        }
        if let Some(wallpaper) = value.get("wallpaper").and_then(Value::as_str) {
            settings.wallpaper = match wallpaper {
                "xmark" | "rocket" | "orbit" | "space" | "stack" => "none".into(),
                _ => wallpaper.into(),
            };
        }
        settings.wallpaper_path = value.get("wallpaperPath").and_then(Value::as_str).unwrap_or("").into();
        settings.wallpaper_data_url = value.get("wallpaperDataUrl").and_then(Value::as_str).unwrap_or("").into();
        settings.wallpaper_dim = wallpaper_shade(&value);
        settings.wallpaper_auto_theme = flag(&value, "nativeWallpaperAutoTheme", true);
        settings.text_color = value["nativeTextColor"].as_str().and_then(parse_text_color);
        if let Some(icon) = value.get("appIcon").and_then(Value::as_str) {
            settings.app_icon = icon.to_string();
        }
        if let Some(mode) = value.get("accessMode").and_then(Value::as_str).filter(|mode| matches!(*mode, "safe" | "balanced" | "full")) {
            settings.access_mode = mode.to_string();
        } else {
            let config = crate::cli_config::summary().unwrap_or_default();
            settings.access_mode = if value.get("autoApprove").and_then(Value::as_bool) == Some(false) || config.permission_mode == "ask" { "safe" }
                else if config.yolo || config.permission_mode == "always-approve" { "full" } else { "balanced" }.into();
        }
        settings.project_order = string_list(value.get("projectOrder"));
        settings.session_order = string_list(value.get("sessionOrder"));
        settings.archived = string_list(value.get("archivedSessionIds"))
            .into_iter()
            .collect();
        settings.pinned = string_list(value.get("pinnedSessionIds"));
        settings.projects = clean_projects(value.get("projects"));
        settings.session_projects = clean_session_projects(value.get("sessionProjects"));
        settings.last_active_id = value
            .get("lastActiveId")
            .and_then(Value::as_str)
            .map(str::to_string);
        settings.open_tabs = string_list(value.get("openTabs"));
        settings.usage = usage::usage_from_desktop(&value, &usage::shanghai_today());
        settings
    }

    pub fn chinese(&self) -> bool {
        self.locale.starts_with("zh")
    }

    pub fn active_proxy(&self) -> Option<String> {
        let url = self.proxy_url.trim();
        if !self.proxy_enabled || url.is_empty() { return None; }
        Some(if url.contains("://") { url.to_string() } else { format!("http://{url}") })
    }
}

fn flag(value: &Value, key: &str, default: bool) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// Open the selected document with its registered application, without a command shell.
pub fn open_file(path: &std::path::Path) -> Result<(), String> {
    if !path.is_file() { return Err("文件不存在".into()); }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let operation: Vec<u16> = "open\0".encode_utf16().collect();
        let result = unsafe { windows_sys::Win32::UI::Shell::ShellExecuteW(std::ptr::null_mut(), operation.as_ptr(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), 1) } as isize;
        if result <= 32 { return Err(format!("无法打开文件（Windows 错误 {result}）")); }
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(program).arg(path).spawn().map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    pub context_size: Option<f64>,
    /// Largest advertised window. The CLI can start a session with a smaller one.
    pub max_context: Option<u64>,
    pub efforts: Vec<(String, String)>,
    pub default_effort: String,
}

impl ModelChoice {
    pub fn supports_context_switch(&self) -> bool {
        self.context_size == Some(crate::live_usage::CONTEXT_CAP_256K as f64)
            && self.max_context == Some(crate::live_usage::CONTEXT_WINDOW_500K)
    }
}

pub fn load_models() -> Vec<ModelChoice> {
    let path = crate::paths::grok_home().join("models_cache.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(map) = value.get("models").and_then(Value::as_object).or_else(|| value.as_object()) else {
        return Vec::new();
    };
    let mut models = Vec::new();
    for (key, rec) in map {
        let Some(record) = rec.as_object() else {
            continue;
        };
        let info = record.get("info").and_then(Value::as_object).unwrap_or(record);
        if info.get("id").is_none() && info.get("name").is_none() && info.get("reasoning_efforts").is_none() {
            continue;
        }
        let id = info
            .get("id")
            .or_else(|| info.get("model"))
            .and_then(Value::as_str)
            .unwrap_or(key)
            .trim()
            .to_string();
        if id.is_empty() {
            continue;
        }
        let name = info.get("name").and_then(Value::as_str).unwrap_or(&id).trim().to_string();
        let mut efforts = Vec::new();
        if let Some(raw) = info.get("reasoning_efforts").and_then(Value::as_array) {
            for item in raw {
                let eid = item
                    .get("value")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if eid.is_empty() {
                    continue;
                }
                let mut label = item.get("label").and_then(Value::as_str).unwrap_or(&eid).trim().to_string();
                if eid == "xhigh" && !label.to_ascii_lowercase().contains("extra") {
                    label = "Extra High".into();
                }
                efforts.push((eid, label));
            }
        }
        let default_effort = efforts
            .iter()
            .find(|(eid, _)| info.get("reasoning_effort").and_then(Value::as_str) == Some(eid))
            .map(|(eid, _)| eid.clone())
            .or_else(|| {
                info.get("reasoning_efforts")
                    .and_then(Value::as_array)
                    .and_then(|items| {
                        items.iter().find(|item| item.get("default").and_then(Value::as_bool) == Some(true))
                    })
                    .and_then(|item| item.get("value").or_else(|| item.get("id")).and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_default();
        models.push(ModelChoice {
            context_size: crate::model_info::model_context_size(&id, Some(rec.get("info").unwrap_or(rec))),
            max_context: info.get("context_windows").and_then(Value::as_array).into_iter().flatten()
                .filter_map(Value::as_u64).filter(|&size| size > 0).max(),
            id,
            name,
            efforts,
            default_effort,
        });
    }
    models.sort_by(|left, right| left.name.cmp(&right.name));
    models
}

pub fn models_from_cli(output: &str, cached: &[ModelChoice]) -> (Vec<ModelChoice>, Option<String>) {
    let mut text = String::new();
    let mut escape = false;
    for ch in output.chars() {
        if ch == '\u{1b}' { escape = true; continue; }
        if escape { if ch.is_ascii_alphabetic() { escape = false; } continue; }
        text.push(ch);
    }
    let mut default = None;
    let mut ids = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(start) = lower.find("default model:") {
            default = line[start + "default model:".len()..].split_whitespace().next().map(str::to_string);
        }
        let trimmed = line.trim_start();
        let bullet = trimmed.chars().next().filter(|ch| matches!(ch, '-' | '*' | '•'))
            .and_then(|ch| trimmed[ch.len_utf8()..].strip_prefix(char::is_whitespace))
            .and_then(|rest| rest.split_whitespace().next());
        let id = bullet.or_else(|| line.split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '.' | '_'))
            .find(|word| word.starts_with("grok-") || word.starts_with("grok.")));
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            if !ids.iter().any(|existing| existing == id) { ids.push(id.to_string()); }
        }
    }
    if let Some(id) = &default { if !ids.contains(id) { ids.insert(0, id.clone()); } }
    let models = ids.into_iter().map(|id| cached.iter().find(|model| model.id == id).cloned()
        .unwrap_or_else(|| ModelChoice { name: id.clone(), id, context_size: None, max_context: None, efforts: Vec::new(), default_effort: String::new() })).collect();
    (models, default)
}

pub fn save_nickname(name: &str) -> Result<(), String> {
    let name: String = name.trim().chars().take(24).collect();
    patch_json(&crate::paths::desktop_settings_path(), |obj| {
        obj.insert("profileNickname".into(), Value::String(name));
    })
}

pub fn refresh_usage_cache(log: &str, billing: Option<crate::usage::Billing>, live: &crate::live_usage::LiveTotals) -> Result<Option<AccountUsage>, String> {
    let today = crate::usage::shanghai_today();
    let mut usage = None;
    patch_json(&desktop_settings_path(), |desk| {
        crate::usage_cache::merge_live(desk, live, &today);
        crate::usage_cache::refresh(desk, log, billing, &today);
        usage = crate::usage::usage_from_desktop(&Value::Object(desk.clone()), &today);
    })?;
    Ok(usage)
}

fn wallpaper_shade(settings: &Value) -> u8 {
    let native = settings["nativeWallpaperShade"].as_f64();
    let legacy = settings["wallpaperDim"].as_f64().map(|shade| shade.clamp(0., 80.) * 0.4);
    native.or(legacy).unwrap_or(18.).clamp(0., 80.).round() as u8
}

pub fn parse_text_color(value: &str) -> Option<u32> {
    let value = value.trim();
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) { return None; }
    u32::from_str_radix(hex, 16).ok()
}

pub fn save_display_setting(key: &str, value: Value) -> Result<(), String> {
    save_display_setting_to(&desktop_settings_path(), key, value)
}

pub(crate) fn save_display_setting_to(path: &std::path::Path, key: &str, value: Value) -> Result<(), String> {
    if !matches!(key, "locale" | "theme" | "palette" | "density" | "wallpaper" | "nativeWallpaperShade"
        | "nativeWallpaperAutoTheme" | "nativeTextColor" | "nativeWorkspaceTheme" | "appIcon" | "experienceMemory" | "setupDismissed") {
        return Err("不支持的显示设置".into());
    }
    patch_json(path, |obj| {
        obj.insert(key.to_string(), value);
        if key == "locale" { obj.insert("localeChosen".into(), true.into()); }
    })
}

pub(crate) fn save_workspace_color_to(path: &std::path::Path, theme: WorkspaceTheme, role: WorkspaceColor,
    color: Option<u32>) -> Result<(), String> {
    patch_json(path, |settings| {
        let themes = settings.entry("nativeWorkspaceColors").or_insert_with(|| serde_json::json!({}));
        if !themes.is_object() { *themes = serde_json::json!({}); }
        let themes = themes.as_object_mut().unwrap();
        let entry = themes.entry(theme.id()).or_insert_with(|| serde_json::json!({}));
        if !entry.is_object() { *entry = serde_json::json!({}); }
        let entry = entry.as_object_mut().unwrap();
        if let Some(color) = color {
            entry.insert(role.id().into(), format!("#{color:06X}").into());
        } else {
            entry.remove(role.id());
            if entry.is_empty() { themes.remove(theme.id()); }
            if themes.is_empty() { settings.remove("nativeWorkspaceColors"); }
        }
    })
}

pub(crate) fn save_workspace_appearance(path: &std::path::Path, theme: WorkspaceTheme,
    appearance: &WorkspaceAppearance) -> Result<(), String> {
    let entry = serde_json::to_value(appearance).map_err(|err| err.to_string())?;
    patch_json(path, |settings| {
        let appearances = settings.entry("nativeWorkspaceAppearance").or_insert_with(|| serde_json::json!({}));
        if !appearances.is_object() { *appearances = serde_json::json!({}); }
        appearances.as_object_mut().unwrap().insert(theme.id().into(), entry);
    })
}

pub fn save_sidebar_order(sessions: Option<&[String]>, projects: Option<&[String]>) -> Result<(), String> {
    patch_json(&crate::paths::desktop_settings_path(), |obj| {
        if let Some(order) = sessions { obj.insert("sessionOrder".into(), serde_json::json!(order)); }
        if let Some(order) = projects { obj.insert("projectOrder".into(), serde_json::json!(order)); }
    })
}

pub fn read_wallpaper_image(path: &std::path::Path) -> Result<(String, String), String> {
    use base64::Engine;
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let format = image::guess_format(&bytes).map_err(|error| error.to_string())?;
    image::load_from_memory(&bytes).map_err(|error| format!("图片无法读取：{error}"))?;
    let data = format!("data:{};base64,{}", format.to_mime_type(), base64::engine::general_purpose::STANDARD.encode(&bytes));
    let path = path.display().to_string();
    Ok((path, data))
}

pub fn save_wallpaper_image(settings_path: &std::path::Path, image_path: &std::path::Path) -> Result<(String, String), String> {
    let (path, data) = read_wallpaper_image(image_path)?;
    patch_json(settings_path, |obj| {
        obj.insert("wallpaper".into(), "custom".into());
        obj.insert("wallpaperPath".into(), path.clone().into());
        obj.insert("wallpaperDataUrl".into(), data.clone().into());
    })?;
    Ok((path, data))
}

pub fn pick_wallpaper_file() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    { pick_files_win("选择图片", "图片\0*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp\0\0", false).into_iter().next() }
    #[cfg(not(windows))]
    { None }
}

pub fn save_proxy(enabled: bool, url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.chars().any(|ch| matches!(ch, '\r' | '\n' | '\0')) { return Err("代理地址无效".into()); }
    patch_json(&crate::paths::desktop_settings_path(), |obj| {
        obj.insert("proxyEnabled".into(), Value::Bool(enabled));
        obj.insert("proxyUrl".into(), Value::String(url.to_string()));
    })
}

pub fn load_session_draft(dir: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("desktop-ui.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.get("draft").and_then(Value::as_str).map(str::to_string)
}

pub fn save_session_draft(dir: &std::path::Path, draft: &str) -> Result<(), String> {
    patch_json(&dir.join("desktop-ui.json"), |obj| {
        obj.insert("draft".into(), Value::String(draft.to_string()));
        let version = obj.get("version").and_then(Value::as_u64).unwrap_or(0).max(4);
        obj.insert("version".into(), Value::from(version));
        obj.insert("savedAt".into(), Value::from(chrono::Utc::now().timestamp_millis()));
    })
}

pub fn session_stopped(dir: &std::path::Path) -> bool {
    std::fs::read_to_string(dir.join("desktop-ui.json")).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value["stopped"].as_bool()).unwrap_or(false)
}
pub fn save_session_stopped(dir: &std::path::Path, stopped: bool) -> Result<(), String> {
    // Sending another message in the same session normally leaves this flag
    // unchanged. Avoid an atomic file replacement and disk flush on every send.
    let path = dir.join("desktop-ui.json");
    let _guard = PATCH_LOCK.lock().map_err(|_| "设置文件锁失败".to_string())?;
    let mut changed = false;
    let body = edited_json(&path, |obj| {
        if obj.get("stopped").and_then(Value::as_bool) == Some(stopped) { return; }
        changed = true;
        obj.insert("stopped".into(), stopped.into());
        obj.insert("savedAt".into(), chrono::Utc::now().timestamp_millis().into());
    })?;
    if !changed { return Ok(()); }
    crate::file_store::write_atomic(&path, body.as_bytes()).map_err(|err| err.to_string())
}

pub fn save_navigation(path: &std::path::Path, active: Option<&str>, tabs: &[String]) -> Result<(), String> {
    patch_json(path, |obj| {
        obj.insert("lastActiveId".into(), active.map(|id| Value::String(id.to_string())).unwrap_or(Value::Null));
        obj.insert("openTabs".into(), Value::Array(tabs.iter().cloned().map(Value::String).collect()));
    })
}

pub fn save_sidebar_width(width: f32) -> Result<(), String> {
    patch_json(&desktop_settings_path(), |obj| {
        obj.insert("nativeSidebarWidth".into(), (width.round().clamp(280., 480.) as u64).into());
    })
}

#[derive(Clone, Copy, Debug)]
pub struct WindowState {
    pub x: f32, pub y: f32, pub width: f32, pub height: f32, pub maximized: bool,
}

fn window_state(value: &Value) -> Option<WindowState> {
    let bounds = value.get("windowBounds")?;
    let number = |key: &str| bounds.get(key).and_then(Value::as_f64).filter(|value| value.is_finite()).map(|value| value as f32);
    let state = WindowState { x: number("x")?, y: number("y")?, width: number("width")?.clamp(800., 10000.),
        height: number("height")?.clamp(520., 10000.), maximized: value.get("windowMaximized").and_then(Value::as_bool).unwrap_or(false) };
    Some(state)
}

pub fn save_window_state(state: WindowState) -> Result<(), String> {
    if ![state.x, state.y, state.width, state.height].iter().all(|number| number.is_finite()) { return Err("窗口位置无效".into()); }
    patch_json(&desktop_settings_path(), |obj| {
        obj.insert("windowBounds".into(), serde_json::json!({ "x": state.x, "y": state.y, "width": state.width, "height": state.height }));
        obj.insert("windowMaximized".into(), Value::Bool(state.maximized));
    })
}

pub fn install_avatar(src: &std::path::Path) -> Result<String, String> {
    install_avatar_in(&crate::paths::app_config_dir(), &crate::paths::desktop_settings_path(), src)
}

fn install_avatar_in(dir: &std::path::Path, settings: &std::path::Path, src: &std::path::Path) -> Result<String, String> {
    let ext = src.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = match ext.as_str() { "jpg" | "jpeg" => "jpg", "webp" => "webp", "gif" => "gif", "png" => "png", _ => return Err("只接受 png、jpg、webp、gif".into()) };
    let bytes = std::fs::read(src).map_err(|error| error.to_string())?;
    image::load_from_memory(&bytes).map_err(|error| format!("头像图片无法读取：{error}"))?;
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|error| error.to_string())?.as_nanos();
    let dest = dir.join(format!("profile-avatar-{}-{unique}.{ext}", std::process::id()));
    crate::file_store::write_atomic(&dest, &bytes).map_err(|error| error.to_string())?;
    let text = dest.display().to_string();
    let mut previous = String::new();
    if let Err(error) = patch_json(settings, |obj| {
        previous = obj.get("profileAvatar").and_then(Value::as_str).unwrap_or("").to_string();
        obj.insert("profileAvatar".into(), Value::String(text.clone()));
    }) {
        let _ = std::fs::remove_file(&dest);
        return Err(error);
    }
    remove_managed_avatar(dir, &previous);
    Ok(text)
}

fn remove_managed_avatar(dir: &std::path::Path, current: &str) {
    let path = std::path::Path::new(current);
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else { return; };
    if !(name.starts_with("profile-avatar-") || name.starts_with("profile-avatar.")) { return; }
    let Some(parent) = path.parent().and_then(|parent| parent.canonicalize().ok()) else { return; };
    if dir.canonicalize().ok().as_ref() == Some(&parent) { let _ = std::fs::remove_file(path); }
}

pub fn clear_avatar(current: &str) -> Result<(), String> {
    patch_json(&crate::paths::desktop_settings_path(), |obj| {
        obj.insert("profileAvatar".into(), Value::String(String::new()));
    })?;
    remove_managed_avatar(&crate::paths::app_config_dir(), current);
    Ok(())
}

pub fn pick_avatar_file() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        pick_files_win("选择头像", "图片\0*.png;*.jpg;*.jpeg;*.webp;*.gif\0\0", false).into_iter().next()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn pick_attachment_files() -> Vec<std::path::PathBuf> {
    #[cfg(windows)]
    { pick_files_win("选择附件", "所有文件\0*.*\0图片\0*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp\0\0", true) }
    #[cfg(not(windows))]
    { Vec::new() }
}

#[cfg(windows)]
fn pick_files_win(title_text: &str, filter_text: &str, multiple: bool) -> Vec<std::path::PathBuf> {
    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        hwnd_owner: isize,
        instance: isize,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: isize,
        template_name: *const u16,
        reserved: *mut core::ffi::c_void,
        reserved_dword: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn CommDlgExtendedError() -> u32;
    }
    if std::mem::size_of::<OpenFileNameW>() != 152 {
        return Vec::new();
    }
    let filter = wide(filter_text);
    let title = wide(title_text);
    let mut file = vec![0u16; if multiple { 65536 } else { 32768 }];
    let mut ofn = OpenFileNameW {
        struct_size: 0,
        hwnd_owner: 0,
        instance: 0,
        filter: filter.as_ptr(),
        custom_filter: std::ptr::null_mut(),
        max_custom_filter: 0,
        filter_index: 1,
        file: file.as_mut_ptr(),
        max_file: file.len() as u32,
        file_title: std::ptr::null_mut(),
        max_file_title: 0,
        initial_dir: std::ptr::null(),
        title: title.as_ptr(),
        flags: 0x80000 | 0x1000 | 0x800 | 0x4 | if multiple { 0x200 } else { 0 },
        file_offset: 0,
        file_extension: 0,
        def_ext: std::ptr::null(),
        cust_data: 0,
        hook: 0,
        template_name: std::ptr::null(),
        reserved: std::ptr::null_mut(),
        reserved_dword: 0,
        flags_ex: 0,
    };
    ofn.struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        let _ = unsafe { CommDlgExtendedError() };
        return Vec::new();
    }
    parse_open_file_selection(&file)
}

fn parse_open_file_selection(buffer: &[u16]) -> Vec<std::path::PathBuf> {
    let parts: Vec<String> = buffer.split(|unit| *unit == 0).take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy).collect();
    match parts.as_slice() {
        [] => Vec::new(),
        [path] => vec![std::path::PathBuf::from(path)],
        [folder, names @ ..] => names.iter().map(|name| std::path::Path::new(folder).join(name)).collect(),
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn save_access_mode(mode: &str, yolo: bool) -> Result<(), String> {
    save_preferences(mode, yolo, None)
}

pub struct Preferences<'a> {
    pub model: &'a str,
    pub locale: &'a str,
    pub general: GeneralSettings,
    pub memory: Option<bool>,
}

pub fn save_preferences(mode: &str, yolo: bool, form: Option<Preferences<'_>>) -> Result<(), String> {
    save_preferences_to(&desktop_settings_path(), &crate::cli_config::path(), mode, yolo, form)
}

fn save_preferences_to(desktop: &std::path::Path, cli: &std::path::Path, mode: &str, yolo: bool,
    form: Option<Preferences<'_>>) -> Result<(), String> {
    let (auto, permission) = match mode {
        "safe" => (false, "ask"),
        "balanced" => (true, "default"),
        "full" => (true, "always-approve"),
        _ => return Err("无效的访问模式".into()),
    };
    patch_json_and_config(desktop, cli, |obj| {
        obj.insert("accessMode".into(), Value::String(mode.to_string()));
        obj.insert("autoApprove".into(), Value::Bool(auto));
        if let Some(form) = &form {
            form.general.write(obj);
            obj.insert("locale".into(), form.locale.into());
            obj.insert("localeChosen".into(), true.into());
        }
    }, |config| {
        crate::cli_config::set(config, "ui", "permission_mode", permission.into())?;
        crate::cli_config::set(config, "ui", "yolo", (mode == "full" && yolo).into())?;
        if let Some(form) = &form {
            if let Some(enabled) = form.memory { crate::cli_config::set(config, "memory", "enabled", enabled.into())?; }
            if !form.model.is_empty() { crate::cli_config::set(config, "models", "default", form.model.into())?; }
        }
        Ok(())
    })
}

pub fn save_session_model(dir: &Path, config_path: &Path, model: &str, effort: &str) -> Result<(), String> {
    let update = |obj: &mut serde_json::Map<String, Value>| {
        if !model.is_empty() { obj.insert("current_model_id".into(), Value::String(model.to_string())); }
        if !effort.is_empty() { obj.insert("reasoning_effort".into(), Value::String(effort.to_string())); }
        else if !model.is_empty() { obj.remove("reasoning_effort"); }
    };
    let path = dir.join("summary.json");
    // A reasoning-only change belongs to this chat, even if its model differs from the default.
    if model.is_empty() { return patch_json(&path, update); }
    patch_json_and_config(&path, config_path, update, |config| {
        crate::cli_config::set(config, "models", "default", model.into())
    })
}

pub fn save_session_context_cap(dir: &std::path::Path, cap: u64, window: Option<u64>) -> Result<(), String> {
    let cap = crate::live_usage::normalize_context_cap(cap);
    patch_json(&dir.join("summary.json"), |obj| {
        if let Some(size) = window { obj.insert("context_window".into(), Value::from(size)); }
        // Older desktops only understand context_cap as an early compaction threshold.
        if cap == crate::live_usage::CONTEXT_CAP_256K { obj.insert("context_cap".into(), Value::from(cap)); }
        else { obj.remove("context_cap"); }
    })
}

// Validate both documents before writing. Restore the CLI file if the second replacement fails.
fn patch_json_and_config(
    json_path: &std::path::Path, config_path: &std::path::Path,
    edit_json: impl FnOnce(&mut serde_json::Map<String, Value>),
    edit_config: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let _json_guard = PATCH_LOCK.lock().map_err(|_| "设置文件锁失败".to_string())?;
    let _config_guard = crate::cli_config::WRITE_LOCK.lock().map_err(|_| "配置文件锁失败".to_string())?;
    let json = edited_json(json_path, edit_json)?;
    let previous = match std::fs::read(config_path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let mut config = crate::cli_config::read(config_path)?;
    edit_config(&mut config)?;
    crate::file_store::write_atomic(config_path, config.to_string().as_bytes()).map_err(|error| error.to_string())?;
    if let Err(error) = crate::file_store::write_atomic(json_path, json.as_bytes()) {
        let rollback = if let Some(bytes) = previous { crate::file_store::write_atomic(config_path, &bytes) }
            else { std::fs::remove_file(config_path) };
        return Err(match rollback {
            Ok(()) => format!("设置保存失败，CLI 配置已恢复：{error}"),
            Err(rollback) => format!("设置保存失败：{error}；CLI 配置恢复也失败：{rollback}"),
        });
    }
    Ok(())
}

pub fn save_session_flags(pinned: &[String], archived: &[String]) -> Result<(), String> {
    patch_json(&crate::paths::desktop_settings_path(), |obj| {
        obj.insert(
            "pinnedSessionIds".into(),
            Value::Array(pinned.iter().cloned().map(Value::String).collect()),
        );
        obj.insert(
            "archivedSessionIds".into(),
            Value::Array(archived.iter().cloned().map(Value::String).collect()),
        );
    })
}

pub fn rename_session_title(dir: &std::path::Path, title: &str) -> Result<(), String> {
    let title: String = title.trim().chars().take(200).collect();
    if title.is_empty() {
        return Err("标题不能为空".into());
    }
    patch_json(&dir.join("summary.json"), |obj| {
        obj.insert("generated_title".into(), Value::String(title.clone()));
        obj.insert("session_summary".into(), Value::String(title));
    })
}

/// Keep a concurrently saved user or CLI title, and never recreate a removed summary.
pub fn save_automatic_session_title(dir: &std::path::Path, id: &str, title: &str) -> Result<String, String> {
    let _guard = PATCH_LOCK.lock().map_err(|_| "设置文件锁失败".to_string())?;
    let path = dir.join("summary.json");
    let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
    let mut summary: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if summary.pointer("/info/id").and_then(Value::as_str) != Some(id) {
        return Err("会话摘要已变更".into());
    }
    let stored = crate::sessions::title_from_summary(&summary);
    if !crate::sessions::is_placeholder_title(stored) { return Ok(stored.into()); }
    summary["generated_title"] = title.into();
    summary["session_summary"] = title.into();
    let body = serde_json::to_vec_pretty(&summary).map_err(|error| error.to_string())?;
    crate::file_store::write_atomic(&path, &body).map_err(|error| error.to_string())?;
    Ok(title.to_string())
}

pub fn save_project_records(
    projects: &[crate::projects::Project],
    links: &HashMap<String, String>,
    order: &[String],
) -> Result<(), String> {
    let projects_json = Value::Array(
        projects
            .iter()
            .map(|project| {
                let dirs = Value::Array(project.dirs.iter().cloned().map(Value::String).collect());
                serde_json::json!({ "id": project.id, "name": project.name, "dirs": dirs })
            })
            .collect(),
    );
    let mut map = serde_json::Map::new();
    for (session, project) in links {
        map.insert(session.clone(), Value::String(project.clone()));
    }
    let order_json = Value::Array(order.iter().cloned().map(Value::String).collect());
    patch_json(&crate::paths::desktop_settings_path(), |obj| {
        obj.insert("projects".into(), projects_json);
        obj.insert("sessionProjects".into(), Value::Object(map));
        obj.insert("projectOrder".into(), order_json);
    })
}

static PATCH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn patch_json(path: &std::path::Path, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Result<(), String> {
    let _guard = PATCH_LOCK.lock().map_err(|_| "设置文件锁失败".to_string())?;
    let body = edited_json(path, edit)?;
    crate::file_store::write_atomic(path, body.as_bytes()).map_err(|err| err.to_string())
}

fn edited_json(path: &std::path::Path, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Result<String, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => "{}".into(),
        Err(err) => return Err(err.to_string()),
    };
    let mut value: Value = serde_json::from_str(&text).map_err(|err| format!("JSON 读取失败：{err}"))?;
    let Some(obj) = value.as_object_mut() else { return Err("不是对象".into()); };
    edit(obj);
    serde_json::to_string_pretty(&value).map_err(|err| err.to_string())
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_shade_migrates_legacy_values_and_preserves_native_zero() {
        assert_eq!(wallpaper_shade(&serde_json::json!({"wallpaperDim": 80})), 32);
        assert_eq!(wallpaper_shade(&serde_json::json!({"wallpaperDim": 45})), 18);
        assert_eq!(wallpaper_shade(&serde_json::json!({"wallpaperDim": 80, "nativeWallpaperShade": 0})), 0);
        assert_eq!(parse_text_color(" #345E80 "), Some(0x345e80));
        assert_eq!(parse_text_color("ffffff"), Some(0xffffff));
        assert_eq!(parse_text_color("#GGGGGG"), None);
        assert_eq!(parse_text_color("#FFFFFFFF"), None);
    }

    #[test]
    fn avatar_save_preserves_external_original_and_rolls_back_failed_settings() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("grok-avatar-{}-{unique}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let dir = root.join("app");
        let original = root.join("photo.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])).save(&original).unwrap();
        let settings = root.join("settings.json");
        std::fs::write(&settings, serde_json::json!({"profileAvatar": original.to_string_lossy()}).to_string()).unwrap();
        let saved = install_avatar_in(&dir, &settings, &original).unwrap();
        assert!(original.is_file());
        assert!(std::path::Path::new(&saved).is_file());
        std::fs::write(&settings, "{broken").unwrap();
        assert!(install_avatar_in(&dir, &settings, &original).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(std::path::Path::new(&saved).is_file());
        remove_managed_avatar(&dir, original.to_str().unwrap());
        assert!(original.is_file());
        remove_managed_avatar(&dir, &saved);
        assert!(!std::path::Path::new(&saved).exists());
        for file in [&original, &settings] { std::fs::remove_file(file).unwrap(); }
        std::fs::remove_dir(dir).unwrap(); std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn settings_model_list_keeps_cached_reasoning_and_default() {
        let cache = vec![ModelChoice { id: "grok-test".into(), name: "Test".into(), context_size: Some(256000.), max_context: Some(500000),
            efforts: vec![("high".into(), "High".into())], default_effort: "high".into() }];
        let (models, default) = models_from_cli("\u{1b}[32mDefault model: grok-test\u{1b}[0m\n - grok-test\n • custom-model\n", &cache);
        assert_eq!(default.as_deref(), Some("grok-test"));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].default_effort, "high");
        assert_eq!(models[0].context_size, Some(256000.));
        assert_eq!(models[0].max_context, Some(500000));
        assert_eq!(models[1].id, "custom-model");
    }

    #[test]
    fn settings_save_commits_staged_controls_and_preserves_immediate_values() {
        let dir = std::env::temp_dir().join(format!("grok-form-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let desk = dir.join("settings.json");
        let cli = dir.join("config.toml");
        std::fs::write(&desk, r#"{"enterToSend":true,"theme":"light","extension":{"keep":true}}"#).unwrap();
        std::fs::write(&cli, "[memory]\nenabled = false # keep\n").unwrap();
        let mut general = DesktopSettings::default().general;
        general.enter_to_send = false;
        assert!(!general.collapse_thinking);
        general.collapse_thinking = true;
        let form = Preferences { model: "chosen", locale: "zh-Hant", general, memory: Some(true) };
        save_preferences_to(&desk, &cli, "balanced", false, None).unwrap();
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&desk).unwrap()).unwrap();
        assert_eq!(read()["enterToSend"], true);
        assert_eq!(crate::cli_config::read(&cli).unwrap()["memory"]["enabled"].as_bool(), Some(false));
        save_preferences_to(&desk, &cli, "balanced", false, Some(form)).unwrap();
        let saved = read();
        assert_eq!(saved["enterToSend"], false);
        assert_eq!(saved["collapseThinking"], true);
        assert_eq!(saved["showThinking"], true);
        assert_eq!(saved["theme"], "light");
        assert_eq!(saved["extension"]["keep"], true);
        assert_eq!(saved["localeChosen"], true);
        assert_eq!(saved["locale"], "zh-Hant");
        let config = crate::cli_config::read(&cli).unwrap();
        assert_eq!(config["memory"]["enabled"].as_bool(), Some(true));
        assert_eq!(config["models"]["default"].as_str(), Some("chosen"));
        assert!(config.to_string().contains("# keep"));
        std::fs::remove_file(desk).unwrap();
        std::fs::remove_file(cli).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn settings_pair_refuses_corrupt_config_without_changing_json() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-config-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let json = dir.join("settings.json");
        let config = dir.join("config.toml");
        std::fs::write(&json, r#"{"keep":true}"#).unwrap();
        std::fs::write(&config, "[broken").unwrap();
        assert!(patch_json_and_config(&json, &config, |obj| { obj.insert("accessMode".into(), "full".into()); }, |_| Ok(())).is_err());
        assert_eq!(std::fs::read_to_string(&json).unwrap(), r#"{"keep":true}"#);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "[broken");
        std::fs::write(&config, "[ui]\nyolo = false # keep\n").unwrap();
        patch_json_and_config(&json, &config, |obj| { obj.insert("accessMode".into(), "full".into()); }, |doc| {
            crate::cli_config::set(doc, "ui", "yolo", true.into())
        }).unwrap();
        assert!(std::fs::read_to_string(&json).unwrap().contains("keep"));
        assert!(std::fs::read_to_string(&config).unwrap().contains("true # keep"));
        std::fs::remove_file(json).unwrap();
        std::fs::remove_file(config).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn windows_file_picker_decodes_single_and_multiple_files() {
        let single: Vec<u16> = "C:\\work\\a.txt\0\0".encode_utf16().collect();
        assert_eq!(parse_open_file_selection(&single), vec![std::path::PathBuf::from("C:\\work\\a.txt")]);
        let multiple: Vec<u16> = "C:\\work\0a.txt\0b.png\0\0".encode_utf16().collect();
        assert_eq!(parse_open_file_selection(&multiple), vec![
            std::path::Path::new("C:\\work").join("a.txt"),
            std::path::Path::new("C:\\work").join("b.png"),
        ]);
    }

    #[test]
    fn settings_patch_preserves_unknown_fields_and_refuses_invalid_json() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-settings-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"other":{"keep":true},"theme":"light"}"#).unwrap();
        patch_json(&path, |map| { map.insert("theme".into(), Value::String("dark".into())); }).unwrap();
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["other"]["keep"], true);
        assert_eq!(value["theme"], "dark");
        std::fs::write(&path, b"{bad json").unwrap();
        assert!(patch_json(&path, |_| {}).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{bad json");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn session_drafts_preserve_other_recovery_fields_and_newer_versions() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-native-draft-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("desktop-ui.json");
        std::fs::write(&path, r#"{"version":7,"pendingUserMessages":[{"text":"keep"}]}"#).unwrap();
        save_session_draft(&dir, "多行\n草稿").unwrap();
        assert_eq!(load_session_draft(&dir).unwrap(), "多行\n草稿");
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["version"], 7);
        assert_eq!(value["pendingUserMessages"][0]["text"], "keep");
        save_session_stopped(&dir, true).unwrap();
        assert!(session_stopped(&dir));
        save_session_stopped(&dir, false).unwrap();
        assert!(!session_stopped(&dir));
        let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        state["savedAt"] = 42.into();
        let unchanged = serde_json::to_vec(&state).unwrap();
        std::fs::write(&path, &unchanged).unwrap();
        save_session_stopped(&dir, false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), unchanged);
        assert_eq!(load_session_draft(&dir).unwrap(), "多行\n草稿");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
