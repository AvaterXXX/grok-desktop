//! Windows notification-area integration for the native window.

pub enum TrayAction { NewSession, Settings }

#[cfg(windows)]
mod platform {
    use super::TrayAction;
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_INDETERMINATE, TBPF_NOPROGRESS};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconW,
        NOTIFYICONDATAW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY};
    use windows_sys::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
        GetForegroundWindow, IsIconic, LoadIconW, PostMessageW, RegisterWindowMessageW, SetForegroundWindow, ShowWindow,
        TrackPopupMenu, HICON, IDI_APPLICATION, MF_GRAYED, MF_SEPARATOR, MF_STRING, SIZE_MINIMIZED, SW_HIDE, SW_RESTORE, SW_SHOW,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_SIZE};

    const MESSAGE: u32 = WM_APP + 117;
    const SUBCLASS: usize = 0x47524f4b;

    struct State {
        hwnd: HWND,
        icon: HICON,
        owns_icon: bool,
        taskbar_created: u32,
        taskbar_button_created: u32,
        busy_count: Cell<usize>,
        actions: RefCell<Vec<TrayAction>>,
        applied_progress: Cell<Option<bool>>,
        retry_progress_at: Cell<Option<Instant>>,
        icon_present: Cell<bool>,
        close_to_tray: Cell<bool>,
        minimize_to_tray: Cell<bool>,
        chinese: Cell<bool>,
        quitting: Cell<bool>,
    }

    pub struct Tray { state: Box<State> }

    impl Tray {
        pub fn new(window: &gpui::Window, close: bool, minimize: bool, chinese: bool, old_icon: bool) -> Result<Self, String> {
            let handle = HasWindowHandle::window_handle(window).map_err(|err| err.to_string())?;
            let RawWindowHandle::Win32(handle) = handle.as_raw() else { return Err("不是 Windows 窗口".into()); };
            let hwnd = handle.hwnd.get() as HWND;
            let (icon, owns_icon) = crate::app_icon::create_icon(old_icon, 32).map(|icon| (icon, true))
                .unwrap_or_else(|_| (unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }, false));
            if icon.is_null() { return Err("无法加载托盘图标".into()); }
            let state = Box::new(State {
                hwnd, icon, owns_icon,
                taskbar_created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
                taskbar_button_created: unsafe { RegisterWindowMessageW(wide("TaskbarButtonCreated").as_ptr()) },
                busy_count: Cell::new(0), actions: RefCell::default(), applied_progress: Cell::new(Some(false)), retry_progress_at: Cell::new(None),
                icon_present: Cell::new(false),
                close_to_tray: Cell::new(close), minimize_to_tray: Cell::new(minimize),
                chinese: Cell::new(chinese), quitting: Cell::new(false),
            });
            let ptr = (&*state as *const State) as usize;
            if unsafe { SetWindowSubclass(hwnd, Some(subclass), SUBCLASS, ptr) } == 0 {
                if owns_icon { unsafe { DestroyIcon(icon); } }
                return Err(format!("无法初始化托盘窗口：{}", std::io::Error::last_os_error()));
            }
            // The taskbar button remains usable when Explorer declines the notification icon.
            add_icon(&state);
            Ok(Self { state })
        }

        pub fn available(&self) -> bool { self.state.icon_present.get() }

        pub fn take_actions(&self) -> Vec<TrayAction> { self.state.actions.take() }

        pub fn set_busy_count(&self, count: usize) {
            let previous = self.state.busy_count.replace(count);
            if count != previous {
                refresh_tip(&self.state);
                if (previous == 0) != (count == 0) { self.state.retry_progress_at.set(None); }
            }
            sync_progress(&self.state);
        }

        pub fn set_icon(&mut self, old: bool) -> Result<(), String> {
            let icon = crate::app_icon::create_icon(old, 32)?;
            let mut data = data_for(&self.state); data.uFlags = NIF_ICON; data.hIcon = icon;
            if self.available() && unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
                unsafe { DestroyIcon(icon); }
                return Err(format!("托盘图标更新失败：{}", std::io::Error::last_os_error()));
            }
            if self.state.owns_icon { unsafe { DestroyIcon(self.state.icon); } }
            self.state.icon = icon; self.state.owns_icon = true; Ok(())
        }

        pub fn set_options(&self, close: bool, minimize: bool, chinese: bool) {
            self.state.close_to_tray.set(close);
            self.state.minimize_to_tray.set(minimize);
            if self.state.chinese.replace(chinese) != chinese { refresh_tip(&self.state); }
        }

        pub fn should_close_window(&self) -> bool {
            self.state.quitting.get() || !self.hide_if_enabled()
        }

        pub fn hide_if_enabled(&self) -> bool {
            if !self.state.close_to_tray.get() || !self.state.icon_present.get() { return false; }
            unsafe { ShowWindow(self.state.hwnd, SW_HIDE); }
            true
        }

        pub fn notify_done(&self, title: &str, force: bool) {
            if !self.state.icon_present.get() { return; }
            if !force && unsafe { GetForegroundWindow() } == self.state.hwnd { return; }
            let mut data = data_for(&self.state);
            data.uFlags = NIF_INFO;
            data.dwInfoFlags = NIIF_INFO;
            copy_wide(&mut data.szInfoTitle, "Grok Desktop");
            let text = if self.state.chinese.get() { format!("{title} 已完成") } else { format!("{title} finished") };
            copy_wide(&mut data.szInfo, &text);
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data); }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data_for(&self.state));
                RemoveWindowSubclass(self.state.hwnd, Some(subclass), SUBCLASS);
                if self.state.owns_icon { DestroyIcon(self.state.icon); }
            }
        }
    }

    fn data_for(state: &State) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = state.hwnd;
        data.uID = 1;
        data
    }

    fn add_icon(state: &State) -> bool {
        let mut data = data_for(state);
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.hIcon = state.icon;
        data.uCallbackMessage = MESSAGE;
        copy_wide(&mut data.szTip, &tray_tip(state));
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 };
        state.icon_present.set(added);
        added
    }

    fn tray_tip(state: &State) -> String {
        match (state.busy_count.get(), state.chinese.get()) {
            (0, _) => "Grok Desktop".into(),
            (n, true) => format!("Grok Desktop · {n} 个任务进行中"),
            (n, false) => format!("Grok Desktop · {n} running"),
        }
    }

    fn refresh_tip(state: &State) {
        if !state.icon_present.get() { return; }
        let mut data = data_for(state);
        data.uFlags = NIF_TIP;
        copy_wide(&mut data.szTip, &tray_tip(state));
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data); }
    }

    fn sync_progress(state: &State) {
        let busy = state.busy_count.get() != 0;
        if state.applied_progress.get() == Some(busy)
            || state.retry_progress_at.get().is_some_and(|at| Instant::now() < at) { return; }
        // GPUI initializes the window thread's COM apartment. Only transitions call Explorer.
        let result = (|| unsafe {
            let taskbar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            taskbar.HrInit()?;
            taskbar.SetProgressState(windows::Win32::Foundation::HWND(state.hwnd),
                if busy { TBPF_INDETERMINATE } else { TBPF_NOPROGRESS })
        })();
        if result.is_ok() {
            state.applied_progress.set(Some(busy));
            state.retry_progress_at.set(None);
        } else {
            state.applied_progress.set(None);
            state.retry_progress_at.set(Some(Instant::now() + Duration::from_secs(5)));
        }
    }

    unsafe extern "system" fn subclass(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, data: usize) -> LRESULT {
        let state = &*(data as *const State);
        if state.taskbar_created != 0 && message == state.taskbar_created { add_icon(state); }
        if state.taskbar_button_created != 0 && message == state.taskbar_button_created {
            state.applied_progress.set(Some(false));
            state.retry_progress_at.set(None);
        }
        if message == MESSAGE {
            match lparam as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_window(hwnd),
                WM_RBUTTONUP => show_menu(state),
                _ => {}
            }
            return 0;
        }
        if message == WM_SIZE && wparam as u32 == SIZE_MINIMIZED && state.icon_present.get() && state.close_to_tray.get() && state.minimize_to_tray.get() {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            ShowWindow(hwnd, SW_HIDE);
            return result;
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }

    unsafe fn show_menu(state: &State) {
        let menu = CreatePopupMenu();
        if menu.is_null() { return; }
        let chinese = state.chinese.get();
        let count = state.busy_count.get();
        let busy = if count == 0 { if chinese { "空闲".into() } else { "Idle".into() } }
            else if chinese { format!("运行中 · {count}") } else { format!("Running · {count}") };
        let title = format!("Grok Desktop  v{}", crate::updates::desktop_version());
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&title).as_ptr());
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&busy).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let open = if chinese { "显示窗口" } else { "Show window" };
        let new = if chinese { "新建会话" } else { "New session" };
        let settings = if chinese { "设置" } else { "Settings" };
        let quit = if chinese { "退出 Grok Desktop" } else { "Quit Grok Desktop" };
        AppendMenuW(menu, MF_STRING, 1, wide(open).as_ptr());
        AppendMenuW(menu, MF_STRING, 2, wide(new).as_ptr());
        AppendMenuW(menu, MF_STRING, 3, wide(settings).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, 4, wide(quit).as_ptr());
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        SetForegroundWindow(state.hwnd);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, state.hwnd, std::ptr::null());
        DestroyMenu(menu);
        match choice {
            1 => show_window(state.hwnd),
            2 | 3 => {
                state.actions.borrow_mut().push(if choice == 2 { TrayAction::NewSession } else { TrayAction::Settings });
                show_window(state.hwnd);
            }
            4 => { state.quitting.set(true); PostMessageW(state.hwnd, WM_CLOSE, 0, 0); }
            _ => {}
        }
    }

    unsafe fn show_window(hwnd: HWND) {
        ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(hwnd);
    }

    fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() }
    fn copy_wide(dst: &mut [u16], text: &str) {
        let size = dst.len().saturating_sub(1);
        for (out, unit) in dst.iter_mut().take(size).zip(text.encode_utf16()) { *out = unit; }
    }
}

#[cfg(not(windows))]
mod platform {
    pub struct Tray;
    impl Tray {
        pub fn new(_: &gpui::Window, _: bool, _: bool, _: bool, _: bool) -> Result<Self, String> { Err("当前平台尚不支持系统托盘".into()) }
        pub fn set_icon(&mut self, _: bool) -> Result<(), String> { Ok(()) }
        pub fn set_options(&self, _: bool, _: bool, _: bool) {}
        pub fn available(&self) -> bool { false }
        pub fn take_actions(&self) -> Vec<super::TrayAction> { Vec::new() }
        pub fn set_busy_count(&self, _: usize) {}
        pub fn should_close_window(&self) -> bool { true }
        pub fn hide_if_enabled(&self) -> bool { false }
        pub fn notify_done(&self, _: &str, _: bool) {}
    }
}

pub use platform::Tray;
