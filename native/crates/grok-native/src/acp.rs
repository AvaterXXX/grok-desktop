//! Speaks the same ACP stdio protocol as `src/acp.js`.
//! Spawns `grok agent [--always-approve] stdio` and forwards session updates.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "terminal_process.rs"]
mod terminal_process;
use terminal_process::TerminalProcess;

const EFFORT_NOT_AVAILABLE: &str = "unknown reasoning_effort value";

#[derive(Clone)]
pub struct Agent {
    shared: Arc<Shared>,
}

/// Payloads stay in their per-session FIFO. Only the wakeup is coalesced, so
/// the CLI reader never waits for a frame or loses a chunk when the UI is busy.
#[derive(Clone)]
pub struct LiveSender {
    events: Sender<LiveEvent>,
    wake: Option<smol::channel::Sender<()>>,
}

impl LiveSender {
    pub fn new(events: Sender<LiveEvent>, wake: Option<smol::channel::Sender<()>>) -> Self {
        Self { events, wake }
    }

    pub fn send(&self, event: LiveEvent) -> Result<(), mpsc::SendError<LiveEvent>> {
        self.events.send(event)?;
        if let Some(wake) = &self.wake { let _ = wake.try_send(()); }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessMode { Safe, Balanced, Full, FullYolo }

impl AccessMode {
    pub fn from_setting(mode: &str) -> Self {
        match mode { "full" => Self::Full, "balanced" => Self::Balanced, _ => Self::Safe }
    }

    pub fn from_settings(mode: &str, yolo: bool) -> Self {
        if mode == "full" && yolo { Self::FullYolo } else { Self::from_setting(mode) }
    }

    fn full_access(self) -> bool { matches!(self, Self::Full | Self::FullYolo) }

    fn session_meta(self) -> Value {
        json!({ "yoloMode": self == Self::FullYolo, "autoMode": self == Self::Balanced })
    }
}

#[derive(Default)]
struct ModelWindows {
    offered: HashMap<String, Vec<u64>>,
    selected: Option<(String, u64)>,
}

impl ModelWindows {
    fn include_cached_choices(&mut self, models: &[crate::desktop::ModelChoice]) {
        use crate::live_usage::{CONTEXT_CAP_256K, CONTEXT_WINDOW_500K};
        // During startup ACP may publish only the default size. This cache is a
        // hint to request a switch, never evidence that a switch succeeded.
        for m in models {
            if m.supports_context_switch() {
                self.offered.entry(m.id.clone()).or_insert_with(|| vec![CONTEXT_CAP_256K, CONTEXT_WINDOW_500K]);
            }
        }
    }

    fn target(&self, model: &str, cap: u64) -> Option<u64> {
        use crate::live_usage::{CONTEXT_CAP_256K, CONTEXT_WINDOW_500K};
        let choices = self.offered.get(model)?;
        if !choices.contains(&CONTEXT_CAP_256K) || !choices.contains(&CONTEXT_WINDOW_500K) { return None; }
        Some(if cap == CONTEXT_WINDOW_500K { CONTEXT_WINDOW_500K } else { CONTEXT_CAP_256K })
    }
}

#[derive(Clone)]
struct DesiredConfiguration {
    generation: u64,
    model: String,
    effort: String,
    context_cap: u64,
}

struct Shared {
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<TerminalProcess>>,
    pending: Mutex<HashMap<u64, SyncSender<Result<Value, String>>>>,
    prompt_tracker: Mutex<PromptTracker>,
    next_id: AtomicU64,
    session_id: Mutex<String>,
    child_session_ids: Mutex<HashSet<String>>,
    model: Mutex<String>,
    effort: Mutex<String>,
    effort_options: (Mutex<Option<EffortOptions>>, Condvar),
    configuration: Mutex<()>,
    desired_configuration: Mutex<Option<DesiredConfiguration>>,
    windows: Mutex<ModelWindows>,
    configuration_generation: AtomicU64,
    cwd: PathBuf,
    extra_roots: Vec<PathBuf>,
    authorized_roots: Vec<PathBuf>,
    read_grants: Mutex<HashSet<PathBuf>>,
    hydrate: AtomicBool,
    access_mode: AccessMode,
    proxy: Option<String>,
    tx: LiveSender,
    terminals: Mutex<HashMap<String, Arc<Term>>>,
    host_approvals: Mutex<HashMap<String, HostApproval>>,
    stopping: AtomicBool,
    next_term: AtomicU64,
}

struct EffortOptions {
    session_id: String,
    received_at: Instant,
    values: Vec<String>,
}

#[derive(Default)]
struct PromptTracker {
    active: Option<(u64, u64)>,
    generation: u64,
    foreground_id: Option<String>,
    saw_foreground_reply: bool,
    last_output: Option<Instant>,
    background_id: Option<String>,
    background_generation: u64,
    awaiting_background_id: bool,
    background_active: bool,
    saw_background_reply: bool,
    host_ids: HashSet<String>,
    completed_ids: VecDeque<String>,
}

impl PromptTracker {
    fn start(&mut self, request_id: u64) {
        self.generation += 1;
        self.active = Some((request_id, self.generation));
        self.last_output = None;
        self.foreground_id = None;
        self.saw_foreground_reply = false;
    }

    fn finish(&mut self, request_id: u64) {
        if self.active.map(|active| active.0) == Some(request_id) {
            self.active = None;
            self.saw_foreground_reply = false;
            if let Some(id) = self.foreground_id.take() { self.remember_completed(id); }
        }
    }

    fn remember_completed(&mut self, id: String) {
        self.completed_ids.push_back(id);
        if self.completed_ids.len() > 128 { self.completed_ids.pop_front(); }
    }

    fn observe(&mut self, update: &Value, params: &Value) -> Option<(u64, Value)> {
        let kind = update.get("sessionUpdate").or_else(|| update.get("type"))?.as_str()?;
        let prompt_id = update.get("prompt_id")
            .or_else(|| update.get("promptId"))
            .or_else(|| params.pointer("/_meta/promptId"))
            .or_else(|| params.pointer("/_meta/prompt_id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let host = update.pointer("/_meta/hostTurn").and_then(Value::as_bool) == Some(true);
        let synthetic = kind == "user_message_chunk"
            && update.pointer("/_meta/syntheticPrompt").and_then(Value::as_bool) == Some(true);
        let streamed = matches!(kind, "agent_message_chunk" | "agent_thought_chunk" | "tool_call");
        if let Some(id) = prompt_id.filter(|id| self.completed_ids.iter().any(|done| done == id)) {
            // A later synthetic turn can reuse a task-completed ID. Only a fresh wake
            // and an identified stream may reopen it, never a stray chunk or duplicate end.
            let new_task = !host && id.starts_with("task-completed") && (synthetic
                || (streamed && self.background_active && self.awaiting_background_id));
            if !new_task { return None; }
            self.completed_ids.retain(|done| done != id);
        }
        if host {
            if let Some(id) = prompt_id { self.host_ids.insert(id.to_string()); }
        }
        if kind == "turn_completed" {
            if prompt_id.is_some_and(|id| self.host_ids.remove(id)) || host { return None; }
            let reason = update.get("stopReason").or_else(|| update.get("stop_reason"))
                .and_then(Value::as_str).unwrap_or("end_turn");
            let unambiguous_reply = self.saw_foreground_reply && (self.foreground_id.is_none() || prompt_id.is_none())
                && self.host_ids.is_empty() && !self.background_active && !is_stopped_reason(reason) && !prompt_id.is_some_and(|id| id.starts_with("task-completed"));
            let foreground = self.active.is_some()
                && (unambiguous_reply || (prompt_id.is_some() && prompt_id == self.foreground_id.as_deref()));
            if !foreground && self.background_active && self.awaiting_background_id {
                if let Some(id) = prompt_id {
                    self.background_id = Some(id.to_string());
                    self.awaiting_background_id = false;
                }
            }
            let anonymous_background = self.background_active && self.active.is_none() && prompt_id.is_none()
                && (self.awaiting_background_id || self.saw_background_reply);
            let background = !foreground && (anonymous_background || (self.background_id.is_some()
                && prompt_id == self.background_id.as_deref()));
            let release = if foreground {
                self.active.map(|active| active.0)
            } else if background && !is_stopped_reason(reason) && self.foreground_id.is_none() && !self.saw_foreground_reply
                && self.active.map(|active| active.1) == Some(self.background_generation) {
                self.active.map(|active| active.0)
            } else {
                None
            };
            if foreground {
                if let Some(id) = prompt_id.map(str::to_string).or_else(|| self.foreground_id.take()) { self.remember_completed(id); }
                self.foreground_id = None;
                self.saw_foreground_reply = false;
            }
            if background {
                if let Some(id) = prompt_id.map(str::to_string).or_else(|| self.background_id.take()) {
                    self.remember_completed(id);
                }
                self.background_id = None;
                self.awaiting_background_id = false;
                self.background_generation = 0;
                self.background_active = false;
                self.saw_background_reply = false;
            }
            return release.map(|id| (id, json!({ "stopReason": reason, "error": update.get("error"), "usage": update.get("usage") })));
        }
        if synthetic && !host {
            self.background_id = prompt_id.map(str::to_string);
            self.awaiting_background_id = prompt_id.is_none();
            self.background_generation = self.active.map(|active| active.1).unwrap_or(self.generation);
            self.background_active = true;
            self.saw_background_reply = false;
            return None;
        }
        if !host && kind == "user_message_chunk" && self.active.is_some()
            && !self.background_active && self.foreground_id.is_none() {
            if let Some(id) = prompt_id { self.foreground_id = Some(id.to_string()); }
        }
        if !host && streamed {
            let reply = kind == "agent_message_chunk" && plain_text_chunk(update)
                .map_or_else(|| !chunk_text(update).trim().is_empty(), |text| !text.trim().is_empty());
            if self.active.is_none() {
                // Anonymous late fragments carry no evidence of a new turn.
                // A background wake or a new prompt ID establishes activity.
                if prompt_id.is_none() && !self.background_active { return None; }
                if !self.background_active { self.background_generation = self.generation; }
                self.background_active = true;
                if let Some(id) = prompt_id {
                    if self.background_id.as_deref().is_some_and(|current| current != id) {
                        self.saw_background_reply = false;
                    }
                    self.background_id = Some(id.to_string());
                    self.awaiting_background_id = false;
                }
                self.saw_background_reply |= reply;
                return None;
            }
            if reply && prompt_id.is_none() && !self.background_active {
                self.saw_foreground_reply = true;
            }
            if let Some(id) = prompt_id {
                let background = Some(id) != self.foreground_id.as_deref()
                    && (id.starts_with("task-completed") || Some(id) == self.background_id.as_deref()
                        || (self.awaiting_background_id
                            && self.active.map(|active| active.1) == Some(self.background_generation)));
                if background {
                    if self.background_id.as_deref().is_some_and(|current| current != id) {
                        self.saw_background_reply = false;
                    }
                    self.background_id = Some(id.to_string());
                    self.awaiting_background_id = false;
                    self.background_active = true;
                    self.saw_background_reply |= reply;
                } else if !self.host_ids.contains(id) {
                    self.foreground_id = Some(id.to_string());
                    self.saw_foreground_reply |= reply;
                }
            }
        }
        if self.active.is_some() && !host && (streamed || kind == "tool_call_update")
            && prompt_id.is_none_or(|id| !self.host_ids.contains(id) && (Some(id) == self.foreground_id.as_deref()
                || (self.background_generation == self.generation && Some(id) == self.background_id.as_deref()))) {
            self.last_output = Some(Instant::now());
        }
        None
    }
}

struct Term {
    output: Arc<Mutex<TerminalOutput>>,
    process: Mutex<TerminalProcess>,
}

#[derive(Default)]
struct TerminalOutput {
    text: String,
    truncated: bool,
}

impl TerminalOutput {
    fn append(&mut self, text: &str) {
        self.text.push_str(text);
        if self.text.len() > 200_000 {
            let start = self.text.ceil_char_boundary(self.text.len() - 200_000);
            self.text.drain(..start);
            self.truncated = true;
        }
    }
}

struct HostApproval {
    id: Value,
    method: String,
    params: Value,
}

#[derive(Clone, Debug)]
pub struct PermissionChoice {
    pub id: String,
    pub label: String,
}

pub fn host_permission_token(id: &Value) -> Option<&str> {
    id.as_str().filter(|token| token.starts_with("desktop-approval:"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Compaction {
    Started { used: Option<u64>, window: Option<u64> },
    Completed { before: Option<u64>, after: Option<u64> },
    Failed(String),
    Cancelled,
}

impl Compaction {
    fn from_update(kind: &str, value: &Value) -> Option<Self> {
        let number = |key: &str, alias: &str| value[key].as_u64().or_else(|| value[alias].as_u64());
        let status = match kind {
            "auto_compact_started" | "autoCompactStarted" | "compact_started" => "started",
            "auto_compact_completed" | "autoCompactCompleted" | "compact_completed" => "completed",
            "auto_compact_failed" | "autoCompactFailed" | "compact_failed" => "failed",
            "auto_compact_cancelled" | "auto_compact_canceled" | "autoCompactCancelled" | "compact_cancelled" => "cancelled",
            _ => {
                if !["sessionUpdate", "type", "title", "kind", "message", "detail"]
                    .iter().filter_map(|key| value[*key].as_str()).any(crate::tools::looks_like_compact) { return None; }
                value["status"].as_str().unwrap_or(kind)
            }
        };
        Some(match status {
            "failed" | "error" => Self::Failed(value["error"].as_str().unwrap_or_default().to_owned()),
            "cancelled" | "canceled" | "stopped" => Self::Cancelled,
            _ if crate::tools::is_terminal_tool_status(status) || status.ends_with("_completed") => Self::Completed {
                before: number("tokens_before", "tokensBefore"), after: number("tokens_after", "tokensAfter"),
            },
            _ => Self::Started { used: number("tokens_used", "tokensUsed"), window: number("context_window", "contextWindow") },
        })
    }
}

pub enum LiveEvent {
    Note(crate::i18n::Notice),
    Commands(Vec<crate::slash::SlashHit>),
    Models { current: String, available: Vec<(String, String, Option<u64>)> },
    Codebase(crate::work::CodebaseChange),
    Compacting(Compaction),
    ContextWindow { model: String, size: u64 },
    ToolContent { id: String, content: Value },
    Ready(Agent),
    SessionConnected(Result<(), String>),
    Assistant(String),
    Thought(String),
    Usage(crate::live_usage::Measurement),
    Media(crate::media::Media),
    Tool {
        id: String,
        title: String,
        kind: String,
        input: String,
        output: String,
        status: String,
    },
    Permission { request_id: Value, title: String, choices: Vec<PermissionChoice> },
    InterjectResult { accepted: bool, error: String },
    BackgroundActivity { busy: bool },
    BackgroundFailed(String),
    Plan(Value),
    Goal(Value),
    Subagent(Value),
    ChildStream { child_id: String, update: Value },
    PromptDispatch,
    TurnFinished,
    TurnStopped,
    Failed(String),
    SessionMade {
        session: crate::sessions::SessionRow,
        agent: Agent,
        events: (Sender<LiveEvent>, mpsc::Receiver<LiveEvent>),
    },
    DirPicked(String),
    FilesPicked { session_id: String, paths: Vec<PathBuf> },
}

pub fn connect_session(cli: &Path, cwd: &Path, session: &str, context_cap: u64, access_mode: AccessMode, extra_roots: &[PathBuf], proxy: Option<&str>,
    tx: LiveSender, cancelled: Arc<AtomicBool>) {
    let result = Agent::start(cli, cwd, access_mode, extra_roots, proxy, tx.clone()).and_then(|agent| {
        if cancelled.load(Ordering::SeqCst) || tx.send(LiveEvent::Ready(agent.clone())).is_err() {
            agent.shutdown();
            return Ok(());
        }
        if let Err(error) = agent.load_session(session) {
            agent.shutdown();
            return Err(error);
        }
        if let Err(error) = agent.configure("", "", context_cap) {
            // Keep the loaded session usable so the user can choose a different window.
            let _ = tx.send(LiveEvent::Note(crate::i18n::Notice::Fields("run.applyFailed", vec![("error", error)])));
        }
        Ok(())
    });
    if !cancelled.load(Ordering::SeqCst) { let _ = tx.send(LiveEvent::SessionConnected(result)); }
}

pub fn send_turn(
    existing: Option<Agent>,
    cli: &Path,
    cwd: &Path,
    session: &str,
    text: &str,
    image_paths: &[PathBuf],
    file_paths: &[PathBuf],
    model: &str,
    effort: &str,
    context_cap: u64,
    access_mode: AccessMode,
    extra_roots: &[PathBuf],
    proxy: Option<&str>,
    tx: LiveSender,
    cancelled: Arc<AtomicBool>,
) {
    let agent = match reuse_or_start(existing, cli, cwd, access_mode, extra_roots, proxy, &tx) {
        Ok(agent) => agent,
        Err(err) => {
            let _ = tx.send(LiveEvent::Failed(err));
            return;
        }
    };
    if cancelled.load(Ordering::SeqCst) || tx.send(LiveEvent::Ready(agent.clone())).is_err() {
        agent.shutdown();
        return;
    }
    if let Err(err) = agent.load_session(session) {
        if !cancelled.load(Ordering::SeqCst) { let _ = tx.send(LiveEvent::Failed(err)); }
        return;
    }
    if cancelled.load(Ordering::SeqCst) { agent.shutdown(); return; }
    if let Err(err) = agent.configure(model, effort, context_cap) {
        if !cancelled.load(Ordering::SeqCst) { let _ = tx.send(LiveEvent::Failed(err)); }
        return;
    }
    if cancelled.load(Ordering::SeqCst) { agent.shutdown(); return; }
    match agent.prompt(text, image_paths, file_paths) {
        Ok(reason) => {
            if !cancelled.load(Ordering::SeqCst) {
                let event = if is_stopped_reason(&reason) { LiveEvent::TurnStopped } else { LiveEvent::TurnFinished };
                let _ = tx.send(event);
            }
        }
        Err(err) => {
            if !cancelled.load(Ordering::SeqCst) { let _ = tx.send(LiveEvent::Failed(err)); }
        }
    }
}

pub fn make_session(cli: &Path, cwd: &Path, title: &str, model: &str, access_mode: AccessMode, extra_roots: &[PathBuf], proxy: Option<&str>, tx: LiveSender) {
    let events = mpsc::channel();
    let agent_tx = LiveSender::new(events.0.clone(), tx.wake.clone());
    let agent = match Agent::start(cli, cwd, access_mode, extra_roots, proxy, agent_tx) {
        Ok(agent) => agent,
        Err(err) => {
            let _ = tx.send(LiveEvent::Failed(err));
            return;
        }
    };
    match agent.new_session().and_then(|id| crate::sessions::ensure_new_session(&id, &agent.shared.cwd, title)) {
        Ok(mut session) => {
            // An initial CLI snapshot is not a user selection for this new chat.
            // Restored chats, in contrast, keep their saved window.
            session.context_cap = 0;
            match agent.configure(model, "", session.context_cap) {
                Ok(()) if !model.is_empty() => session.model = model.into(),
                Err(error) => {
                    let _ = agent.shared.tx.send(LiveEvent::Note(crate::i18n::Notice::Fields("run.applyFailed", vec![("error", error)])));
                }
                _ => {}
            }
            if agent.configure("", "xhigh", session.context_cap).is_ok() { session.effort = "xhigh".into(); }
            if tx.send(LiveEvent::SessionMade { session, agent: agent.clone(), events }).is_err() {
                agent.shutdown();
            }
        }
        Err(err) => {
            agent.shutdown();
            let _ = tx.send(LiveEvent::Failed(err));
        }
    }
}

fn reuse_or_start(
    existing: Option<Agent>,
    cli: &Path,
    cwd: &Path,
    access_mode: AccessMode,
    extra_roots: &[PathBuf],
    proxy: Option<&str>,
    tx: &LiveSender,
) -> Result<Agent, String> {
    if !cwd.is_dir() {
        return Err(format!("工作目录不存在或无法访问：{}", cwd.display()));
    }
    if let Some(agent) = existing {
        if agent.alive() && same_dir(&agent.shared.cwd, cwd) && agent.shared.access_mode == access_mode
            && agent.shared.proxy.as_deref() == proxy && agent.shared.extra_roots == extra_roots {
            return Ok(agent);
        }
        agent.shutdown();
    }
    Agent::start(cli, cwd, access_mode, extra_roots, proxy, tx.clone())
}

impl Agent {
    fn start(cli: &Path, cwd: &Path, access_mode: AccessMode, extra_roots: &[PathBuf], proxy: Option<&str>, tx: LiveSender) -> Result<Self, String> {
        if !cli.is_file() {
            return Err("未检测到 grok CLI".into());
        }
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err(format!("工作目录不存在或无法访问：{}", cwd.display()));
        }
        let cwd = std::path::absolute(cwd).map_err(|error| error.to_string())?;
        let authorized_roots = std::iter::once(&cwd).chain(extra_roots)
            .filter_map(|path| path.canonicalize().ok()).collect();
        let mut command = spawn_agent(cli, access_mode.full_access())?;
        crate::cli::apply_proxy(&mut command, proxy);
        command.current_dir(&cwd);
        command.env("OTEL_SDK_DISABLED", "true");
        command.env("OTEL_TRACES_EXPORTER", "none");
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::null());
        let mut process = TerminalProcess::spawn(&mut command).map_err(|err| format!("启动 CLI 失败：{err}"))?;
        let stdin = process.child.stdin.take().ok_or("CLI 没有标准输入")?;
        let stdout = process.child.stdout.take().ok_or("CLI 没有标准输出")?;
        let shared = Arc::new(Shared {
            stdin: Mutex::new(Some(stdin)),
            child: Mutex::new(Some(process)),
            pending: Mutex::new(HashMap::new()),
            prompt_tracker: Mutex::new(PromptTracker::default()),
            next_id: AtomicU64::new(1),
            session_id: Mutex::new(String::new()),
            child_session_ids: Mutex::new(HashSet::new()),
            model: Mutex::new(String::new()),
            effort: Mutex::new(String::new()),
            effort_options: Default::default(),
            windows: Default::default(),
            configuration: Mutex::new(()), desired_configuration: Mutex::new(None), configuration_generation: AtomicU64::new(0),
            cwd,
            extra_roots: extra_roots.to_vec(),
            authorized_roots,
            read_grants: Mutex::new(HashSet::new()),
            hydrate: AtomicBool::new(false),
            access_mode,
            proxy: proxy.map(str::to_string),
            tx,
            terminals: Mutex::new(HashMap::new()),
            host_approvals: Mutex::new(HashMap::new()),
            stopping: AtomicBool::new(false),
            next_term: AtomicU64::new(1),
        });
        let reader = Arc::clone(&shared);
        std::thread::spawn(move || read_loop(reader, stdout));
        let agent = Agent { shared };
        if let Err(error) = agent.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": true
                },
                "clientInfo": { "name": "grok-desktop", "version": crate::updates::desktop_version() }
            }),
            Duration::from_secs(30),
        ) {
            agent.shutdown();
            return Err(error);
        }
        Ok(agent)
    }

    pub fn shutdown(&self) {
        close_host_operations(&self.shared);
        if let Ok(mut slot) = self.shared.child.lock() {
            if let Some(mut process) = slot.take() { process.terminate(); }
        }
        fail_pending(&self.shared, "CLI 已关闭");
    }

    pub fn cancel(&self) {
        close_host_operations(&self.shared);
        let session = self.shared.session_id.lock().map(|id| id.clone()).unwrap_or_default();
        if !session.is_empty() {
            let shared = self.shared.clone();
            let (sent, done) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = write_message(&shared, &json!({
                    "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session }
                }));
                let _ = sent.send(());
            });
            let _ = done.recv_timeout(Duration::from_millis(150));
        }
        self.shutdown();
    }

    pub fn respond_permission(&self, request_id: &Value, option_id: &str) -> Result<(), String> {
        if let Some(token) = host_permission_token(request_id) {
            let approval = self.shared.host_approvals.lock().map_err(|_| "内部锁失败")?
                .remove(token).ok_or("此审批已失效")?;
            if option_id == "allow_once" {
                let shared = self.shared.clone();
                std::thread::spawn(move || {
                    match approval.method.as_str() {
                        "fs/write_text_file" => respond_write(&shared, &approval.id, &approval.params),
                        "terminal/create" => respond_terminal_create(&shared, &approval.id, &approval.params),
                        _ => respond_error(&shared, &approval.id, -32601, "unsupported desktop operation"),
                    }
                });
            } else {
                respond_error(&self.shared, &approval.id, -32001, "desktop operation declined");
            }
            return Ok(());
        }
        write_message(&self.shared, &json!({
            "jsonrpc": "2.0", "id": request_id,
            "result": { "outcome": { "outcome": "selected", "optionId": option_id } }
        }))
    }

    pub fn interject(&self, text: &str) -> Result<(), String> {
        let session = self.shared.session_id.lock().map_err(|_| "内部锁失败".to_string())?.clone();
        if session.is_empty() { return Err("会话还没接上".into()); }
        if text.trim().is_empty() { return Err("消息为空".into()); }
        self.call("_x.ai/interject", json!({ "sessionId": session, "text": text }), Duration::from_secs(20))?;
        Ok(())
    }

    pub fn billing(&self) -> Result<Value, String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        for (method, params) in [("x.ai/billing", json!({})), ("_x.ai/billing", json!({})),
            ("session/request", json!({"method":"x.ai/billing", "params":{}}))] {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() { return Err("用量查询超时".into()); }
            match self.call(method, params, remaining) {
                Ok(value) => return Ok(value),
                Err(error) if error.contains("-32601") || error.to_ascii_lowercase().contains("not found") => {},
                Err(error) => return Err(error),
            }
        }
        Err("当前 CLI 不支持用量查询".into())
    }

    fn alive(&self) -> bool {
        if self.shared.stopping.load(Ordering::Acquire) { return false; }
        let Ok(mut slot) = self.shared.child.lock() else {
            return false;
        };
        match slot.as_mut() {
            Some(process) => matches!(process.child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn load_session(&self, session: &str) -> Result<(), String> {
        if session.is_empty() {
            return Err("先打开一个对话".into());
        }
        if self.shared.session_id.lock().map(|id| id.as_str() == session).unwrap_or(false) {
            return Ok(());
        }
        self.shared.hydrate.store(true, Ordering::SeqCst);
        let cwd = self.shared.cwd.display().to_string();
        let loaded = self.call(
            "session/load",
            json!({ "sessionId": session, "cwd": cwd, "mcpServers": [], "_meta": self.shared.access_mode.session_meta() }),
            Duration::from_secs(90),
        );
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                self.shared.hydrate.store(false, Ordering::SeqCst);
                return Err(error);
            }
        };
        if let Ok(mut id) = self.shared.session_id.lock() {
            *id = session.to_string();
        }
        if let Ok(mut ids) = self.shared.child_session_ids.lock() { ids.clear(); }
        if let Ok(mut model) = self.shared.model.lock() { model.clear(); }
        if let Ok(mut effort) = self.shared.effort.lock() { effort.clear(); }
        self.publish_models(&loaded);
        Ok(())
    }

    pub fn stage_configuration(&self, model: String, effort: String, context_cap: u64) -> u64 {
        let mut desired = self.shared.desired_configuration.lock().unwrap_or_else(|poison| poison.into_inner());
        let generation = self.shared.configuration_generation.fetch_add(1, Ordering::SeqCst) + 1;
        *desired = Some(DesiredConfiguration { generation, model, effort, context_cap });
        generation
    }

    pub fn apply_configuration(&self, generation: u64) -> Result<bool, String> {
        let _guard = self.shared.configuration.lock().map_err(|_| "内部锁失败")?;
        let desired = self.shared.desired_configuration.lock().map_err(|_| "内部锁失败")?.clone();
        let Some(next) = desired else { return Ok(false); };
        if next.generation != generation { return Ok(false); }
        let result = self.configure_locked(&next.model, &next.effort, next.context_cap);
        if result.is_err() {
            let mut desired = self.shared.desired_configuration.lock().map_err(|_| "内部锁失败")?;
            if desired.as_ref().is_some_and(|v| v.generation == generation) { *desired = None; }
        }
        result.map(|_| true)
    }

    fn configure(&self, model: &str, effort: &str, context_cap: u64) -> Result<(), String> {
        let _guard = self.shared.configuration.lock().map_err(|_| "内部锁失败")?;
        let desired = self.shared.desired_configuration.lock().map_err(|_| "内部锁失败")?.clone();
        if let Some(next) = desired { self.configure_locked(&next.model, &next.effort, next.context_cap) }
        else { self.configure_locked(model, effort, context_cap) }
    }

    pub fn selected_window(&self, model: &str) -> Option<u64> {
        self.shared.windows.lock().ok()?.selected.as_ref().filter(|(id, _)| id == model).map(|(_, size)| *size)
    }

    pub fn supports_window_switch(&self, model: &str) -> bool {
        self.shared.windows.lock().is_ok_and(|w| w.target(model, 0).is_some())
    }

    fn configure_locked(&self, model: &str, effort: &str, context_cap: u64) -> Result<(), String> {
        let session = self.shared.session_id.lock().map_err(|_| "内部锁失败".to_string())?.clone();
        if session.is_empty() { return Err("会话还没接上".into()); }
        let current = self.shared.model.lock().map_err(|_| "内部锁失败")?.clone();
        let model = if model.is_empty() { current.as_str() } else { model };
        let change_model = current != model;
        let window = self.shared.windows.lock().map_err(|_| "内部锁失败")?.target(model, context_cap);
        if let Some(size) = window {
            if change_model || self.selected_window(model) != Some(size) {
                // This is an ACP model setting even when the model ID stays the same.
                self.call("session/set_model", json!({
                    "sessionId": session, "modelId": model, "_meta": { "contextWindow": size }
                }), Duration::from_secs(30)).map_err(|err| format!("切换上下文失败：{err}"))?;
                if self.selected_window(model) != Some(size) {
                    return Err(format!("CLI 未确认 {}K 上下文", size / 1000));
                }
                let _ = self.shared.tx.send(LiveEvent::ContextWindow { model: model.to_string(), size });
            }
        } else if change_model {
            if self.set_select_option(&session, "model", model).is_err() {
                self.call("session/set_model", json!({ "sessionId": session, "modelId": model }), Duration::from_secs(30))
                    .map_err(|err| format!("设置模型失败：{err}"))?;
            }
            self.shared.windows.lock().map_err(|_| "内部锁失败")?.selected = None;
        }
        if change_model {
            if let Ok(mut current) = self.shared.model.lock() { *current = model.to_string(); }
            if let Ok(mut current) = self.shared.effort.lock() { current.clear(); }
        }
        let change_effort = !effort.is_empty()
            && self.shared.effort.lock().map(|current| current.as_str() != effort).unwrap_or(true);
        if change_effort {
            self.set_reasoning_effort(&session, effort)
                .map_err(|err| format!("设置思考档位失败：{err}"))?;
            if let Ok(mut current) = self.shared.effort.lock() { *current = effort.to_string(); }
        }
        Ok(())
    }

    fn set_reasoning_effort(&self, session: &str, effort: &str) -> Result<Value, String> {
        let requested_at = Instant::now();
        match self.set_select_option(session, "reasoning_effort", effort) {
            Err(error) if error == EFFORT_NOT_AVAILABLE => {}
            result => return result,
        }

        // A restored session can initially have a provisional catalog with no effort options.
        let (options, changed) = &self.shared.effort_options;
        let options = options.lock().map_err(|_| "内部锁失败")?;
        let (options, _) = changed.wait_timeout_while(options, Duration::from_secs(15), |options| {
            !self.shared.stopping.load(Ordering::Acquire)
                && !options.as_ref().is_some_and(|options| options.session_id == session
                    && options.received_at >= requested_at
                    && options.values.iter().any(|value| value == effort))
        }).map_err(|_| "内部锁失败")?;
        drop(options);
        if self.shared.stopping.load(Ordering::Acquire) { return Err("CLI 已关闭".into()); }

        // Retry once at the deadline as well, for CLI versions that omit the notification.
        match self.set_select_option(session, "reasoning_effort", effort) {
            Err(error) if error == EFFORT_NOT_AVAILABLE =>
                Err(format!("CLI 当前会话未提供 {effort} 档位，请等模型目录刷新后重试")),
            result => result,
        }
    }

    fn set_select_option(&self, session: &str, config_id: &str, value: &str) -> Result<Value, String> {
        let method = "session/set_config_option";
        let timeout = Duration::from_secs(30);
        match self.call(method, json!({ "sessionId": session, "configId": config_id, "value": value }), timeout) {
            // Older Grok CLI builds wrapped the selected value in an object.
            Err(error) if error.eq_ignore_ascii_case("Invalid params") => self.call(method, json!({
                "sessionId": session, "configId": config_id, "value": { "value": value }
            }), timeout),
            result => result,
        }
    }

    fn new_session(&self) -> Result<String, String> {
        let cwd = self.shared.cwd.display().to_string();
        let value = self.call(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [], "_meta": self.shared.access_mode.session_meta() }),
            Duration::from_secs(90),
        )?;
        let id = value.get("sessionId").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if id.is_empty() {
            return Err("CLI 没有返回新会话编号".into());
        }
        if let Ok(mut slot) = self.shared.session_id.lock() {
            *slot = id.clone();
        }
        self.publish_models(&value);
        Ok(id)
    }

    fn publish_models(&self, value: &Value) {
        let models = value.get("models").unwrap_or(value);
        let current = models["currentModelId"].as_str().unwrap_or("").to_string();
        let mut seen = HashSet::new();
        let mut windows = ModelWindows::default();
        let available: Vec<_> = models.get("availableModels").or_else(|| models.get("available"))
            .and_then(Value::as_array).into_iter().flatten().filter_map(|item| {
                let id = item.get("modelId").or_else(|| item.get("id"))?.as_str()?;
                if id.is_empty() || !seen.insert(id) { return None; }
                let meta = &item["_meta"];
                let mut choices = meta["contextWindows"].as_array().into_iter().flatten()
                    .filter_map(Value::as_u64).filter(|&n| n > 0).collect::<Vec<_>>();
                let default = meta["totalContextTokens"].as_u64().filter(|&size| size > 0);
                if !choices.is_empty() {
                    if let Some(n) = default.filter(|n| !choices.contains(n)) { choices.push(n); }
                }
                let max_context = choices.iter().copied().max().or(default);
                if !choices.is_empty() { windows.offered.insert(id.to_owned(), choices); }
                if id == current {
                    windows.selected = meta["contextWindow"].as_u64().filter(|&n| n > 0).map(|n| (id.to_owned(), n));
                }
                Some((id.to_string(), item["name"].as_str().unwrap_or("").to_string(), max_context))
            }).collect();
        if !windows.offered.contains_key(&current) || available.iter().any(|(id, _, _)| !windows.offered.contains_key(id)) {
            windows.include_cached_choices(&crate::desktop::load_models());
        }
        if let Ok(mut known) = self.shared.windows.lock() { *known = windows; }
        if !current.is_empty() {
            if let Ok(mut model) = self.shared.model.lock() { *model = current.clone(); }
        }
        if !available.is_empty() || !current.is_empty() {
            let _ = self.shared.tx.send(LiveEvent::Models { current: current.clone(), available });
        }
        if !current.is_empty() {
            if let Some(size) = self.selected_window(&current) {
                let _ = self.shared.tx.send(LiveEvent::ContextWindow { model: current, size });
            }
        }
    }

    fn prompt(&self, text: &str, image_paths: &[PathBuf], file_paths: &[PathBuf]) -> Result<String, String> {
        let session = self.shared.session_id.lock().map(|id| id.clone()).unwrap_or_default();
        if session.is_empty() {
            return Err("会话还没接上".into());
        }
        if image_paths.is_empty() && file_paths.is_empty() && text.trim().eq_ignore_ascii_case("/compact") {
            // ACP accepts ordinary text prompts verbatim. Only the compact RPC confirms
            // that the conversation really was summarized, even before the first prompt.
            let _ = self.shared.tx.send(LiveEvent::PromptDispatch);
            self.call("_x.ai/compact_conversation", json!({ "sessionId": session }), Duration::from_secs(300))?;
            return Ok("end_turn".into());
        }
        const MAX_IMAGE_BYTES: usize = 3_670_016;
        let mut blocks = Vec::new();
        for path in image_paths {
            let mut bytes = Vec::new();
            std::fs::File::open(path).and_then(|file| file.take((MAX_IMAGE_BYTES + 1) as u64).read_to_end(&mut bytes))
                .map_err(|err| format!("读取图片失败 {}：{err}", path.display()))?;
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err(format!("图片太大，CLI 无法接收：{}", path.display()));
            }
            blocks.push(json!({
                "type": "image",
                "mimeType": image_mime(path),
                "data": base64_encode(&bytes),
            }));
        }
        let text = crate::attachments::prompt_with_files(text, file_paths)?;
        if !text.is_empty() {
            blocks.push(json!({ "type": "text", "text": text }));
        }
        if blocks.is_empty() {
            return Err("消息为空".into());
        }
        if let Ok(mut grants) = self.shared.read_grants.lock() {
            grants.extend(file_paths.iter().filter_map(|path| path.canonicalize().ok()).filter(|path| path.is_file()));
        }
        let result = self.call(
            "session/prompt",
            json!({ "sessionId": session, "prompt": blocks }),
            Duration::from_secs(3 * 60 * 60),
        )?;
        emit_usage(&self.shared, &result);
        if let Some(error) = prompt_failure(&result) { return Err(error); }
        let reason = prompt_stop_reason(&result).ok_or("CLI 未提供本轮结束原因，无法确认完成。")?;
        Ok(reason.to_string())
    }

    fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::sync_channel(1);
        self.shared.pending.lock().map_err(|_| "内部锁失败".to_string())?.insert(id, tx);
        if method == "session/prompt" {
            self.shared.prompt_tracker.lock().map_err(|_| "内部锁失败".to_string())?.start(id);
            // The CLI can replay history after acknowledging session/load, even during configuration.
            self.shared.hydrate.store(false, Ordering::SeqCst);
        }
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if method == "session/prompt" { let _ = self.shared.tx.send(LiveEvent::PromptDispatch); }
        if let Err(err) = write_message(&self.shared, &message) {
            self.shared.pending.lock().ok().map(|mut pending| pending.remove(&id));
            if method == "session/prompt" { self.shared.prompt_tracker.lock().ok().map(|mut tracker| tracker.finish(id)); }
            return Err(err);
        }
        let prompt = method == "session/prompt";
        let start = Instant::now();
        let hard_deadline = start + timeout;
        let idle = Duration::from_secs(30 * 60);
        let mut deadline = if prompt { hard_deadline.min(start + idle) } else { hard_deadline };
        let result = loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(result) => break result,
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err("CLI 连接已关闭".into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let output = self.shared.prompt_tracker.lock().ok().and_then(|tracker| {
                        tracker.active.filter(|(active, _)| prompt && *active == id).and(tracker.last_output)
                    });
                    if let Some(last) = output { deadline = hard_deadline.min(last + idle); }
                    if Instant::now() < deadline { continue; }
                    // A response that already claimed this request wins a race at the deadline.
                    let claimed = self.shared.pending.lock().map_err(|_| "内部锁失败".to_string())?.remove(&id);
                    if claimed.is_none() { break rx.recv().unwrap_or_else(|_| Err("CLI 连接已关闭".into())); }
                    break Err(if prompt { "等待 CLI 返回本轮结束信号超时，本轮未确认完成。" }
                        else { "CLI 没有在时间内回应" }.into());
                }
            }
        };
        if method == "session/prompt" { self.shared.prompt_tracker.lock().ok().map(|mut tracker| tracker.finish(id)); }
        result
    }
}

