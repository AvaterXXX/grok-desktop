use std::sync::{Arc, OnceLock};

pub fn github_mark() -> Arc<gpui::Image> {
    static IMAGE: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    IMAGE.get_or_init(|| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, include_bytes!("../resources/github.svg").to_vec()))).clone()
}

pub fn image(old: bool) -> Arc<gpui::Image> {
    static NEW: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    static OLD: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    let slot = if old { &OLD } else { &NEW };
    slot.get_or_init(|| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, if old {
        include_bytes!("../../../../assets/icons/old/icon-64.png").to_vec()
    } else { include_bytes!("../../../../assets/icon-64.png").to_vec() }))).clone()
}

fn ico(old: bool) -> &'static [u8] {
    if old { include_bytes!("../../../../assets/icons/old/icon.ico") } else { include_bytes!("../../../../assets/icon.ico") }
}

#[cfg(windows)]
pub fn create_icon(old: bool, size: i32) -> Result<windows_sys::Win32::UI::WindowsAndMessaging::HICON, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::CreateIconFromResourceEx;
    let bytes = ico(old);
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut entries = (0..count).filter_map(|i| {
        let entry = bytes.get(6 + i * 16..22 + i * 16)?;
        let width = if entry[0] == 0 { 256 } else { entry[0] as i32 };
        let length = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        Some(((width - size).abs(), bytes.get(offset..offset.checked_add(length)?)?))
    }).collect::<Vec<_>>();
    entries.sort_by_key(|(distance, _)| *distance);
    for (_, data) in entries {
        let icon = unsafe { CreateIconFromResourceEx(data.as_ptr(), data.len() as u32, 1, 0x00030000, size, size, 0) };
        if !icon.is_null() { return Ok(icon); }
    }
    Err(format!("无法加载应用图标：{}", std::io::Error::last_os_error()))
}

#[cfg(windows)]
pub struct WindowIcons {
    hwnd: windows_sys::Win32::Foundation::HWND,
    small: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    large: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
}

#[cfg(windows)]
impl WindowIcons {
    pub fn new(window: &gpui::Window, old: bool) -> Result<Self, String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?.as_raw() else { return Err("不是 Windows 窗口".into()); };
        let mut icons = Self { hwnd: handle.hwnd.get() as _, small: std::ptr::null_mut(), large: std::ptr::null_mut() };
        icons.set(old)?; Ok(icons)
    }

    pub fn set(&mut self, old: bool) -> Result<(), String> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, SendMessageW, WM_SETICON, ICON_SMALL, ICON_BIG};
        let small = create_icon(old, 16)?;
        let large = match create_icon(old, 32) { Ok(icon) => icon, Err(error) => { unsafe { DestroyIcon(small); } return Err(error); } };
        unsafe {
            SendMessageW(self.hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
            SendMessageW(self.hwnd, WM_SETICON, ICON_BIG as usize, large as isize);
            if !self.small.is_null() { DestroyIcon(self.small); }
            if !self.large.is_null() { DestroyIcon(self.large); }
        }
        self.small = small; self.large = large; Ok(())
    }
}

#[cfg(windows)]
impl Drop for WindowIcons {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, IsWindow, SendMessageW, WM_SETICON, ICON_SMALL, ICON_BIG};
        unsafe {
            if IsWindow(self.hwnd) != 0 { SendMessageW(self.hwnd, WM_SETICON, ICON_SMALL as usize, 0); SendMessageW(self.hwnd, WM_SETICON, ICON_BIG as usize, 0); }
            if !self.small.is_null() { DestroyIcon(self.small); }
            if !self.large.is_null() { DestroyIcon(self.large); }
        }
    }
}

#[cfg(not(windows))]
pub struct WindowIcons;
#[cfg(not(windows))]
impl WindowIcons {
    pub fn new(_: &gpui::Window, _: bool) -> Result<Self, String> { Ok(Self) }
    pub fn set(&mut self, _: bool) -> Result<(), String> { Err("当前平台尚未接入应用图标切换".into()) }
}

pub fn update_shortcuts(old: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let icon = crate::paths::app_config_dir().join(if old { "native-icon-old.ico" } else { "native-icon-new.ico" });
        crate::file_store::write_atomic(&icon, ico(old)).map_err(|error| error.to_string())?;
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        // Values are passed as environment data, never interpolated into PowerShell code.
        let script = r#"$ErrorActionPreference = 'Stop'
$shell = New-Object -ComObject WScript.Shell
$roots = @([Environment]::GetFolderPath('DesktopDirectory'), [Environment]::GetFolderPath('StartMenu'), (Join-Path $env:APPDATA 'Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar'))
foreach ($root in $roots) {
  if (-not (Test-Path -LiteralPath $root)) { continue }
  foreach ($file in (Get-ChildItem -LiteralPath $root -Filter '*.lnk' -File -Recurse -ErrorAction SilentlyContinue)) {
    $shortcut = $shell.CreateShortcut($file.FullName)
    if ($shortcut.TargetPath -and [string]::Equals([IO.Path]::GetFullPath($shortcut.TargetPath), $env:GROK_NATIVE_EXE, [StringComparison]::OrdinalIgnoreCase)) {
      $shortcut.IconLocation = $env:GROK_NATIVE_ICON + ',0'
      $shortcut.Save()
    }
  }
}"#;
        let mut command = std::process::Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-Command", script]).env("GROK_NATIVE_ICON", icon).env("GROK_NATIVE_EXE", executable)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).creation_flags(0x08000000);
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let started = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return if status.success() { Ok(()) } else { Err("快捷方式图标更新失败".into()) },
                Ok(None) if started.elapsed() < std::time::Duration::from_secs(10) => std::thread::sleep(std::time::Duration::from_millis(50)),
                result => { let _ = child.kill(); let _ = child.wait(); return Err(result.err().map(|error| error.to_string()).unwrap_or_else(|| "快捷方式图标更新超时".into())); }
            }
        }
    }
    #[cfg(not(windows))]
    { let _ = old; Ok(()) }
}
