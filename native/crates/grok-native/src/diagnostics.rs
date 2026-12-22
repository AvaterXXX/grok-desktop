//! Diagnostics deliberately accept only fixed event names and numeric/boolean fields.
use std::{collections::VecDeque, sync::{Mutex, OnceLock}};
use serde_json::{json, Value};

pub fn record(kind: &'static str, ok: bool, elapsed_ms: u64) {
    let mut events = ring().lock().unwrap_or_else(|poison| poison.into_inner());
    if events.len() == 600 { events.pop_front(); }
    events.push_back(json!({"at": chrono::Utc::now().to_rfc3339(), "type": kind,
        "details": {"ok": ok, "elapsedMs": elapsed_ms}}));
}

fn ring() -> &'static Mutex<VecDeque<Value>> {
    static RING: OnceLock<Mutex<VecDeque<Value>>> = OnceLock::new();
    RING.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub fn report(settings: &crate::desktop::DesktopSettings, sessions: usize, agents: usize, busy: usize) -> Value {
    json!({"schemaVersion": 1, "generatedAt": chrono::Utc::now().to_rfc3339(),
        "privacy": {"messageBodiesIncluded": false, "credentialsIncluded": false, "localPathsIncluded": false},
        "app": {"version": crate::updates::desktop_version(), "runtime": "GPUI", "nativeVersion": env!("CARGO_PKG_VERSION")},
        "system": {"platform": std::env::consts::OS, "arch": std::env::consts::ARCH, "locale": settings.locale},
        "runtime": {"openAgents": agents, "busyAgents": busy, "sessionCount": sessions},
        "settings": {"theme": settings.theme, "density": settings.density, "locale": settings.locale,
            "accessMode": settings.access_mode, "showThinking": settings.general.show_thinking, "closeToTray": settings.general.close_to_tray,
            "minimizeToTray": settings.general.minimize_to_tray, "proxyEnabled": settings.proxy_enabled, "checkUpdates": settings.general.check_updates},
        "events": ring().lock().unwrap_or_else(|poison| poison.into_inner()).clone()})
}