fn is_stopped_reason(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    reason.contains("cancel") || reason.contains("abort") || reason.contains("interrupt") || reason == "stopped"
}

fn prompt_stop_reason(result: &Value) -> Option<&str> {
    result.get("stopReason").or_else(|| result.get("stop_reason")).and_then(Value::as_str)
        .map(str::trim).filter(|reason| !reason.is_empty())
}

fn prompt_failure(result: &Value) -> Option<String> {
    let reason = prompt_stop_reason(result).unwrap_or_default().to_ascii_lowercase();
    if is_stopped_reason(&reason) { return None; }
    let error = result.get("error").filter(|value| !value.is_null());
    if error.is_some() || matches!(reason.as_str(), "error" | "failed" | "failure") {
        return Some(service_failure(error));
    }
    match reason.as_str() {
        "max_tokens" | "length" => Some("模型达到输出长度上限，本轮未完整完成。".into()),
        "max_turn_requests" => Some("模型达到本轮请求次数上限，本轮未完整完成。".into()),
        "refusal" => Some("模型拒绝继续，本轮未完成。".into()),
        "" | "end_turn" | "endturn" | "stop" | "completed" => None,
        _ => Some("CLI 报告本轮已中断，任务未确认完成。".into()),
    }
}

pub(crate) const SERVICE_FORBIDDEN: &str = "Grok 服务拒绝了本次请求（HTTP 403 Forbidden），本轮未完成。";

