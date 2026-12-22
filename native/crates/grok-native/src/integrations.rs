//! Noninteractive plugin and MCP commands. Work runs off the GPUI thread.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Plugin {
    pub name: String,
    pub description: String,
    pub status: String,
    pub scope: String,
}

#[derive(Clone, Debug)]
pub struct McpServer {
    pub name: String,
    pub line: String,
    pub scope: String,
    pub transport: String,
    pub enabled: bool,
}

pub fn plugins(json: &str) -> Result<Vec<Plugin>, String> {
    let value: Value = serde_json::from_str(json).map_err(|err| format!("插件列表格式无效：{err}"))?;
    if let Some(error) = value.get("error").and_then(Value::as_str).filter(|message| !message.is_empty()) {
        if value.get("items").and_then(Value::as_array).is_none_or(Vec::is_empty) { return Err(error.to_string()); }
    }
    let list = value.as_array().or_else(|| value.get("items").and_then(Value::as_array))
        .ok_or_else(|| "插件列表不是数组".to_string())?;
    Ok(list.iter().filter_map(|item| {
        let name = string(item, &["name", "id"]);
        if name.is_empty() { return None; }
        let mut status = string(item, &["status"]);
        if status.is_empty() { status = if item.get("enabled").and_then(Value::as_bool) == Some(false) { "disabled" } else { "installed" }.into(); }
        Some(Plugin { name, description: string(item, &["description"]), status,
            scope: string(item, &["marketplace", "scope"]) })
    }).collect())
}

pub fn mcp_servers(json: &str) -> Result<Vec<McpServer>, String> {
    let trimmed = json.trim();
    if !trimmed.starts_with(['{', '[']) {
        if trimmed.is_empty() || trimmed.to_ascii_lowercase().contains("no mcp servers") { return Ok(Vec::new()); }
        return Ok(trimmed.lines().filter_map(|line| {
            let name = line.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '-' || ch == '*').split_whitespace().next()?;
            let lower = name.to_ascii_lowercase();
            if ["name", "server", "mcp"].iter().any(|prefix| lower.starts_with(prefix)) { return None; }
            Some(McpServer { name: name.into(), line: line.trim().into(), scope: String::new(), transport: String::new(), enabled: true })
        }).collect());
    }
    let value: Value = serde_json::from_str(json).map_err(|err| format!("MCP 列表格式无效：{err}"))?;
    if let Some(error) = value.get("error").and_then(Value::as_str).filter(|message| !message.is_empty()) {
        return Err(error.to_string());
    }
    let parse = |name: String, item: &Value| {
        let status = string(item, &["status"]).to_ascii_lowercase();
        McpServer { name, line: string(item, &["line", "command"]), scope: string(item, &["scope", "source"]), transport: string(item, &["transport", "type"]),
            enabled: item.get("enabled").and_then(Value::as_bool).unwrap_or(!status.contains("disabled")) }
    };
    let inner = value.get("servers").unwrap_or(&value);
    if let Some(items) = inner.as_array() {
        return Ok(items.iter().filter_map(|item| {
            let name = item.as_str().map(str::to_string).unwrap_or_else(|| string(item, &["name", "id"]));
            (!name.is_empty()).then(|| parse(name, item))
        }).collect());
    }
    if let Some(items) = inner.as_object() {
        return Ok(items.iter().map(|(name, item)| parse(name.clone(), item)).collect());
    }
    Err("MCP 列表不是数组或对象".into())
}

/// Split the existing command input without involving a shell or losing Windows path separators.
pub fn mcp_command_parts(command: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    let mut started = false;
    for ch in command.chars() {
        if ch == '"' { quoted = !quoted; started = true; }
        else if ch.is_whitespace() && !quoted {
            if started { parts.push(std::mem::take(&mut token)); started = false; }
        } else { token.push(ch); started = true; }
    }
    if quoted { return Err("命令中的双引号未闭合".into()); }
    if started { parts.push(token); }
    if parts.first().is_none_or(String::is_empty) { return Err("填写名称和命令".into()); }
    Ok(parts)
}

fn string(value: &Value, keys: &[&str]) -> String {
    keys.iter().find_map(|key| value.get(*key).and_then(Value::as_str).filter(|text| !text.is_empty())).unwrap_or("").to_string()
}

fn batch_command(cli: &Path, args: &[String]) -> Result<String, String> {
    let path = cli.to_str().ok_or("CLI 路径无法读取")?;
    let safe = |text: &str| !text.chars().any(|ch| matches!(ch, '"' | '%' | '!' | '^' | '&' | '|' | '<' | '>' | '\r' | '\n' | '\0'));
    if !safe(path) || args.iter().any(|arg| !safe(arg)) {
        return Err("批处理版 CLI 无法安全处理此参数；请使用 grok.exe".into());
    }
    let mut command = format!("\"\"{path}\"");
    for arg in args { command.push_str(&format!(" \"{arg}\"")); }
    command.push('"');
    Ok(command)
}

pub fn cli_command(cli: &Path, args: &[String]) -> Result<Command, String> {
    let ext = cli.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let command = if ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat") {
        let raw = batch_command(cli, args)?;
        let mut command = Command::new("cmd.exe");
        command.args(["/d", "/v:off", "/s", "/c"]);
        #[cfg(windows)]
        { use std::os::windows::process::CommandExt; command.raw_arg(raw); }
        #[cfg(not(windows))]
        command.arg(raw);
        command
    } else {
        let mut command = Command::new(cli);
        command.args(args);
        command
    };
    Ok(command)
}

