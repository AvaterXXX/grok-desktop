//! The Windows application menu uses the same commands and ordering as the Electron menu.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Command {
    NewSession = 0x8100,
    Settings,
    HideToTray,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    TogglePlan,
    Reload,
    DeveloperTools,
    ActualSize,
    ZoomIn,
    ZoomOut,
    FullScreen,
    CheckUpdates,
    Releases,
    Repository,
    About,
}

enum Entry {
    Item(Command, &'static str, &'static str),
    Separator,
}

use Command::*;
use Entry::{Item, Separator};

impl Command {
    pub fn action(self) -> Box<dyn gpui::Action> {
        use crate::{input, shell};
        match self {
            NewSession => Box::new(shell::NewChat),
            Settings => Box::new(shell::OpenSettings),
            HideToTray => Box::new(shell::HideWindow),
            Quit => Box::new(shell::Quit),
            Undo => Box::new(input::Undo),
            Redo => Box::new(input::Redo),
            Cut => Box::new(input::Cut),
            Copy => Box::new(input::Copy),
            Paste => Box::new(input::Paste),
            SelectAll => Box::new(input::SelectAll),
            TogglePlan => Box::new(shell::TogglePlan),
            Reload => Box::new(shell::ReloadWindow),
            DeveloperTools => Box::new(shell::ToggleDeveloperTools),
            ActualSize => Box::new(shell::ResetZoom),
            ZoomIn => Box::new(shell::ZoomIn),
            ZoomOut => Box::new(shell::ZoomOut),
            FullScreen => Box::new(shell::ToggleFullScreen),
            CheckUpdates => Box::new(shell::CheckWindowUpdates),
            Releases => Box::new(shell::OpenReleases),
            Repository => Box::new(shell::OpenRepository),
            About => Box::new(shell::OpenAbout),
        }
    }
}

const GROUPS: &[(&str, &[Entry])] = &[
    ("file", &[
        Item(NewSession, "newSession", "Ctrl+N"),
        Item(Settings, "settings", "Ctrl+,"),
        Separator,
        Item(HideToTray, "hideToTray", "Ctrl+H"),
        Item(Quit, "quit", "Ctrl+Q"),
    ]),
    ("edit", &[
        Item(Undo, "undo", "Ctrl+Z"),
        Item(Redo, "redo", "Ctrl+Y"),
        Separator,
        Item(Cut, "cut", "Ctrl+X"),
        Item(Copy, "copy", "Ctrl+C"),
        Item(Paste, "paste", "Ctrl+V"),
        Item(SelectAll, "selectAll", "Ctrl+A"),
    ]),
    ("view", &[
        Item(TogglePlan, "togglePlan", "Ctrl+P"),
        Separator,
        Item(Reload, "reload", "Ctrl+R"),
        Item(DeveloperTools, "developerTools", "Ctrl+Shift+I"),
        Separator,
        Item(ActualSize, "actualSize", "Ctrl+0"),
        Item(ZoomIn, "zoomIn", "Ctrl++"),
        Item(ZoomOut, "zoomOut", "Ctrl+-"),
        Separator,
        Item(FullScreen, "fullScreen", "F11"),
    ]),
    ("help", &[
        Item(CheckUpdates, "checkUpdates", ""),
        Item(Releases, "releases", ""),
        Item(Repository, "repository", ""),
        Separator,
        Item(About, "about", ""),
    ]),
];

fn command_from_id(id: u16) -> Option<Command> {
    GROUPS.iter().flat_map(|(_, entries)| entries.iter()).find_map(|entry| match entry {
        Item(command, _, _) if *command as u16 == id => Some(*command),
        _ => None,
    })
}

fn label(locale: &str, key: &str) -> String {
    crate::i18n::text(locale, &format!("windowMenu.{key}"))
        .replace("{version}", crate::updates::desktop_version())
}