fn service_failure(error: Option<&Value>) -> String {
    // Show useful service status without dumping the CLI response body into the UI.
    let message = error.and_then(|error| error.as_str().or_else(|| error["message"].as_str())).unwrap_or_default();
    let valid_code = |value: &Value| value.as_i64().or_else(|| value.as_str()?.parse().ok()).filter(|code| (400..=599).contains(code));
    let code = error.and_then(|error| ["/data/http_status", "/data/status", "/http_status", "/status", "/code"].iter()
        .filter_map(|pointer| error.pointer(pointer)).find_map(valid_code))
        .or_else(|| SERVICE_STATUS.captures(message).and_then(|found|
            found.get(1).or_else(|| found.get(2))?.as_str().parse().ok()));
    match code {
        Some(403) => SERVICE_FORBIDDEN.into(),
        Some(429) => "Grok 服务限制了请求频率（HTTP 429），本轮未完成。".into(),
        Some(code) => format!("Grok 服务返回 HTTP {code}，本轮未完成。"),
        None if [message, error.and_then(|error| error.pointer("/data/message")).and_then(Value::as_str).unwrap_or_default()]
            .iter().any(|message| NETWORK_ERROR.is_match(message)) => "Grok CLI 未能连接服务，请检查网络或代理。本轮未完成。".into(),
        None => "Grok CLI 报告执行失败，本轮未完成。".into(),
    }
}