pub fn run(cli: &Path, cwd: &Path, args: &[String], proxy: Option<&str>, timeout: Duration) -> Result<String, String> {
    if !cli.is_file() { return Err("未检测到 grok CLI".into()); }
    let mut command = cli_command(cli, args)?;
    if cwd.is_dir() { command.current_dir(cwd); }
    crate::cli::apply_proxy(&mut command, proxy);
    run_command(command, timeout)
}

/// Bounded subprocess execution shared by CLI integrations and update checks.
pub fn run_command(mut command: Command, timeout: Duration) -> Result<String, String> {
    command.env("OTEL_SDK_DISABLED", "true").env("OTEL_TRACES_EXPORTER", "none")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    let mut child = command.spawn().map_err(|err| format!("启动 CLI 失败：{err}"))?;
    let stdout = child.stdout.take().ok_or("CLI 没有输出管道")?;
    let stderr = child.stderr.take().ok_or("CLI 没有错误管道")?;
    let (output_tx, output_rx) = std::sync::mpsc::channel();
    let error_tx = output_tx.clone();
    std::thread::spawn(move || { let _ = output_tx.send((true, read_output(stdout))); });
    std::thread::spawn(move || { let _ = error_tx.send((false, read_output(stderr))); });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                #[cfg(windows)]
                { use std::os::windows::process::CommandExt;
                    let _ = Command::new("taskkill.exe").args(["/PID", &child.id().to_string(), "/T", "/F"])
                        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x08000000).status(); }
                let _ = child.kill(); let _ = child.wait();
                return Err("CLI 操作超时".into());
            }
            Err(error) => { let _ = child.kill(); let _ = child.wait(); return Err(error.to_string()); }
        }
    };
    // A CLI child may leave inherited pipe handles open in a descendant. Joining
    // the reader threads would wait forever even after the requested process exited.
    let (stdout, stderr) = collect_output(output_rx, timeout.saturating_sub(started.elapsed()).min(Duration::from_secs(2)))?;
    if !status.success() {
        return Err(if !stderr.is_empty() { stderr } else if !stdout.is_empty() { stdout } else { format!("CLI 操作失败：{status}") });
    }
    Ok(if stdout.trim().is_empty() { stderr } else { stdout })
}

fn collect_output(receiver: std::sync::mpsc::Receiver<(bool, Result<String, String>)>, timeout: Duration) -> Result<(String, String), String> {
    let deadline = Instant::now() + timeout;
    let (mut stdout, mut stderr) = (String::new(), String::new());
    for _ in 0..2 {
        let (is_stdout, result) = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| "CLI 已退出，但输出管道没有正常关闭；操作结果未能完整读取".to_string())?;
        if is_stdout { stdout = result?; } else { stderr = result?; }
    }
    Ok((stdout, stderr))
}

fn read_output(mut pipe: impl Read) -> Result<String, String> {
    let mut result = Vec::new();
    let mut bytes = [0u8; 8192];
    let mut truncated = false;
    loop {
        let count = match pipe.read(&mut bytes) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("读取 CLI 输出失败：{error}")),
        };
        if count == 0 { break; }
        let remaining = (2 * 1024 * 1024usize).saturating_sub(result.len());
        truncated |= count > remaining;
        result.extend_from_slice(&bytes[..count.min(remaining)]);
    }
    if truncated { return Err("CLI 输出超过 2 MiB，未能完整读取".into()); }
    Ok(String::from_utf8_lossy(&result).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_page_preserves_list_lines_and_quoted_command_arguments() {
        let servers = mcp_servers("MCP servers:\n - files  stdio user\n - db  http project\n").unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].name, "files");
        assert_eq!(servers[0].line, "- files  stdio user");
        assert!(mcp_servers("No MCP servers configured").unwrap().is_empty());
        assert_eq!(mcp_command_parts(r#""C:\Program Files\node.exe" -y "C:\my folder" """#).unwrap(),
            vec![r"C:\Program Files\node.exe", "-y", r"C:\my folder", ""]);
        assert_eq!(mcp_command_parts("npx -y server").unwrap(), vec!["npx", "-y", "server"]);
        assert!(mcp_command_parts("npx \"unclosed").is_err());
    }
    #[test]
    fn parse_lists_and_reject_batch_metacharacters() {
        let installed = plugins(r#"[{"name":"x","enabled":false,"description":"hello"}]"#).unwrap();
        assert_eq!(installed[0].status, "disabled");
        assert_eq!(plugins(r#"[{"name":"x","marketplace":"","scope":"user"}]"#).unwrap()[0].scope, "user");
        assert_eq!(plugins(r#"{"error":"offline","items":[]}"#).unwrap_err(), "offline");
        assert_eq!(mcp_servers(r#"{"error":"offline"}"#).unwrap_err(), "offline");
        let servers = mcp_servers(r#"[{"name":"test","transport":"stdio","enabled":false}]"#).unwrap();
        assert_eq!(servers[0].name, "test");
        assert!(!servers[0].enabled);
        assert!(batch_command(Path::new("C:\\path with spaces\\grok.cmd"), &["safe arg".into()]).is_ok());
        assert!(batch_command(Path::new("C:\\grok.cmd"), &["x & dangerous".into()]).is_err());
    }

    #[test]
    fn completed_cli_with_an_inherited_open_pipe_does_not_stay_busy() {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send((true, Ok("[]".into()))).unwrap();
        // The other pipe remains open, exactly as when a child inherits stderr.
        let started = Instant::now();
        assert!(collect_output(receiver, Duration::from_millis(10)).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(sender);
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send((false, Ok(String::new()))).unwrap();
        sender.send((true, Ok("[]".into()))).unwrap();
        assert_eq!(collect_output(receiver, Duration::from_secs(1)).unwrap(), ("[]".into(), String::new()));
    }
}
