//! Native Grok Desktop window. GPUI draws this page on the GPU.
//! DirectX on Windows. No Chromium, no WebView.
//! Shares the existing application's settings and session data.
//!
//! Ported so far, read from the Electron sources:
//! sessions index (`src/sessions.js`), project grouping
//! (`src/project-dirs.js`, `renderer/sidebar-model.js`), chat rows,
//! desktop settings, memory entries, skill names, time labels
//! (`renderer/time-format.js`), model rates (`src/model-info.js`),
//! usage / quota cache (`src/usage.js`), chat Markdown
//! (`renderer/markdown.js`), file-change stats (`src/diff.js`), and tool
//! cards (`renderer/tool-presentation.js`).
//! This is a work-in-progress port: see `native/PORTING_STATUS.md` for the
//! remaining functional and visual differences from the Electron release.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod acp;
mod app_icon;
mod autostart;
mod attachments;
mod cli;
mod cli_config;
mod desktop;
mod diagnostics;
mod diff;
mod file_store;
mod file_preview;
mod history;
mod hooks;
mod i18n;
mod input;
mod integrations;
mod instance;
mod library;
mod live_usage;
mod markdown;
mod media;
mod model_info;
mod paths;
mod projects;
mod sessions;
mod shell;
mod slash;
mod sidebar;
mod time_format;
mod tools;
mod tray;
mod usage;
mod usage_cache;
mod updates;
mod wallpaper;
mod window_menu;
mod window_zoom;
mod work;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};

fn main() {
    updates::wait_for_previous_process();
    let _instance = match instance::acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => { eprintln!("无法取得应用实例锁：{error}"); return; }
    };
    Application::new().run(|cx: &mut App| {
        input::bind_keys(cx);
        shell::bind_keys(cx);
        let settings = desktop::DesktopSettings::load();
        let saved = settings.window_state;
        let window_size = saved.map(|state| size(px(state.width), px(state.height))).unwrap_or(size(px(1280.), px(800.)));
        let mut bounds = Bounds::centered(None, window_size, cx);
        if let Some(state) = saved {
            let x = state.x + 80f32.min(state.width / 2.);
            let y = state.y + 40f32.min(state.height / 2.);
            if cx.displays().iter().any(|display| {
                let area = display.bounds();
                x >= f32::from(area.origin.x) && x < f32::from(area.origin.x + area.size.width)
                    && y >= f32::from(area.origin.y) && y < f32::from(area.origin.y + area.size.height)
            }) { bounds.origin = point(px(state.x), px(state.y)); }
        }
        cx.open_window(
            WindowOptions {
                window_bounds: Some(if saved.is_some_and(|state| state.maximized) { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) }),
                window_min_size: Some(size(px(800.), px(520.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(format!("Grok Desktop v{}", updates::desktop_version()).into()),
                    ..Default::default()
                }),
                focus: true,
                ..Default::default()
            },
            move |window, cx| {
                let shell = cx.new(|cx| {
                    let mut shell = shell::Shell::new(settings, cx);
                    shell.observe_window(window, cx);
                    shell
                });
                let composer = shell.read(cx).composer.clone();
                let weak_shell = shell.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak_shell.upgrade().map(|shell| shell.read(cx).should_close_window()).unwrap_or(true)
                });
                let focus = composer.read(cx).focus_handle.clone();
                window.focus(&focus);
                shell
            },
        )
        .expect("打开窗口失败");
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