static SERVICE_STATUS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(||
    regex::Regex::new(r"(?i)(?:\bhttp(?:/\d(?:\.\d)?)?\s+|\bstatus(?:\s+code)?[\s:=]+)([45]\d\d)\b|\b([45]\d\d)\s+(?:Forbidden|Unauthorized|Too Many Requests|Service Unavailable|Bad Gateway)\b").unwrap());
static NETWORK_ERROR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(||
    regex::Regex::new(r"(?i)\b(?:connection refused|connection reset|failed to connect|network is unreachable|network error|dns error|proxy connect|connect timeout)\b").unwrap());

fn image_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        _ => "image/png",
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let chunk = (u32::from(bytes[index]) << 16)
            | (u32::from(bytes[index + 1]) << 8)
            | u32::from(bytes[index + 2]);
        out.push(ALPHABET[((chunk >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((chunk >> 12) & 63) as usize] as char);
        out.push(ALPHABET[((chunk >> 6) & 63) as usize] as char);
        out.push(ALPHABET[(chunk & 63) as usize] as char);
        index += 3;
    }
    let rest = bytes.len() - index;
    if rest == 1 {
        let chunk = u32::from(bytes[index]) << 16;
        out.push(ALPHABET[((chunk >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((chunk >> 12) & 63) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rest == 2 {
        let chunk = (u32::from(bytes[index]) << 16) | (u32::from(bytes[index + 1]) << 8);
        out.push(ALPHABET[((chunk >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((chunk >> 12) & 63) as usize] as char);
        out.push(ALPHABET[((chunk >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}

fn same_dir(left: &Path, right: &Path) -> bool {
    left == right
}

fn spawn_agent(cli: &Path, auto_approve: bool) -> Result<Command, String> {
    let mut args = vec!["agent".into()];
    if auto_approve { args.push("--always-approve".into()); }
    args.push("stdio".into());
    crate::integrations::cli_command(cli, &args)
}

fn read_loop(shared: Arc<Shared>, stdout: impl Read + Send) {
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => dispatch_line(&shared, line.trim()),
        }
    }
    close_host_operations(&shared);
    let was_busy = shared.prompt_tracker.lock().map(|mut tracker| {
        let was_busy = tracker.background_active;
        tracker.background_active = false;
        was_busy
    }).unwrap_or(false);
    if was_busy { let _ = shared.tx.send(LiveEvent::BackgroundFailed("CLI 进程已退出，后台回复未确认完成。".into())); }
    fail_pending(&shared, "CLI 进程结束了");
}

fn dispatch_line(shared: &Arc<Shared>, line: &str) {
    if line.is_empty() {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return;
    };
    if value.get("method").is_none() {
        if let Some(id) = value.get("id").and_then(Value::as_u64) {
            if value.get("result").is_some() || value.get("error").is_some() {
                deliver(shared, id, &value);
                return;
            }
        }
    }
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return;
    };
    let params = value.get("params").unwrap_or(&Value::Null);
    if value.get("id").is_none() {
        on_notification(shared, method, params);
        return;
    }
    on_request(shared, method, &value["id"], params);
}

fn deliver(shared: &Shared, id: u64, value: &Value) {
    let sender = shared.pending.lock().ok().and_then(|mut pending| pending.remove(&id));
    let Some(sender) = sender else {
        return;
    };
    let prompt = shared.prompt_tracker.lock().is_ok_and(|mut tracker| {
        let prompt = tracker.active.is_some_and(|active| active.0 == id);
        tracker.finish(id);
        prompt
    });
    if let Some(error) = value.get("error") {
        let message = if error["code"].as_i64() == Some(-32602) && error["data"].as_str() == Some(EFFORT_NOT_AVAILABLE) {
            EFFORT_NOT_AVAILABLE
        } else if error["data"]["kind"] == "compact_failed" {
            error["data"]["message"].as_str().unwrap_or("压缩上下文失败")
        } else {
            error.get("message").and_then(Value::as_str).unwrap_or("CLI 返回错误")
        };
        let _ = sender.send(Err(if prompt { service_failure(Some(error)) } else { message.to_string() }));
    } else {
        let _ = sender.send(Ok(value.get("result").cloned().unwrap_or(Value::Null)));
    }
}

fn fail_pending(shared: &Shared, message: &str) {
    if let Ok(mut pending) = shared.pending.lock() {
        for (_, sender) in pending.drain() {
            let _ = sender.send(Err(message.to_string()));
        }
    }
}

fn on_notification(shared: &Shared, method: &str, params: &Value) {
    if let Some(change) = crate::work::CodebaseChange::parse(method, params) {
        let parent = shared.session_id.lock().map(|id| id.clone()).unwrap_or_default();
        if params.get("sessionId").and_then(Value::as_str).is_none_or(|id| parent.is_empty() || id == parent) {
            let _ = shared.tx.send(LiveEvent::Codebase(change));
        }
        return;
    }
    if !is_session_event(method) {
        return;
    }
    let update = params.get("update").unwrap_or(params);
    let kind = update.get("sessionUpdate").or_else(|| update.get("type")).and_then(Value::as_str).unwrap_or("");
    let lifecycle = !matches!(kind, "agent_message_chunk" | "agent_thought_chunk") && is_subagent_lifecycle(kind);
    let start = lifecycle && ["spawn", "start", "backgrounded"].iter().any(|part| kind.to_ascii_lowercase().contains(part));
    let parent_id = shared.session_id.lock().map(|id| id.clone()).unwrap_or_default();
    let session_id = params.get("sessionId").and_then(Value::as_str).unwrap_or("");
    let foreign = !parent_id.is_empty() && !session_id.is_empty() && session_id != parent_id;
    let explicit_ids = if start {
        ["childSessionId", "agentId", "taskId", "subagentId"]
            .iter().filter_map(|key| update.get(*key).and_then(Value::as_str))
            .filter(|id| !id.is_empty() && *id != parent_id && !id.chars().all(|ch| ch.is_ascii_digit()))
            .collect::<Vec<_>>()
    } else { Vec::new() };
    if foreign {
        let known = shared.child_session_ids.lock().map(|ids| ids.contains(session_id)).unwrap_or(false);
        if !known && !(start && explicit_ids.contains(&session_id)) { return; }
    }
    if start {
        if let Ok(mut ids) = shared.child_session_ids.lock() {
            ids.extend(explicit_ids.iter().map(|id| (*id).to_string()));
        }
    }
    if foreign && !lifecycle {
        let _ = shared.tx.send(LiveEvent::ChildStream { child_id: session_id.to_string(), update: update.clone() });
        return;
    }
    if kind == "model_changed" {
        if let Some(model) = update["model_id"].as_str().or_else(|| update["modelId"].as_str()) {
            let size = update["context_window_selection"].as_u64().or_else(|| update["contextWindowSelection"].as_u64());
            if let Ok(mut w) = shared.windows.lock() {
                w.selected = size.filter(|&n| n > 0).map(|n| (model.to_string(), n));
            }
        }
        return;
    }
    if kind == "config_option_update" {
        let values = update["configOptions"].as_array().into_iter().flatten()
            .find(|option| option["id"].as_str() == Some("reasoning_effort"))
            .and_then(|option| option["options"].as_array())
            .into_iter().flatten().filter_map(|option| option["value"].as_str())
            .map(str::to_owned).collect();
        let (options, changed) = &shared.effort_options;
        if let Ok(mut options) = options.lock() {
            *options = Some(EffortOptions { session_id: session_id.to_owned(), received_at: Instant::now(), values });
            changed.notify_all();
        }
        return;
    }
    if matches!(kind, "available_commands_update" | "availableCommands") || update.get("availableCommands").is_some_and(Value::is_array) {
        let _ = shared.tx.send(LiveEvent::Commands(crate::slash::runtime_commands(&update["availableCommands"])));
        return;
    }
    if shared.hydrate.load(Ordering::SeqCst) {
        // Reducing a window can compact an already loaded chat before its first prompt.
        if !parent_id.is_empty() && kind.starts_with("auto_compact_") {
            if let Some(event) = Compaction::from_update(kind, update) {
                let _ = shared.tx.send(LiveEvent::Compacting(event));
            }
        }
        return;
    }
    let (settled, activity) = if let Ok(mut tracker) = shared.prompt_tracker.lock() {
        let prompt_id = update.get("prompt_id").or_else(|| update.get("promptId"))
            .or_else(|| params.pointer("/_meta/promptId"))
            .or_else(|| params.pointer("/_meta/prompt_id"))
            .and_then(Value::as_str);
        let before = tracker.background_active;
        // Observe the wake before filtering fragments of previously completed tasks.
        let settled = tracker.observe(update, params);
        if matches!(kind, "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update")
            && prompt_id.is_some_and(|id| tracker.completed_ids.iter().any(|done| done == id))
        { return; }
        let activity = (before != tracker.background_active).then_some(tracker.background_active);
        (settled, activity)
    } else {
        (None, None)
    };
    if let Some(busy) = activity {
        let event = if !busy {
            if prompt_stop_reason(update).is_some_and(is_stopped_reason) {
                LiveEvent::BackgroundFailed("后台回复已中断，未完成。".into())
            } else { prompt_failure(update).map(LiveEvent::BackgroundFailed).unwrap_or(LiveEvent::BackgroundActivity { busy }) }
        } else { LiveEvent::BackgroundActivity { busy } };
        let _ = shared.tx.send(event);
    }
    emit_update(shared, kind, update);
    if let Some((id, result)) = settled {
        let sender = shared.pending.lock().ok().and_then(|mut pending| pending.remove(&id));
        if let Some(sender) = sender {
            // Retire the request before the next protocol line, even if the waiting worker has not run yet.
            if let Ok(mut tracker) = shared.prompt_tracker.lock() { tracker.finish(id); }
            let _ = sender.send(Ok(result));
        }
    }
}

fn is_session_event(method: &str) -> bool {
    method.contains("session/update") || method.contains("session_notification")
}

fn is_subagent_lifecycle(kind: &str) -> bool {
    let kind = kind.to_ascii_lowercase().replace('_', "");
    (kind.starts_with("subagent") && ["spawn", "finish", "start", "exit"].iter().any(|part| kind.contains(part)))
        || kind == "taskbackgrounded" || kind == "taskcompleted"
}

// Only this exact envelope is guaranteed to have no usage, compaction or
// media payload. Extended chunks still pass through the general decoder.
fn plain_text_chunk(update: &Value) -> Option<&str> {
    let content = update.get("content")?;
    if update.as_object()?.len() != 2 || content.as_object()?.len() != 2 || content["type"] != "text" {
        return None;
    }
    content["text"].as_str()
}

fn emit_update(shared: &Shared, kind: &str, update: &Value) {
    if matches!(kind, "agent_message_chunk" | "agent_thought_chunk") {
        if let Some(text) = plain_text_chunk(update) {
            if !text.is_empty() {
                let chunk = if kind == "agent_message_chunk" { LiveEvent::Assistant } else { LiveEvent::Thought };
                let _ = shared.tx.send(chunk(text.to_owned()));
            }
            return;
        }
    }
    emit_usage(shared, update);
    if let Some(event) = Compaction::from_update(kind, update) {
        let _ = shared.tx.send(LiveEvent::Compacting(event));
    }
    match kind {
        "agent_message_chunk" => {
            let text = chunk_text(update);
            if !text.is_empty() {
                let _ = shared.tx.send(LiveEvent::Assistant(text));
            }
        }
        "agent_thought_chunk" => {
            let text = chunk_text(update);
            if !text.is_empty() {
                let _ = shared.tx.send(LiveEvent::Thought(text));
            }
        }
        "tool_call" | "tool_call_update" | "diff_review" => {
            let id = json_id(update.get("toolCallId"));
            let id = if id.is_empty() && kind == "diff_review" { format!("diff-review-{}", shared.next_id.fetch_add(1, Ordering::SeqCst)) } else { id };
            if id.is_empty() {
                return;
            }
            let title = update.get("title").and_then(Value::as_str).unwrap_or(if kind == "diff_review" { "Edit" } else { "" }).to_string();
            let tool_kind = update.get("kind").and_then(Value::as_str).unwrap_or(if kind == "diff_review" { "edit" } else { "" }).to_string();
            let input = update
                .get("rawInput")
                .or_else(|| update.get("input"))
                .map(|value| serde_json::to_string(value).unwrap_or_default())
                .unwrap_or_default();
            let output = tool_output(update);
            let status = update.get("status").and_then(Value::as_str)
                .unwrap_or(if kind == "tool_call" { "running" } else if kind == "diff_review" { "completed" } else { "" }).to_string();
            let content = update.get("content").filter(|value| !value.is_null()).cloned();
            let content_id = id.clone();
            let _ = shared.tx.send(LiveEvent::Tool {
                id,
                title,
                kind: tool_kind,
                input,
                output,
                status,
            });
            if let Some(content) = content { let _ = shared.tx.send(LiveEvent::ToolContent { id: content_id, content }); }
        }
        "plan" => { let _ = shared.tx.send(LiveEvent::Plan(update.clone())); }
        "goal_updated" => { let _ = shared.tx.send(LiveEvent::Goal(update.clone())); }
        _ if is_subagent_lifecycle(kind) => { let _ = shared.tx.send(LiveEvent::Subagent(update.clone())); }
        _ => {}
    }
    if matches!(kind, "agent_message_chunk" | "tool_call" | "tool_call_update") {
        for media in crate::media::extract(update.get("content").unwrap_or(update), &[&shared.cwd]) { let _ = shared.tx.send(LiveEvent::Media(media)); }
    }
}

fn emit_usage(shared: &Shared, value: &Value) {
    if let Some(mut usage) = crate::live_usage::extract(value) {
        if usage.model.is_empty() { usage.model = shared.model.lock().map(|model| model.clone()).unwrap_or_default(); }
        let _ = shared.tx.send(LiveEvent::Usage(usage));
    }
}

fn on_request(shared: &Arc<Shared>, method: &str, id: &Value, params: &Value) {
    match method {
        "fs/read_text_file" => respond_read(shared, id, params),
        "fs/write_text_file" | "terminal/create" if !shared.access_mode.full_access() => {
            request_host_approval(shared, method, id, params);
        }
        "fs/write_text_file" => respond_write(shared, id, params),
        "terminal/create" => respond_terminal_create(shared, id, params),
        "terminal/output" => respond_terminal_output(shared, id, params),
        "terminal/wait_for_exit" => respond_terminal_wait(shared, id, params),
        "terminal/kill" | "terminal/release" => respond_terminal_kill(shared, id, params, method == "terminal/release"),
        "session/request_permission" => respond_permission(shared, id, params),
        _ => {
            if is_session_event(method) || crate::work::CodebaseChange::parse(method, params).is_some() {
                on_notification(shared, method, params);
            }
            let _ = write_message(shared, &json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
        }
    }
}

fn workspace_path(cwd: &Path, value: &str) -> Result<PathBuf, &'static str> {
    if value.is_empty() { return Err("missing file path"); }
    let path = Path::new(value);
    if path.is_absolute() { return Ok(path.to_path_buf()); }
    if path.has_root() || matches!(path.components().next(), Some(std::path::Component::Prefix(_))) {
        return Err("use a full path or a path relative to the working directory");
    }
    if !cwd.is_dir() { return Err("working directory is unavailable"); }
    Ok(cwd.join(path))
}

fn host_workspace_path(shared: &Shared, value: &str, read_only: bool) -> Result<PathBuf, String> {
    let candidate = workspace_path(&shared.cwd, value)?;
    if shared.access_mode.full_access() { return Ok(candidate); }
    if candidate.components().any(|part| part == std::path::Component::ParentDir) {
        return Err("use a path inside an authorized project directory".into());
    }
    let mut existing = candidate.as_path();
    let mut missing = Vec::new();
    let mut resolved = loop {
        match existing.canonicalize() {
            Ok(path) => break path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !existing.exists()
                && existing.symlink_metadata().is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {
                missing.push(existing.file_name().ok_or("path cannot be resolved")?);
                existing = existing.parent().ok_or("path cannot be resolved")?;
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    for part in missing.into_iter().rev() { resolved.push(part); }
    let inside_project = shared.authorized_roots.iter().any(|root| resolved.starts_with(root));
    let attached = read_only && shared.read_grants.lock().is_ok_and(|grants| grants.contains(&resolved));
    if !inside_project && !attached {
        return Err("path is outside the authorized project directories".into());
    }
    Ok(resolved)
}

fn request_host_approval(shared: &Shared, method: &str, id: &Value, params: &Value) {
    let (field, default, operation) = if method == "terminal/create" {
        ("cwd", ".", "Run terminal command")
    } else {
        ("path", "", "Write file")
    };
    let value = params[field].as_str().filter(|value| !value.is_empty()).unwrap_or(default);
    let path = match host_workspace_path(shared, value, false) {
        Ok(path) => path,
        Err(error) => { respond_error(shared, id, -32001, &error); return; }
    };
    let mut approved_params = params.clone();
    approved_params[field] = json!(path);
    let command = params["command"].as_str().unwrap_or("");
    let mut title = format!("{operation}\n{}", path.display());
    if method == "terminal/create" { title.push_str(&format!("\n{command}")); }
    let token = format!("desktop-approval:{}", shared.next_id.fetch_add(1, Ordering::Relaxed));
    let queued = shared.host_approvals.lock().is_ok_and(|mut approvals| {
        if shared.stopping.load(Ordering::Acquire) || approvals.len() >= 32 { return false; }
        approvals.insert(token.clone(), HostApproval { id: id.clone(), method: method.into(), params: approved_params });
        true
    });
    if !queued {
        respond_error(shared, id, -32001, "desktop approval is unavailable");
        return;
    }
    if shared.tx.send(LiveEvent::Permission {
        request_id: json!(token),
        title,
        choices: vec![
            PermissionChoice { id: "allow_once".into(), label: "Allow once".into() },
            PermissionChoice { id: "reject_once".into(), label: "Reject".into() },
        ],
    }).is_err() {
        if let Ok(mut approvals) = shared.host_approvals.lock() { approvals.remove(&token); }
        respond_error(shared, id, -32001, "desktop approval is unavailable");
    }
}

fn respond_read(shared: &Shared, id: &Value, params: &Value) {
    let path = match host_workspace_path(shared, params["path"].as_str().unwrap_or(""), true) {
        Ok(path) => path,
        Err(error) => { respond_error(shared, id, -32001, &error); return; }
    };
    const LIMIT: usize = 8 * 1024 * 1024;
    match std::fs::File::open(&path).and_then(|file| {
        let mut content = String::new();
        file.take((LIMIT + 1) as u64).read_to_string(&mut content)?;
        if content.len() > LIMIT { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "file too large")); }
        Ok(content)
    }) {
        Ok(content) => {
            let _ = write_message(shared, &json!({ "jsonrpc": "2.0", "id": id, "result": { "content": content } }));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            respond_error(shared, id, -32004, "file not found");
        }
        Err(err) => respond_error(shared, id, -32603, &err.to_string()),
    }
}

fn respond_write(shared: &Shared, id: &Value, params: &Value) {
    if shared.stopping.load(Ordering::Acquire) {
        respond_error(shared, id, -32001, "desktop operation cancelled");
        return;
    }
    let file = match host_workspace_path(shared, params["path"].as_str().unwrap_or(""), false) {
        Ok(path) => path,
        Err(error) => { respond_error(shared, id, -32001, &error); return; }
    };
    let Some(content) = params.get("content").and_then(Value::as_str) else {
        respond_error(shared, id, -32602, "missing file content");
        return;
    };
    if let Some(parent) = file.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                respond_error(shared, id, -32603, &err.to_string());
                return;
            }
        }
    }
    match std::fs::write(file, content) {
        Ok(()) => {
            let _ = write_message(shared, &json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
        }
        Err(err) => respond_error(shared, id, -32603, &err.to_string()),
    }
}

fn respond_terminal_create(shared: &Shared, id: &Value, params: &Value) {
    let command = params.get("command").and_then(Value::as_str).unwrap_or("");
    let requested = params["cwd"].as_str().filter(|cwd| !cwd.is_empty()).unwrap_or(".");
    let cwd = match host_workspace_path(shared, requested, false) {
        Ok(path) => path,
        Err(error) => { respond_error(shared, id, -32001, &error); return; }
    };
    let Ok(mut terminals) = shared.terminals.lock() else {
        respond_error(shared, id, -32603, "terminal registry unavailable");
        return;
    };
    if shared.stopping.load(Ordering::Acquire) {
        respond_error(shared, id, -32001, "desktop operation cancelled");
        return;
    }
    let mut child_cmd = Command::new(terminal_process::command_shell());
    child_cmd.args(["/d", "/s", "/c", command]);
    let local_cwd = match cwd.components().next() {
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::VerbatimDisk(_)) => {
            cwd.to_str().and_then(|path| path.get(4..)).map(Path::new).unwrap_or(&cwd)
        }
        _ => &cwd,
    };
    child_cmd.current_dir(local_cwd);
    child_cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut process = match TerminalProcess::spawn(&mut child_cmd) {
        Ok(process) => process,
        Err(err) => {
            respond_error(shared, id, -32603, &err.to_string());
            return;
        }
    };
    let output = Arc::new(Mutex::new(TerminalOutput::default()));
    if let Some(pipe) = process.child.stdout.take() {
        pump(pipe, Arc::clone(&output));
    }
    if let Some(pipe) = process.child.stderr.take() {
        pump(pipe, Arc::clone(&output));
    }
    let term_id = format!("t-{}", shared.next_term.fetch_add(1, Ordering::SeqCst));
    let term = Term {
        output: Arc::clone(&output),
        process: Mutex::new(process),
    };
    terminals.insert(term_id.clone(), Arc::new(term));
    drop(terminals);
    let _ = write_message(shared, &json!({ "jsonrpc": "2.0", "id": id, "result": { "terminalId": term_id } }));
}

fn pump(pipe: impl Read + Send + 'static, output: Arc<Mutex<TerminalOutput>>) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buf = [0u8; 4096];
        let mut pending = Vec::with_capacity(buf.len() + 3);
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(size) => {
                    pending.extend_from_slice(&buf[..size]);
                    let Ok(mut output) = output.lock() else { break; };
                    append_terminal_bytes(&mut output, &mut pending);
                }
            }
        }
        if !pending.is_empty() {
            if let Ok(mut output) = output.lock() { output.append("\u{fffd}"); }
        }
    });
}

fn append_terminal_bytes(output: &mut TerminalOutput, pending: &mut Vec<u8>) {
    let mut chunks = pending.utf8_chunks().peekable();
    let mut incomplete = 0;
    while let Some(chunk) = chunks.next() {
        output.append(chunk.valid());
        let invalid = chunk.invalid();
        if invalid.is_empty() { continue; }
        if chunks.peek().is_none() && std::str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none()) {
            incomplete = invalid.len();
        } else {
            output.append("\u{fffd}");
        }
    }
    pending.drain(..pending.len() - incomplete);
}

fn respond_terminal_output(shared: &Shared, id: &Value, params: &Value) {
    let term_id = params.get("terminalId").and_then(Value::as_str).unwrap_or("");
    let Some(term) = shared.terminals.lock().ok().and_then(|terminals| terminals.get(term_id).cloned()) else {
        respond_error(shared, id, -32602, "terminal no longer exists");
        return;
    };
    let status = terminal_exit_code(&term).ok().flatten();
    let (text, truncated) = term.output.lock().map(|output| (output.text.clone(), output.truncated)).unwrap_or_default();
    let _ = write_message(
        shared,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "output": text, "exitStatus": status.map(|code| json!({ "exitCode": code })), "truncated": truncated }
        }),
    );
}

