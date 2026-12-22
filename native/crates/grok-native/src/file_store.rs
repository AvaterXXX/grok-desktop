//! Atomic replacement for files shared with the existing desktop application.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    write(path, data, true)
}

pub fn write_new_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    write(path, data, false)
}

fn write(path: &Path, data: &[u8], replace: bool) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file has no parent"))?;
    fs::create_dir_all(parent)?;
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file has no name"))?;
    let (temp, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".{}.native-{}-{id}.tmp", name.to_string_lossy(), std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        publish_file(&temp, path, replace)
    })();
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

#[cfg(windows)]
fn publish_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" { fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32; }
    // Use the same extended-length path form as Rust's filesystem calls.
    // Encoded project names can make session paths exceed Win32 MAX_PATH.
    let directory = to.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).canonicalize()?;
    let source = directory.join(from.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?);
    let target = directory.join(to.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?);
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let flags = 0x8 | u32::from(replace);
    // Readers on Windows can briefly hold the previous file without delete sharing.
    // Retry replacement only, keeping the existing file intact if the lock persists.
    let mut delays = [3, 7, 15, 30].into_iter();
    loop {
        if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), flags) } != 0 { return Ok(()); }
        let error = io::Error::last_os_error();
        if !replace || !matches!(error.raw_os_error(), Some(5 | 32 | 33)) { return Err(error); }
        let Some(delay) = delays.next() else { return Err(error); };
        std::thread::sleep(std::time::Duration::from_millis(delay));
    }
}

#[cfg(not(windows))]
fn publish_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace { return fs::rename(from, to); }
    fs::hard_link(from, to)?;
    let _ = fs::remove_file(from);
    Ok(())
}
