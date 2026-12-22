//! One native process per data profile. A second launch restores the existing window.
//! Windows kernel handles disappear on exit/crash; no stale pid/lock files.
#[cfg(windows)]
mod platform {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject};
    static ACTIVE_EVENT: AtomicIsize = AtomicIsize::new(0);
    static WINDOW: AtomicIsize = AtomicIsize::new(0);

    pub struct Instance { mutex: isize, event: isize }
    impl Instance {
        fn requested(&self) -> bool { unsafe { WaitForSingleObject(self.event as HANDLE, 0) == WAIT_OBJECT_0 } }
    }
    impl Drop for Instance {
        fn drop(&mut self) {
            let _ = ACTIVE_EVENT.compare_exchange(self.event, 0, Ordering::SeqCst, Ordering::SeqCst);
            unsafe { CloseHandle(self.event as HANDLE); CloseHandle(self.mutex as HANDLE); }
        }
    }
    fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(Some(0)).collect() }
    fn acquire_key(key: &str) -> Result<Option<Instance>, String> {
        // Create the event first so a concurrent second launch can always signal it.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, wide(&format!("Local\\GrokNative-{key}-activate")).as_ptr()) };
        if event.is_null() { return Err(std::io::Error::last_os_error().to_string()); }
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, wide(&format!("Local\\GrokNative-{key}")).as_ptr()) };
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if mutex.is_null() { let error = std::io::Error::last_os_error().to_string(); unsafe { CloseHandle(event); } return Err(error); }
        if already_exists {
            let notified = unsafe { SetEvent(event) } != 0;
            let error = if notified { None } else { Some(std::io::Error::last_os_error().to_string()) };
            unsafe { CloseHandle(event); CloseHandle(mutex); }
            return error.map_or(Ok(None), Err);
        }
        Ok(Some(Instance { mutex: mutex as isize, event: event as isize }))
    }
    pub fn acquire() -> Result<Option<Instance>, String> {
        // Match the settings store, even if GROK_HOME differs, to prevent concurrent writes.
        let path = crate::paths::app_config_dir();
        let path = path.canonicalize().unwrap_or(path).to_string_lossy().replace('/', "\\").trim_start_matches("\\\\?\\").to_lowercase();
        let hash = path.bytes().fold(0xcbf29ce484222325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100000001b3));
        let instance = acquire_key(&format!("{hash:016x}"))?;
        if let Some(instance) = &instance { ACTIVE_EVENT.store(instance.event, Ordering::SeqCst); }
        Ok(instance)
    }
    pub fn attach_window(window: &gpui::Window) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() { WINDOW.store(handle.hwnd.get(), Ordering::SeqCst); }
        }
    }
    pub fn poll_activation() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE};
        let event = ACTIVE_EVENT.load(Ordering::SeqCst);
        let window = WINDOW.load(Ordering::SeqCst);
        if event == 0 || window == 0 { return; }
        unsafe {
            if WaitForSingleObject(event as HANDLE, 0) != WAIT_OBJECT_0 { return; }
            if IsIconic(window as _) != 0 || IsWindowVisible(window as _) == 0 { ShowWindow(window as _, SW_RESTORE); }
            SetForegroundWindow(window as _);
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn second_launch_signals_first_and_exit_releases_the_profile() {
            let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let key = format!("test-{}-{unique}", std::process::id());
            let first = acquire_key(&key).unwrap().unwrap();
            assert!(!first.requested());
            assert!(acquire_key(&key).unwrap().is_none());
            assert!(first.requested()); assert!(!first.requested());
            let different = acquire_key(&format!("{key}-other")).unwrap().unwrap();
            drop(first); assert!(acquire_key(&key).unwrap().is_some()); drop(different);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    pub struct Instance;
    pub fn acquire() -> Result<Option<Instance>, String> { Ok(Some(Instance)) }
    pub fn attach_window(_: &gpui::Window) {}
    pub fn poll_activation() {}
}
pub use platform::*;