fn respond_terminal_wait(shared: &Arc<Shared>, id: &Value, params: &Value) {
    let term_id = params.get("terminalId").and_then(Value::as_str).unwrap_or("").to_string();
    let id = id.clone();
    let shared = Arc::clone(shared);
    std::thread::spawn(move || {
        let term = shared.terminals.lock().ok().and_then(|terminals| terminals.get(&term_id).cloned());
        let Some(term) = term else {
            respond_error(&shared, &id, -32602, "terminal no longer exists");
            return;
        };
        let code = loop {
            match terminal_exit_code(&term) {
                Ok(Some(code)) => break code,
                Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                Err(_) => break 1,
            }
        };
        let _ = write_message(&shared, &json!({ "jsonrpc": "2.0", "id": id, "result": { "exitCode": code } }));
    });
}

fn terminal_exit_code(term: &Term) -> Result<Option<i32>, std::io::Error> {
    let mut process = term.process.lock().map_err(|_| std::io::Error::other("terminal lock failed"))?;
    Ok(process.child.try_wait()?.map(|status| status.code().unwrap_or(1)))
}

fn respond_terminal_kill(shared: &Shared, id: &Value, params: &Value, release: bool) {
    let term_id = params.get("terminalId").and_then(Value::as_str).unwrap_or("");
    let term = shared.terminals.lock().ok().and_then(|mut terminals| {
        if release { terminals.remove(term_id) } else { terminals.get(term_id).cloned() }
    });
    if let Some(term) = term {
        if let Ok(mut process) = term.process.lock() { process.terminate(); }
    }
    let _ = write_message(shared, &json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
}

fn close_host_operations(shared: &Shared) {
    if shared.stopping.swap(true, Ordering::AcqRel) { return; }
    let (options, changed) = &shared.effort_options;
    if let Ok(_options) = options.lock() { changed.notify_all(); }
    if let Ok(mut approvals) = shared.host_approvals.lock() { approvals.clear(); }
    let terminals = shared.terminals.lock().map(|mut terminals| std::mem::take(&mut *terminals)).unwrap_or_default();
    for term in terminals.into_values() {
        if let Ok(mut process) = term.process.lock() { process.terminate(); }
    }
}

fn respond_permission(shared: &Shared, id: &Value, params: &Value) {
    if !shared.access_mode.full_access() {
        let choices: Vec<_> = params.get("options").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|option| {
                let id = option.get("optionId")?.as_str()?.to_string();
                if id.is_empty() { return None; }
                let label = option.get("name").and_then(Value::as_str).filter(|name| !name.is_empty())
                    .unwrap_or(&id).to_string();
                Some(PermissionChoice { id, label })
            }).collect();
        if choices.is_empty() {
            respond_error(shared, id, -32602, "审批请求没有可选操作");
            return;
        }
        let title = params.pointer("/toolCall/title").or_else(|| params.pointer("/toolCall/kind"))
            .and_then(Value::as_str).unwrap_or("工具请求授权").to_string();
        if shared.tx.send(LiveEvent::Permission { request_id: id.clone(), title, choices }).is_err() {
            respond_error(shared, id, -32603, "无法显示审批请求");
        }
        return;
    }
    let option = allow_option(params);
    let _ = write_message(
        shared,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "outcome": { "outcome": "selected", "optionId": option } }
        }),
    );
}

