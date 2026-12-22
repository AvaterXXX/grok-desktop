//! User-controlled login startup. Does not change the registry during launch.

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ};

    const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const NAME: &str = "GrokDesktopNative";

    fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(std::iter::once(0)).collect() }
    fn registry_error(code: u32) -> String { std::io::Error::from_raw_os_error(code as i32).to_string() }

    fn open(access: u32) -> Result<HKEY, String> {
        let mut key = std::ptr::null_mut();
        let result = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(KEY).as_ptr(), 0, access, &mut key) };
        if result != ERROR_SUCCESS { Err(registry_error(result)) } else { Ok(key) }
    }

    pub fn enabled() -> Result<bool, String> {
        let key = open(KEY_QUERY_VALUE)?;
        let mut kind = 0;
        let mut length = 0;
        let name = wide(NAME);
        let result = unsafe { RegQueryValueExW(key, name.as_ptr(), std::ptr::null(), &mut kind, std::ptr::null_mut(), &mut length) };
        if result == ERROR_FILE_NOT_FOUND { unsafe { RegCloseKey(key); } return Ok(false); }
        if result != ERROR_SUCCESS { unsafe { RegCloseKey(key); } return Err(registry_error(result)); }
        if kind != REG_SZ || length > 32768 { unsafe { RegCloseKey(key); } return Ok(false); }
        let mut bytes = vec![0u8; length as usize];
        let result = unsafe { RegQueryValueExW(key, name.as_ptr(), std::ptr::null(), &mut kind, bytes.as_mut_ptr(), &mut length) };
        unsafe { RegCloseKey(key); }
        if result != ERROR_SUCCESS { return Err(registry_error(result)); }
        let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|unit| *unit != 0).collect();
        let command = String::from_utf16_lossy(&units);
        let current = std::env::current_exe().map_err(|err| err.to_string())?;
        Ok(command.trim().trim_matches('"').eq_ignore_ascii_case(&current.to_string_lossy()))
    }

    pub fn set(enabled: bool) -> Result<(), String> {
        let command = if enabled {
            let exe = std::env::current_exe().map_err(|err| err.to_string())?;
            Some(wide(&format!("\"{}\"", exe.display())))
        } else { None };
        let key = open(KEY_SET_VALUE)?;
        let name = wide(NAME);
        let result = if let Some(command) = command {
            unsafe { RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, command.as_ptr() as *const u8, (command.len() * 2) as u32) }
        } else {
            unsafe { RegDeleteValueW(key, name.as_ptr()) }
        };
        unsafe { RegCloseKey(key); }
        if result != ERROR_SUCCESS && result != ERROR_FILE_NOT_FOUND { Err(registry_error(result)) } else { Ok(()) }
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn enabled() -> Result<bool, String> { Ok(false) }
    pub fn set(_: bool) -> Result<(), String> { Err("当前平台尚不支持开机自启".into()) }
}

pub use platform::{enabled, set};
