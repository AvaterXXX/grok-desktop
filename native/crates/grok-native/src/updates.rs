//! The same release endpoint and official CLI updater used by the Electron host.
use std::{path::Path, process::Command, time::Duration};
use serde_json::Value;

pub const RELEASES: &str = "https://github.com/AvaterXXX/grok-desktop/releases";

/// Start the same native executable, waiting on this process before opening a window.
pub fn restart_native() -> Result<(), String> {
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command.arg("--native-restart-after").arg(std::process::id().to_string())
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)] { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    command.spawn().map(|_| ()).map_err(|error| error.to_string())
}

pub fn wait_for_previous_process() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some("--native-restart-after") { return; }
    let Some(pid) = args.get(2).and_then(|arg| arg.parse::<u32>().ok()).filter(|pid| *pid != std::process::id()) else { return; };
    #[cfg(windows)] unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::{OpenProcess, WaitForSingleObject}};
        let handle = OpenProcess(0x00100000, 0, pid);
        if !handle.is_null() { WaitForSingleObject(handle, u32::MAX); CloseHandle(handle); }
    }
    #[cfg(not(windows))] { let _ = pid; std::thread::sleep(Duration::from_millis(500)); }
}

pub fn desktop_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| serde_json::from_str::<Value>(include_str!("../../../../package.json"))
        .expect("package.json")["version"].as_str().expect("product version").into())
}

#[derive(Clone, Debug)]
pub struct Release { pub current: String, pub latest: String, pub has_update: bool, pub url: String }

fn version_parts(version: &str) -> Vec<u64> {
    version.trim_start_matches(['v', 'V']).split('.').map(|part| {
        part.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
    }).collect()
}

pub fn parse_release(text: &str, current: &str) -> Result<Release, String> {
    let data: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let latest = data["tag_name"].as_str().or_else(|| data["name"].as_str()).unwrap_or("").trim_start_matches(['v', 'V']);
    if latest.is_empty() { return Err("Release version is missing".into()); }
    let (mut a, mut b) = (version_parts(latest), version_parts(current));
    let len = a.len().max(b.len()); a.resize(len, 0); b.resize(len, 0);
    let url = data["html_url"].as_str().filter(|value| url::Url::parse(value).is_ok_and(|url|
        url.scheme() == "https" && url.host_str() == Some("github.com") && url.path().starts_with("/AvaterXXX/grok-desktop/releases")))
        .unwrap_or(RELEASES).to_string();
    Ok(Release { current: current.into(), latest: latest.into(), has_update: a > b, url })
}

pub fn check_desktop(proxy: Option<&str>) -> Result<Release, String> {
    #[cfg(windows)]
    let binary = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("System32/curl.exe");
    #[cfg(not(windows))]
    let binary = std::path::PathBuf::from("curl");
    let mut command = Command::new(binary);
    command.args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https",
        "--connect-timeout", "5", "--max-time", "10", "--max-filesize", "1048576", "--user-agent", "grok-desktop",
        "--header", "Accept: application/vnd.github+json", "https://api.github.com/repos/AvaterXXX/grok-desktop/releases/latest"]);
    crate::cli::apply_proxy(&mut command, proxy);
    parse_release(&crate::integrations::run_command(command, Duration::from_secs(12))?, desktop_version())
}

#[derive(Clone, Debug)]
pub struct CliUpdate { pub current: String, pub latest: String, pub has_update: bool, pub installer: String }

pub fn parse_cli(text: &str) -> Result<CliUpdate, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let data = text.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(Value::is_object)
        .or_else(|| serde_json::from_str::<Value>(text).ok().filter(Value::is_object)).ok_or("Invalid CLI update response")?;
    if let Some(error) = data.get("error").filter(|error| !error.is_null() && error.as_str() != Some("")) { return Err(error.to_string()); }
    let current = data["currentVersion"].as_str().unwrap_or("").to_string();
    let latest = data["latestVersion"].as_str().unwrap_or("").to_string();
    Ok(CliUpdate { has_update: data["updateAvailable"] == true && !latest.is_empty() && latest != current,
        current, latest, installer: data["installer"].as_str().unwrap_or("").trim().to_ascii_lowercase() })
}

pub fn check_cli(cli: &Path, cwd: &Path, proxy: Option<&str>) -> Result<CliUpdate, String> {
    parse_cli(&crate::integrations::run(cli, cwd, &["update".into(), "--check".into(), "--json".into()], proxy, Duration::from_secs(15))?)
}

pub fn should_restart(before: &CliUpdate, after: Option<&CliUpdate>, output: &str) -> bool {
    let output = output.to_ascii_lowercase();
    if output.contains("installed successfully") || output.contains("successfully installed") { return true; }
    if let Some(after) = after.filter(|after| !before.current.is_empty() && !after.current.is_empty()) {
        if after.current != before.current { return true; }
    }
    if output.contains("already up to date") { return false; }
    if after.is_some_and(|after| !before.current.is_empty() && after.current == before.current) { return false; }
    before.installer != "winget"
}

pub fn install_cli(before: &CliUpdate, cli: &Path, cwd: &Path, proxy: Option<&str>) -> Result<bool, String> {
    let mut command = if before.installer == "winget" {
        let mut command = Command::new("winget.exe");
        command.args(["upgrade", "--id", "xAI.GrokBuild", "-e", "--accept-package-agreements", "--accept-source-agreements"]); command
    } else { crate::integrations::cli_command(cli, &["update".into()])? };
    if cwd.is_dir() { command.current_dir(cwd); }
    crate::cli::apply_proxy(&mut command, proxy);
    let output = crate::integrations::run_command(command, Duration::from_secs(300))?;
    let after = check_cli(cli, cwd, proxy).ok();
    Ok(should_restart(before, after.as_ref(), &output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_and_cli_checks_preserve_update_decisions() {
        let release = parse_release(r#"{"tag_name":"v0.2.27","html_url":"file:///wrong"}"#, "0.2.26").unwrap();
        assert!(release.has_update); assert_eq!(release.url, RELEASES);
        assert!(!parse_release(r#"{"tag_name":"v0.2.26"}"#, "0.2.26.0").unwrap().has_update);
        let before = parse_cli("\u{feff}checking\n{\"currentVersion\":\"1\",\"latestVersion\":\"2\",\"updateAvailable\":true,\"installer\":\"winget\"}").unwrap();
        assert!(before.has_update); assert!(!should_restart(&before, Some(&before), ""));
        assert!(!should_restart(&before, None, "already up to date"));
        assert!(should_restart(&before, None, "Successfully installed"));
        assert!(parse_cli(r#"{"error":"offline","updateAvailable":true}"#).is_err());
    }
}