fn allow_option(params: &Value) -> String {
    let Some(options) = params.get("options").and_then(Value::as_array) else {
        return "allow_once".into();
    };
    for option in options {
        let id = option.get("optionId").and_then(Value::as_str).unwrap_or("");
        let kind = option.get("kind").and_then(Value::as_str).unwrap_or("");
        let name = option.get("name").and_then(Value::as_str).unwrap_or("");
        let blob = format!("{id} {kind} {name}").to_ascii_lowercase();
        if blob.contains("allow") && !id.is_empty() {
            return id.to_string();
        }
    }
    options
        .first()
        .and_then(|option| option.get("optionId"))
        .and_then(Value::as_str)
        .unwrap_or("allow_once")
        .to_string()
}

fn respond_error(shared: &Shared, id: &Value, code: i32, message: &str) {
    let _ = write_message(
        shared,
        &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    );
}

fn write_message(shared: &Shared, value: &Value) -> Result<(), String> {
    let mut line = serde_json::to_string(value).map_err(|err| err.to_string())?;
    line.push('\n');
    let mut slot = shared.stdin.lock().map_err(|_| "stdin".to_string())?;
    let pipe = slot.as_mut().ok_or("CLI 已关闭")?;
    pipe.write_all(line.as_bytes()).map_err(|err| err.to_string())?;
    pipe.flush().map_err(|err| err.to_string())
}

fn chunk_text(update: &Value) -> String {
    if let Some(content) = update.get("content") {
        let text = content_text(content);
        if !text.is_empty() {
            return text;
        }
    }
    update.get("text").and_then(Value::as_str).unwrap_or("").to_string()
}