#[cfg(windows)]
mod platform {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::{Cell, RefCell};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_F10, VK_MENU, VK_SHIFT};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateMenu, CreatePopupMenu, DestroyMenu, GetWindowLongPtrW, PostMessageW,
        SetMenu, GWL_STYLE, HMENU, MF_POPUP, MF_SEPARATOR, MF_STRING, SC_KEYMENU, WM_ACTIVATE,
        WM_APP, WM_CANCELMODE, WM_COMMAND, WM_ENTERMENULOOP, WM_EXITMENULOOP, WM_KEYDOWN,
        WM_NCDESTROY, WM_STYLECHANGED, WM_SYSCOMMAND, WM_SYSKEYDOWN, WS_CAPTION,
    };

    const SUBCLASS: usize = 0x47524f4d;
    const HIDE_MENU: u32 = WM_APP + 124;

    struct OwnedMenu(HMENU);

    impl OwnedMenu {
        fn into_raw(self) -> HMENU {
            let handle = self.0;
            std::mem::forget(self);
            handle
        }
    }

    impl Drop for OwnedMenu {
        fn drop(&mut self) { unsafe { DestroyMenu(self.0); } }
    }

    struct State {
        hwnd: HWND,
        locale: RefCell<String>,
        menu: RefCell<Option<(String, OwnedMenu)>>,
        attached: Cell<bool>,
        in_menu_loop: Cell<bool>,
        alive: Cell<bool>,
        dispatch: Box<dyn Fn(Command)>,
    }

    pub struct WindowMenu { state: Box<State> }

    impl WindowMenu {
        pub fn new(window: &gpui::Window, locale: &str, dispatch: impl Fn(Command) + 'static) -> Result<Self, String> {
            let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
            let RawWindowHandle::Win32(handle) = handle.as_raw() else { return Err("不是 Windows 窗口".into()); };
            let state = Box::new(State {
                hwnd: handle.hwnd.get() as HWND,
                locale: RefCell::new(locale.into()),
                menu: RefCell::new(None),
                attached: Cell::new(false),
                in_menu_loop: Cell::new(false),
                alive: Cell::new(true),
                dispatch: Box::new(dispatch),
            });
            let data = (&*state as *const State) as usize;
            if unsafe { SetWindowSubclass(state.hwnd, Some(subclass), SUBCLASS, data) } == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(Self { state })
        }

        pub fn set_locale(&self, locale: &str) { *self.state.locale.borrow_mut() = locale.into(); }
    }

    impl Drop for WindowMenu {
        fn drop(&mut self) {
            if self.state.alive.get() {
                unsafe {
                    RemoveWindowSubclass(self.state.hwnd, Some(subclass), SUBCLASS);
                    self.state.hide();
                }
            }
            self.state.release_attached_menu();
        }
    }

    impl State {
        fn release_attached_menu(&self) {
            // Windows owns destruction of a menu that remains assigned to a closing window.
            if self.attached.replace(false) {
                if let Some((_, menu)) = self.menu.borrow_mut().take() { menu.into_raw(); }
            }
        }

        fn menu_allowed(&self) -> bool {
            unsafe { (GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32 & WS_CAPTION) == WS_CAPTION }
        }

        unsafe fn show(&self) -> bool {
            if self.attached.get() { return true; }
            if !self.menu_allowed() { return false; }
            let locale = self.locale.borrow().clone();
            let mut slot = self.menu.borrow_mut();
            if slot.as_ref().is_none_or(|(language, _)| *language != locale) {
                let Some(menu) = build_menu(&locale) else { return false; };
                *slot = Some((locale, menu));
            }
            let handle = slot.as_ref().unwrap().1.0;
            drop(slot);
            let attached = SetMenu(self.hwnd, handle) != 0;
            self.attached.set(attached);
            attached
        }

        unsafe fn hide(&self) {
            if self.attached.get() && SetMenu(self.hwnd, null_mut()) != 0 { self.attached.set(false); }
        }

        unsafe fn toggle_from_key(&self) {
            if self.attached.get() {
                self.hide();
            } else if self.show() {
                // Dispatch through the normal message loop so Windows handles arrows, Escape and selection.
                PostMessageW(self.hwnd, WM_SYSCOMMAND, SC_KEYMENU as usize, 0);
            }
        }
    }

    unsafe fn build_menu(locale: &str) -> Option<OwnedMenu> {
        let bar = CreateMenu();
        if bar.is_null() { return None; }
        let bar = OwnedMenu(bar);
        for (title, entries) in GROUPS {
            let menu = CreatePopupMenu();
            if menu.is_null() { return None; }
            let menu = OwnedMenu(menu);
            for entry in *entries {
                let ok = match entry {
                    Separator => AppendMenuW(menu.0, MF_SEPARATOR, 0, std::ptr::null()),
                    Item(command, key, accelerator) => {
                        let mut text = label(locale, key);
                        if !accelerator.is_empty() { text.push('\t'); text.push_str(accelerator); }
                        AppendMenuW(menu.0, MF_STRING, *command as usize, wide(&text).as_ptr())
                    }
                };
                if ok == 0 { return None; }
            }
            if AppendMenuW(bar.0, MF_POPUP, menu.0 as usize, wide(&label(locale, title)).as_ptr()) == 0 { return None; }
            menu.into_raw();
        }
        Some(bar)
    }

    fn wide(label: &str) -> Vec<u16> { label.encode_utf16().chain(Some(0)).collect() }

    unsafe extern "system" fn subclass(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, data: usize) -> LRESULT {
        let state = &*(data as *const State);
        match message {
            WM_KEYDOWN | WM_SYSKEYDOWN if wparam as u16 == VK_F10 && GetKeyState(i32::from(VK_SHIFT)) >= 0
                && GetKeyState(i32::from(VK_CONTROL)) >= 0 && GetKeyState(i32::from(VK_MENU)) >= 0 => {
                if lparam & (1 << 30) == 0 { state.toggle_from_key(); }
                return 0;
            }
            // The Electron app deliberately suppresses the bare Alt menu gesture on Windows.
            WM_SYSCOMMAND if wparam & 0xfff0 == SC_KEYMENU as usize && lparam == 0 && !state.attached.get() => {
                return 0;
            }
            WM_ENTERMENULOOP if wparam == 0 => state.in_menu_loop.set(true),
            WM_EXITMENULOOP if wparam == 0 => {
                state.in_menu_loop.set(false);
                PostMessageW(hwnd, HIDE_MENU, 0, 0);
            }
            WM_ACTIVATE if wparam as u16 == 0 => {
                if state.attached.get() { PostMessageW(hwnd, HIDE_MENU, 0, 0); }
            }
            WM_CANCELMODE => {
                if state.attached.get() { PostMessageW(hwnd, HIDE_MENU, 0, 0); }
            }
            WM_STYLECHANGED if !state.menu_allowed() => {
                if state.attached.get() { PostMessageW(hwnd, HIDE_MENU, 0, 0); }
            }
            HIDE_MENU => {
                if !state.in_menu_loop.get() { state.hide(); }
                return 0;
            }
            WM_COMMAND if lparam == 0 && wparam >> 16 == 0 => {
                if let Some(command) = command_from_id(wparam as u16) {
                    PostMessageW(hwnd, HIDE_MENU, 0, 0);
                    (state.dispatch)(command);
                    return 0;
                }
            }
            WM_NCDESTROY => {
                state.alive.set(false);
                state.release_attached_menu();
                RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

#[cfg(not(windows))]
mod platform {
    pub struct WindowMenu;
    impl WindowMenu {
        pub fn new(_: &gpui::Window, _: &str, _: impl Fn(super::Command) + 'static) -> Result<Self, String> { Ok(Self) }
        pub fn set_locale(&self, _: &str) {}
    }
}

pub use platform::WindowMenu;