fn content_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(content_text).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n"),
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("text") {
                return text.clone();
            }
            if let Some(inner) = map.get("content") {
                return content_text(inner);
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn json_id(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn tool_output(update: &Value) -> String {
    if let Some(raw) = update.get("rawOutput") {
        let text = crate::tools::compact_output(raw, usize::MAX);
        if !text.trim().is_empty() {
            return text;
        }
    }
    if let Some(content) = update.get("content") {
        let text = content_text(content);
        if !text.is_empty() {
            return text;
        }
        return crate::tools::compact_output(content, usize::MAX);
    }
    String::new()
}

pub fn pick_directory() -> Option<String> {
    let script = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.SelectedPath }";
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-STA", "-Command", script])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let path = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    if path.is_empty() { None } else { Some(path.to_string()) }
}

pub fn export_markdown(cli: &Path, session: &str, dest: &Path) -> Result<(), String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let args = vec!["export".into(), session.to_string(), dest.to_string_lossy().to_string()];
    crate::integrations::run(cli, &cwd, &args, None, Duration::from_secs(120)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{append_terminal_bytes, base64_encode, image_mime, on_request, respond_permission, spawn_agent,
        AccessMode, Agent, LiveEvent, PromptTracker, Shared, TerminalOutput};
    use serde_json::json;
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{mpsc, Arc, Mutex};

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"M"), "TQ==");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"Man"), "TWFu");
    }

    #[test]
    fn image_mime_follows_the_extension() {
        assert_eq!(image_mime(Path::new("a.jpg")), "image/jpeg");
        assert_eq!(image_mime(Path::new("a.SVG")), "image/svg+xml");
        assert_eq!(image_mime(Path::new("a.png")), "image/png");
        assert_eq!(image_mime(Path::new("a")), "image/png");
    }

    #[test]
    fn completion_releases_the_matching_prompt_without_a_rpc_response() {
        let mut tracker = PromptTracker::default();
        tracker.start(7);
        let params = json!({ "_meta": { "promptId": "user-1" } });
        assert!(tracker.observe(&json!({ "sessionUpdate": "agent_message_chunk" }), &params).is_none());
        let completion = json!({ "sessionUpdate": "turn_completed", "prompt_id": "user-1", "stop_reason": "end_turn" });
        assert_eq!(tracker.observe(&completion, &json!({})).unwrap().0, 7);
        tracker.finish(7);
        assert!(tracker.observe(&json!({ "sessionUpdate": "agent_message_chunk" }), &params).is_none());
    }

    #[test]
    fn anonymous_late_output_does_not_restart_finished_activity() {
        let mut tracker = PromptTracker::default();
        tracker.start(7);
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk", "content":{"text":"answer"}}), &json!({}));
        assert_eq!(tracker.observe(&json!({"sessionUpdate":"turn_completed", "prompt_id":"first"}), &json!({})).unwrap().0, 7);
        tracker.finish(7);
        tracker.observe(&json!({"sessionUpdate":"agent_thought_chunk", "content":{"text":"late fragment"}}), &json!({}));
        assert!(!tracker.background_active);
        tracker.observe(&json!({"sessionUpdate":"user_message_chunk", "_meta":{"syntheticPrompt":true}}), &json!({}));
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk", "content":{"text":"background reply"}}), &json!({}));
        assert!(tracker.background_active);
        tracker.observe(&json!({"sessionUpdate":"turn_completed"}), &json!({}));
        assert!(!tracker.background_active);
    }

    #[test]
    fn background_wake_accepts_a_reused_task_id_but_not_late_packets() {
        let mut tracker = PromptTracker::default();
        let wake = json!({"sessionUpdate":"user_message_chunk","_meta":{"syntheticPrompt":true}});
        let answer = json!({"sessionUpdate":"agent_message_chunk","content":{"text":"result"}});
        let params = json!({"_meta":{"promptId":"task-completed-same"}});
        let done = json!({"sessionUpdate":"turn_completed","prompt_id":"task-completed-same","stop_reason":"end_turn"});
        for round in 1..=2 {
            tracker.observe(&wake, &json!({}));
            assert!(tracker.background_active);
            tracker.observe(&answer, &params);
            tracker.observe(&done, &json!({}));
            assert!(!tracker.background_active, "round {round} stayed busy despite a matching completion");
            tracker.observe(&answer, &params);
            assert!(!tracker.background_active, "late output must not create a third wake");
        }
    }

    #[test]
    fn numbered_background_reply_settles_when_its_completion_omits_the_id() {
        let mut tracker = PromptTracker::default();
        let no_meta = json!({});
        let completion = json!({ "sessionUpdate": "turn_completed", "stop_reason": "end_turn" });
        tracker.observe(&json!({ "sessionUpdate": "user_message_chunk", "promptId": "task-completed-1",
            "_meta": { "syntheticPrompt": true } }), &no_meta);
        tracker.observe(&completion, &no_meta);
        assert!(tracker.background_active);

        let answer = json!({ "sessionUpdate": "agent_message_chunk", "promptId": "task-completed-1",
            "content": { "text": "answer" } });
        tracker.observe(&answer, &no_meta);
        tracker.observe(&completion, &no_meta);
        assert!(!tracker.background_active);
        tracker.observe(&answer, &no_meta);
        assert!(!tracker.background_active);
    }

    #[test]
    fn unnumbered_completion_closes_only_an_answered_parent_and_remembers_its_id() {
        let mut tracker = PromptTracker::default();
        tracker.start(7);
        tracker.observe(&json!({"sessionUpdate":"user_message_chunk", "promptId":"parent"}), &json!({}));
        assert!(tracker.observe(&json!({"sessionUpdate":"turn_completed"}), &json!({})).is_none());
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk","promptId":"parent","content":{"text":"answer"}}), &json!({}));
        assert!(tracker.observe(&json!({"sessionUpdate":"turn_completed","promptId":"another"}), &json!({})).is_none());
        assert_eq!(tracker.observe(&json!({"sessionUpdate":"turn_completed"}), &json!({})).unwrap().0, 7);
        tracker.finish(7);
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk","promptId":"parent","content":{"text":"late"}}), &json!({}));
        assert!(!tracker.background_active);
    }

    #[test]
    fn same_generation_background_cannot_finish_an_identified_foreground() {
        let mut tracker = PromptTracker::default();
        tracker.start(7);
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk","promptId":"parent"}), &json!({}));
        tracker.observe(&json!({"sessionUpdate":"user_message_chunk","_meta":{"syntheticPrompt":true},"promptId":"background"}), &json!({}));
        assert!(tracker.observe(&json!({"sessionUpdate":"turn_completed","promptId":"background"}), &json!({})).is_none());
        assert!(!tracker.background_active);
        assert_eq!(tracker.observe(&json!({"sessionUpdate":"turn_completed","promptId":"parent"}), &json!({})).unwrap().0, 7);
    }

    #[test]
    fn accepted_user_turn_can_complete_without_output_or_rpc_response() {
        let mut tracker = PromptTracker::default();
        tracker.start(9);
        tracker.observe(&json!({"sessionUpdate":"user_message_chunk", "content":{"text":"question"}}), &json!({"_meta":{"promptId":"accepted"}}));
        assert_eq!(tracker.observe(&json!({"sessionUpdate":"turn_completed", "prompt_id":"accepted", "stop_reason":"cancelled"}), &json!({})).unwrap().0, 9);
    }

    #[test]
    fn cancelled_foreground_completion_releases_only_its_own_prompt() {
        let mut tracker = PromptTracker::default();
        tracker.start(8);
        tracker.observe(&json!({ "sessionUpdate": "agent_message_chunk" }), &json!({ "_meta": { "promptId": "current" } }));
        assert!(tracker.observe(&json!({ "sessionUpdate": "turn_completed", "prompt_id": "old", "stop_reason": "cancelled" }), &json!({})).is_none());
        let result = tracker.observe(&json!({ "sessionUpdate": "turn_completed", "prompt_id": "current", "stop_reason": "cancelled" }), &json!({})).unwrap();
        assert_eq!(result.0, 8);
        assert_eq!(result.1["stopReason"], "cancelled");
    }

    #[test]
    fn an_old_background_completion_cannot_release_a_new_prompt() {
        let mut tracker = PromptTracker::default();
        tracker.observe(&json!({ "sessionUpdate": "user_message_chunk", "_meta": { "syntheticPrompt": true } }), &json!({}));
        tracker.observe(&json!({ "sessionUpdate": "agent_thought_chunk" }), &json!({ "_meta": { "promptId": "task-completed-old" } }));
        tracker.start(9);
        tracker.observe(&json!({ "sessionUpdate": "agent_message_chunk" }), &json!({ "_meta": { "promptId": "new" } }));
        assert!(tracker.observe(&json!({ "sessionUpdate": "turn_completed", "prompt_id": "task-completed-old" }), &json!({})).is_none());
        assert_eq!(tracker.observe(&json!({ "sessionUpdate": "turn_completed", "prompt_id": "new" }), &json!({})).unwrap().0, 9);
    }

    #[test]
    fn background_activity_outlives_its_foreground_prompt() {
        let mut tracker = PromptTracker::default();
        tracker.start(11);
        tracker.observe(&json!({ "sessionUpdate": "agent_message_chunk" }), &json!({ "_meta": { "promptId": "user" } }));
        tracker.observe(&json!({ "sessionUpdate": "user_message_chunk", "_meta": { "syntheticPrompt": true } }), &json!({}));
        tracker.observe(&json!({ "sessionUpdate": "agent_thought_chunk" }), &json!({ "_meta": { "promptId": "task-completed-1" } }));
        assert!(tracker.background_active);
        assert_eq!(tracker.observe(&json!({ "sessionUpdate": "turn_completed", "prompt_id": "user" }), &json!({})).unwrap().0, 11);
        tracker.finish(11);
        assert!(tracker.background_active);
        tracker.observe(&json!({ "sessionUpdate": "turn_completed", "prompt_id": "task-completed-1" }), &json!({}));
        assert!(!tracker.background_active);
    }

    #[test]
    fn foreground_completion_after_interjection_and_later_background_wake_settle_independently() {
        let mut tracker = PromptTracker::default();
        tracker.start(21);
        let foreground = json!({"_meta":{"promptId":"foreground"}});
        tracker.observe(&json!({"sessionUpdate":"agent_thought_chunk"}), &foreground);
        tracker.observe(&json!({"sessionUpdate":"user_message_chunk", "_meta":{"interjection":true}}), &json!({}));
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk","content":{"text":"answer"}}), &foreground);
        let result = tracker.observe(&json!({"sessionUpdate":"turn_completed","prompt_id":"foreground","stop_reason":"end_turn"}), &json!({}));
        assert_eq!(result.unwrap().0, 21);
        tracker.finish(21);
        tracker.observe(&json!({"sessionUpdate":"user_message_chunk","_meta":{"syntheticPrompt":true}}), &json!({}));
        assert!(tracker.background_active);
        tracker.observe(&json!({"sessionUpdate":"agent_message_chunk","content":{"text":"background summary"}}),
            &json!({"_meta":{"promptId":"task-completed-followup"}}));
        assert!(tracker.observe(&json!({"sessionUpdate":"turn_completed","prompt_id":"foreground"}), &json!({})).is_none());
        assert!(tracker.background_active);
        assert!(tracker.observe(&json!({"sessionUpdate":"turn_completed","prompt_id":"task-completed-followup"}), &json!({})).is_none());
        assert!(!tracker.background_active);
    }

    #[test]
    fn only_plain_text_chunks_skip_extended_decoding() {
        let mut update = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"你好"}});
        assert_eq!(super::plain_text_chunk(&update), Some("你好"));
        update["usage"] = json!({"outputTokens":2});
        assert!(super::plain_text_chunk(&update).is_none());
        update.as_object_mut().unwrap().remove("usage");
        update["content"]["resource"] = json!({"mimeType":"image/png"});
        assert!(super::plain_text_chunk(&update).is_none());
    }

    #[test]
    fn safe_mode_shows_the_cli_choices_instead_of_approving_automatically() {
        let (tx, rx) = mpsc::channel();
        let shared = Shared {
            stdin: Mutex::new(None), child: Mutex::new(None), pending: Mutex::new(HashMap::new()),
            prompt_tracker: Mutex::new(PromptTracker::default()), next_id: AtomicU64::new(1),
            session_id: Mutex::new("s".into()), child_session_ids: Mutex::new(std::collections::HashSet::new()), cwd: std::path::PathBuf::new(),
            extra_roots: Vec::new(), authorized_roots: Vec::new(), read_grants: Mutex::new(HashSet::new()),
            model: Mutex::new(String::new()), effort: Mutex::new(String::new()),
            windows: Default::default(),
            effort_options: Default::default(),
            configuration: Mutex::new(()), desired_configuration: Mutex::new(None), configuration_generation: AtomicU64::new(0),
            hydrate: AtomicBool::new(false), access_mode: AccessMode::Safe, proxy: None, tx: super::LiveSender::new(tx, None),
            terminals: Mutex::new(HashMap::new()), host_approvals: Mutex::new(HashMap::new()),
            stopping: AtomicBool::new(false), next_term: AtomicU64::new(1),
        };
        respond_permission(&shared, &json!(12), &json!({
            "toolCall": { "title": "Run command" },
            "options": [
                { "optionId": "allow_once", "name": "Allow once" },
                { "optionId": "reject_once", "name": "Reject" }
            ]
        }));
        match rx.try_recv().unwrap() {
            LiveEvent::Permission { request_id, title, choices } => {
                assert_eq!(request_id, json!(12));
                assert_eq!(title, "Run command");
                assert_eq!(choices.iter().map(|choice| choice.id.as_str()).collect::<Vec<_>>(), vec!["allow_once", "reject_once"]);
            }
            _ => panic!("expected permission choices"),
        }
    }

    #[test]
    fn terminal_output_preserves_split_utf8_and_reports_truncation() {
        let mut output = TerminalOutput::default();
        let glyph = "中文".as_bytes();
        let mut pending = glyph[..2].to_vec();
        append_terminal_bytes(&mut output, &mut pending);
        assert!(output.text.is_empty());
        pending.extend_from_slice(&glyph[2..]);
        append_terminal_bytes(&mut output, &mut pending);
        assert_eq!(output.text, "中文");
        assert!(pending.is_empty());
        output.append(&"中".repeat(70_000));
        assert!(output.truncated);
        assert!(output.text.len() <= 200_000);
        assert!(output.text.chars().all(|ch| ch == '中'));
    }

    #[test]
    fn restricted_desktop_mutation_waits_for_explicit_approval() {
        let (tx, rx) = mpsc::channel();
        let cwd = std::env::temp_dir().canonicalize().unwrap();
        let shared = Arc::new(Shared {
            stdin: Mutex::new(None), child: Mutex::new(None), pending: Mutex::new(HashMap::new()),
            prompt_tracker: Mutex::new(PromptTracker::default()), next_id: AtomicU64::new(1),
            session_id: Mutex::new("s".into()), child_session_ids: Mutex::new(HashSet::new()),
            authorized_roots: vec![cwd.clone()], read_grants: Mutex::new(HashSet::new()), cwd,
            extra_roots: Vec::new(), model: Mutex::new(String::new()), effort: Mutex::new(String::new()),
            windows: Default::default(),
            effort_options: Default::default(),
            configuration: Mutex::new(()), desired_configuration: Mutex::new(None), configuration_generation: AtomicU64::new(0),
            hydrate: AtomicBool::new(false), access_mode: AccessMode::Balanced, proxy: None, tx: super::LiveSender::new(tx, None),
            terminals: Mutex::new(HashMap::new()), host_approvals: Mutex::new(HashMap::new()),
            stopping: AtomicBool::new(false), next_term: AtomicU64::new(1),
        });
        let file = format!("native-approval-{}.txt", std::process::id());
        let path = shared.cwd.join(&file);
        on_request(&shared, "fs/write_text_file", &json!(100), &json!({"path": file, "content": "fixture"}));
        let LiveEvent::Permission { request_id, .. } = rx.try_recv().unwrap() else { panic!("expected approval"); };
        assert!(!path.exists());
        let agent = Agent { shared };
        agent.respond_permission(&request_id, "reject_once").unwrap();
        assert!(!path.exists());
        assert!(agent.respond_permission(&request_id, "allow_once").is_err());
    }

    #[test]
    fn access_modes_do_not_grant_full_access_to_balanced_or_safe() {
        let cli = Path::new("grok.exe");
        for mode in [AccessMode::Safe, AccessMode::Balanced] {
            let args: Vec<_> = spawn_agent(cli, mode.full_access()).unwrap().get_args()
                .map(|arg| arg.to_string_lossy().into_owned()).collect();
            assert!(!args.iter().any(|arg| arg == "--always-approve"));
        }
        assert_eq!(AccessMode::Safe.session_meta(), json!({ "yoloMode": false, "autoMode": false }));
        assert_eq!(AccessMode::Balanced.session_meta(), json!({ "yoloMode": false, "autoMode": true }));
        assert_eq!(AccessMode::Full.session_meta(), json!({ "yoloMode": false, "autoMode": false }));
        assert_eq!(AccessMode::FullYolo.session_meta(), json!({ "yoloMode": true, "autoMode": false }));
        assert_eq!(AccessMode::from_settings("safe", true), AccessMode::Safe);
        assert_eq!(AccessMode::from_settings("full", true), AccessMode::FullYolo);
        assert!(spawn_agent(Path::new("C:/unsafe%PATH%/grok.cmd"), false).is_err());
    }

    #[test]
    fn context_window_requires_an_explicit_long_choice_and_both_supported_sizes() {
        let mut windows = super::ModelWindows::default();
        windows.offered.insert("fixed".into(), vec![500000]);
        windows.offered.insert("paired".into(), vec![500000, 256000]);
        windows.selected = Some(("paired".into(), 500000));
        assert_eq!(windows.target("paired", 0), Some(256000));
        assert_eq!(windows.target("paired", 123), Some(256000));
        assert_eq!(windows.target("paired", 500000), Some(500000));
        assert_eq!(windows.target("fixed", 0), None);
        assert_eq!(windows.target("missing", 500000), None);
    }

    #[cfg(windows)]
    #[test]
    fn cli_prompt_uses_the_session_directory_and_applies_configuration_first() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok acp {} {unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let cmd = dir.join("fake-grok.cmd");
        let script = dir.join("fake-grok.js");
        let log = dir.join("requests.jsonl");
        let js = r#"
          const fs = require('fs');
          const rl = require('readline').createInterface({ input: process.stdin });
          const log = __LOG_PATH__;
          let model = 'fixture-model';
          let effort = 'high';
          let effortOptionsReady = false;
          rl.on('line', line => {
            const request = JSON.parse(line);
            if (request.id == null) return;
            const reply = payload => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: request.id, ...payload }) + '\n');
            if (request.method === 'initialize') {
              fs.appendFileSync(log, JSON.stringify({ proxy: process.env.HTTPS_PROXY, processCwd: process.cwd() }) + '\n');
            }
            if (request.method === 'session/load') {
              fs.appendFileSync(log, JSON.stringify({ load: request.params._meta, requestCwd: request.params.cwd }) + '\n');
              process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: request.id, result: { models: {
                currentModelId: model, availableModels: [{ modelId: 'fixture-model-fast', name: 'Fixture Fast', _meta: { totalContextTokens: 500000 } }]
              } } }) + '\n');
              return;
            }
            const notify = update => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', method: '_x.ai/session_notification',
              params: { sessionId: 's', update } }) + '\n');
            if (request.method === 'session/set_model') {
              const size = request.params._meta?.contextWindow;
              if (request.params.modelId !== model || ![256000, 500000].includes(size)) {
                reply({ error: { code: -32602, message: 'Invalid context window' } });
                return;
              }
              notify({ sessionUpdate: 'model_changed', model_id: model, context_window_selection: size });
              reply({ result: {} });
              return;
            }
            if (request.method === '_x.ai/compact_conversation') {
              notify({ sessionUpdate: 'auto_compact_completed', tokens_before: 230400, tokens_after: 82133 });
              reply({ result: {} });
              return;
            }
            if (request.method === 'session/set_config_option') {
              fs.appendFileSync(log, JSON.stringify(request.params) + '\n');
              if (typeof request.params.value !== 'string') {
                reply({ error: { code: -32602, message: 'Invalid params' } });
                return;
              }
              if (request.params.configId === 'model') model = request.params.value;
              if (request.params.configId === 'reasoning_effort') {
                if (!effortOptionsReady) {
                  reply({ error: { code: -32602, message: 'Invalid params', data: 'unknown reasoning_effort value' } });
                  setTimeout(() => {
                    effortOptionsReady = true;
                    process.stdout.write(JSON.stringify({ method: 'session/update', params: { sessionId: 's', update: {
                      sessionUpdate: 'config_option_update',
                      configOptions: [{ id: 'reasoning_effort', category: 'thought_level', type: 'select',
                        currentValue: 'high', options: [{ value: 'high', name: 'High' }, { value: 'xhigh', name: 'Extra High' }] }]
                    } } }) + '\n');
                  }, 100);
                  return;
                }
                effort = request.params.value;
              }
              process.stdout.write(JSON.stringify({ method: 'session/update', params: { sessionId: 's', update: {
                sessionUpdate: 'agent_message_chunk', promptId: 'historic', content: { text: 'history replay' }
              } } }) + '\n');
            }
            if (request.method === 'session/prompt') {
              const test = request.params.prompt[0]?.text;
              if (test === '/compact') {
                reply({ error: { code: -32602, message: 'Compact should use a dedicated RPC' } });
                return;
              }
              if (test === 'reject-event' || test === 'reject-rpc') {
                const error = { code: -32603, message: 'Internal error', data: { http_status: 403 } };
                const sendUpdate = update => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', method: '_x.ai/session/update', params: { sessionId: 's', update } }) + '\n');
                sendUpdate({ sessionUpdate: 'user_message_chunk', prompt_id: test });
                if (test === 'reject-event') {
                  sendUpdate({ sessionUpdate: 'agent_thought_chunk', prompt_id: test, content: { text: 'Working on sample' } });
                  sendUpdate({ sessionUpdate: 'turn_completed', prompt_id: test, stop_reason: 'error', error });
                  reply({ result: { stopReason: 'end_turn' } }); // A late acknowledgement must not turn the error into success.
                } else {
                  reply({ error });
                }
                return;
              }
              if (request.params.prompt.length) {
                fs.writeFileSync('fixture-relative-output.txt', request.params.prompt[0].text, 'utf8');
              }
              if (model !== 'fixture-model-fast' || effort !== 'xhigh') {
                reply({ error: { code: -32602, message: 'Prompt received before configuration' } });
                return;
              }
              const send = (method, params) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', method, params }) + '\n');
              send('session/update', { sessionId: 's', update: { sessionUpdate: 'agent_message_chunk', content: { text: 'done' } } });
              return; // Deliberately omit the JSON-RPC response.
            }
            if (request.method === '_x.ai/interject') {
              fs.appendFileSync(log, JSON.stringify({ interject: request.params.text }) + '\n');
              process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: request.id, result: {} }) + '\n');
              process.stdout.write(JSON.stringify({ jsonrpc: '2.0', method: '_x.ai/session/update', params: { sessionId: 's', update: { sessionUpdate: 'turn_completed', prompt_id: 'turn-1', stop_reason: 'end_turn', usage: { input_tokens: 10, output_tokens: 5 } } } }) + '\n');
              return;
            }
            reply({ result: {} });
          });
          rl.on('close', () => process.exit(0));
        "#.replace("__LOG_PATH__", &serde_json::to_string(&log.to_string_lossy().to_string()).unwrap());
        std::fs::write(&script, js).unwrap();
        std::fs::write(&cmd, "@echo off\r\nnode \"%~dp0fake-grok.js\"\r\n").unwrap();
        let (tx, event_rx) = mpsc::channel();
        let (wake, ready) = smol::channel::bounded(1);
        let tx = super::LiveSender::new(tx, Some(wake));
        let cwd = dir.join("项目 工作目录");
        std::fs::create_dir(&cwd).unwrap();
        let proxy = Some("http://127.0.0.1:7890");
        super::connect_session(&cmd, &cwd, "s", 0, AccessMode::Balanced, &[], proxy, tx.clone(), Default::default());
        let wait = std::time::Duration::from_secs(5);
        let LiveEvent::Ready(agent) = event_rx.recv_timeout(wait).unwrap() else { panic!("agent was not started"); };
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::Models { current, available }
            if current == "fixture-model" && available == [("fixture-model-fast".into(), "Fixture Fast".into(), Some(500000))]));
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::SessionConnected(Ok(()))));
        assert_eq!(ready.len(), 1);
        ready.try_recv().unwrap();
        let model = "fixture-model-fast";
        let stale = agent.stage_configuration(model.into(), "low".into(), 256000);
        let latest = agent.stage_configuration(model.into(), "xhigh".into(), 0);
        assert!(!agent.apply_configuration(stale).unwrap());
        let prompt_agent = agent.clone();
        let cli = cmd.clone();
        let session = crate::sessions::SessionRow {
            id: "s".into(), cwd: cwd.display().to_string(), title: String::new(), summary: String::new(),
            created_at: String::new(), updated_at: String::new(), model: model.into(), effort: "xhigh".into(),
            context_cap: 0, messages: 0, dir: dir.clone(),
        };
        let text = crate::projects::prompt_text(&session, &[], &HashMap::new(), "检查目录");
        assert_eq!(crate::projects::prompt_text(&session, &[], &HashMap::new(), "/goal pause"), "/goal pause");
        let output = cwd.join("fixture-relative-output.txt");
        let run_cwd = cwd.clone();
        let worker = std::thread::spawn(move || {
            super::send_turn(Some(prompt_agent), &cli, &run_cwd, "s", &text, &[], &[], model, "xhigh", 0,
                AccessMode::Balanced, &[], proxy, tx, Default::default());
        });
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::Ready(_)));
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::PromptDispatch));
        match event_rx.recv_timeout(wait) {
            Ok(LiveEvent::Assistant(text)) => assert_eq!(text, "done"),
            Ok(LiveEvent::Failed(error)) => { agent.shutdown(); panic!("{error}"); }
            _ => { agent.shutdown(); panic!("missing model reply"); }
        }
        agent.interject("continue carefully").unwrap();
        for _ in 0..2 {
            let LiveEvent::Usage(usage) = event_rx.recv_timeout(wait).unwrap() else { panic!("missing completion usage"); };
            assert_eq!(usage.total, Some(15.)); assert_eq!(usage.used, None); assert_eq!(usage.model, model);
        }
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::TurnFinished));
        assert_eq!(ready.len(), 1);
        worker.join().unwrap();
        assert!(agent.apply_configuration(latest).unwrap());
        let requests: Vec<serde_json::Value> = std::fs::read_to_string(&log).unwrap().lines()
            .map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(requests, vec![
            json!({ "proxy": "http://127.0.0.1:7890", "processCwd": cwd }),
            json!({ "load": { "yoloMode": false, "autoMode": true }, "requestCwd": cwd }),
            json!({ "sessionId": "s", "configId": "model", "value": model }),
            json!({ "sessionId": "s", "configId": "reasoning_effort", "value": "xhigh" }),
            json!({ "sessionId": "s", "configId": "reasoning_effort", "value": "xhigh" }),
            json!({ "interject": "continue carefully" }),
        ]);
        let prompt = std::fs::read_to_string(&output).unwrap();
        assert!(prompt.contains(&format!("Working directory selected by the user for this conversation: {}", cwd.display())));
        assert!(prompt.contains("helper scripts, scratch files and generated task files placed in this working directory"));
        assert_eq!(crate::history::clean_user_text(&prompt), "检查目录");
        agent.publish_models(&json!({ "models": { "currentModelId": model, "availableModels": [{
            "modelId": model, "_meta": { "totalContextTokens": 256000, "contextWindows": [256000, 500000] }
        }] } }));
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::Models { available, .. }
            if available[0].2 == Some(500000)));
        for (cap, expected) in [(0, 256000), (500000, 500000), (256000, 256000)] {
            let staged = agent.stage_configuration(model.into(), "xhigh".into(), cap);
            assert!(agent.apply_configuration(staged).unwrap());
            assert_eq!(agent.selected_window(model), Some(expected));
            assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::ContextWindow { size, .. } if size == expected));
            agent.configure(model, "xhigh", cap).unwrap();
            assert!(event_rx.try_recv().is_err(), "resending with the same window must not switch it again");
        }
        assert_eq!(agent.prompt("/compact", &[], &[]).unwrap(), "end_turn");
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::PromptDispatch));
        assert!(matches!(event_rx.recv_timeout(wait).unwrap(), LiveEvent::Compacting(
            super::Compaction::Completed { before: Some(230400), after: Some(82133) })));
        assert_eq!(super::Compaction::from_update("auto_compact_started", &json!({"tokens_used":230400, "context_window":256000})),
            Some(super::Compaction::Started { used: Some(230400), window: Some(256000) }));
        assert_eq!(super::Compaction::from_update("auto_compact_failed", &json!({"error":"offline"})),
            Some(super::Compaction::Failed("offline".into())));
        assert_eq!(super::Compaction::from_update("auto_compact_cancelled", &json!({})), Some(super::Compaction::Cancelled));
        for test in ["reject-event", "reject-rpc"] {
            let (failure_tx, failure_rx) = mpsc::channel();
            super::send_turn(Some(agent.clone()), &cmd, &cwd, "s", test, &[], &[], model, "xhigh", 0,
                AccessMode::Balanced, &[], proxy, super::LiveSender::new(failure_tx, None), Default::default());
            assert!(matches!(failure_rx.recv_timeout(wait).unwrap(), LiveEvent::Ready(_)));
            assert!(matches!(failure_rx.recv_timeout(wait).unwrap(), LiveEvent::Failed(message) if message == super::SERVICE_FORBIDDEN));
            assert!(failure_rx.try_recv().is_err());
        }
        // The fixture emits an answer but neither a terminal event nor an RPC result.
        let fallback = agent.call("session/prompt", json!({ "sessionId": "s", "prompt": [] }), std::time::Duration::from_millis(400)).unwrap_err();
        assert!(fallback.contains("未确认完成"));
        agent.shutdown();
        std::fs::remove_file(log).unwrap();
        std::fs::remove_file(script).unwrap();
        std::fs::remove_file(cmd).unwrap();
        std::fs::remove_file(output).unwrap();
        std::fs::remove_dir(cwd).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

}
