//! The pages from `renderer/index.html`: chat, memory, skills, plugins, settings.
//! Chat reads the same session files as Electron. Enter sends through `grok agent` stdio.

use std::cell::RefCell;
use std::rc::Rc;
use std::collections::{HashMap, HashSet, VecDeque};

use std::path::{Path, PathBuf};

use gpui::{
    actions, AnyElement, App, BoxShadow, Context, Entity, ExternalPaths, FontStyle, FontWeight, HighlightStyle, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollHandle, SharedString,
    StyledText, Subscription, UnderlineStyle, anchored, canvas, div, hsla, img, point, prelude::*, px, relative,
    rgb, rgba,
};

use crate::acp::{self, LiveEvent};
use crate::i18n::Notice;
use crate::cli::{self, CliHealth};
use crate::desktop::{self, DesktopSettings, WorkspaceColor, WorkspaceTheme};
use crate::history::{self, ChatLine, FileEdit, Role};
use crate::markdown::{self, Block, Span};
use crate::media::{PreviewImages, PreviewSource};
use crate::input::{DraftEvent, TextInput};
use crate::integrations::{self, McpServer, Plugin};
use crate::library::{self, Note, Skill};
use crate::projects::{self, sidebar_project_key, sidebar_project_name};
use crate::sessions::{self, SessionRow};
use crate::slash::{self, SlashHit};
use crate::sidebar::{self, Group, PROJECT_SESSION_PREVIEW_LIMIT};
use crate::time_format;
use crate::tools;
use crate::usage::{self, AccountUsage};
use crate::work::{self, GoalInfo, PlanEntry, SubagentCard};

#[path = "history_navigation.rs"]
mod history_navigation;
#[path = "scrollbar.rs"]
mod scrollbar;
use scrollbar::{ScrollArea, ScrollDrag};
#[path = "library_pages.rs"]
mod library_pages;
use library_pages::{AppDialog, DialogAction};
#[path = "settings_pages.rs"]
mod settings_pages;
#[path = "usage_chart.rs"]
mod usage_chart;
use settings_pages::SettingsForm;
#[path = "environment_page.rs"]
mod environment_page;
#[path = "runtime_state.rs"]
mod runtime_state;
#[path = "chat_commands.rs"]
mod chat_commands;
#[path = "context_status.rs"]
mod context_status;
#[path = "model_picker.rs"]
mod model_picker;
#[path = "file_sheet.rs"]
mod file_sheet;
#[path = "automation.rs"]
mod automation;
#[path = "message_actions.rs"]
mod message_actions;
#[path = "pasted_transcript.rs"]
mod pasted_transcript;
#[path = "welcome_page.rs"]
mod welcome_page;
#[path = "session_calls.rs"]
mod session_calls;
#[path = "project_picker.rs"]
mod project_picker;
#[path = "navigation_drag.rs"]
mod navigation_drag;
#[path = "text_selection.rs"]
mod text_selection;
use text_selection::SelectionScope;
#[path = "thread_layout.rs"]
mod thread_layout;
#[path = "workspace_style.rs"]
mod workspace_style;
use workspace_style::mix_color;
use thread_layout::{LayoutKey, MarkdownFrame, RowKey, RowKind, ThreadLayout};

actions!(grok_shell, [
    NewChat, SearchChats, OpenSettings, TogglePlan, ToggleFullScreen, CloseTab, NextTab,
    PreviousTab, Quit, DismissDialog, ConfirmDialog, FocusNext, FocusPrevious, HideWindow,
    ReloadWindow, ToggleDeveloperTools, ZoomIn, ZoomOut, ResetZoom, CheckWindowUpdates,
    OpenReleases, OpenRepository, OpenAbout,
]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-n", NewChat, None),
        KeyBinding::new("secondary-k", SearchChats, None),
        KeyBinding::new("secondary-,", OpenSettings, None),
        KeyBinding::new("secondary-p", TogglePlan, None),
        KeyBinding::new("f11", ToggleFullScreen, None),
        KeyBinding::new("secondary-h", HideWindow, None),
        KeyBinding::new("secondary-r", ReloadWindow, None),
        KeyBinding::new("secondary-shift-i", ToggleDeveloperTools, None),
        KeyBinding::new("secondary-=", ZoomIn, None),
        KeyBinding::new("secondary-+", ZoomIn, None),
        KeyBinding::new("secondary--", ZoomOut, None),
        KeyBinding::new("secondary-0", ResetZoom, None),
        KeyBinding::new("secondary-w", CloseTab, None),
        KeyBinding::new("secondary-tab", NextTab, None),
        KeyBinding::new("secondary-shift-tab", PreviousTab, None),
        KeyBinding::new("secondary-q", Quit, None),
        KeyBinding::new("escape", DismissDialog, None),
        KeyBinding::new("enter", ConfirmDialog, Some("AppDialog")),
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
        KeyBinding::new("secondary-c", crate::input::Copy, Some("ChatSelection")),
        KeyBinding::new("secondary-a", crate::input::SelectAll, Some("ChatSelection")),
    ]);
}

enum StartupEvent {
    SessionTitle { session_id: String, dir: PathBuf, proposed: String, saved: String },
    Questions { session_id: String, generation: u64, marks: Vec<history::QuestionMark> },
    HistoryPage { session_id: String, generation: u64, page: usize, destination: history_navigation::HistoryDestination, result: Result<history::HistoryView, String> },
    Cli(CliHealth, cli::AccountProfile),
    IconUpdated { old: bool, result: Result<(), String> },
    Updates { manual: bool, desktop: Result<crate::updates::Release, String>, cli: Result<crate::updates::CliUpdate, String> },
    CliInstalled(Result<bool, String>),
    DiagnosticsExported(Result<(), String>),
    ModelConfigured { session_id: String, generation: u64, result: Result<bool, String> },
    Rewound { session_id: String, draft: Option<(SharedString, SharedString)>, result: Result<history::HistoryView, String> },
    Usage { result: Result<Option<AccountUsage>, String>, speed: usage::SpeedStats },
    SessionSpeed { id: String, generation: u64, speed: usage::SpeedStats },
    Reloaded { generation: u64, history_generation: u64, baseline: Vec<SessionRow>, sessions: Vec<SessionRow>,
        active_id: Option<String>, history: Option<history::HistoryView>, work: Option<(Vec<PlanEntry>, Option<GoalInfo>, Vec<SubagentCard>)> },
    Search { generation: u64, hits: HashMap<String, String> },
    Integration { operation: IntegrationOperation, cwd: PathBuf, result: Result<String, String> },
    Models { generation: u64, result: Result<(Vec<desktop::ModelChoice>, Option<String>), String> },
    Hooks { generation: u64, hooks: Vec<crate::hooks::Hook> },
}

#[derive(Clone, Copy, Debug)]
enum IntegrationOperation { Plugins, Marketplace, Mcp, PluginAction, McpAction, PluginDetails, McpDoctor }

const BACKGROUND_HISTORY_BUDGET: usize = 32 * 1024 * 1024;
const LARGE_LIVE_HISTORY: usize = 2 * 1024 * 1024;

// A synthetic follow-up can arrive just after turn_completed, in the next UI poll.
const TURN_SETTLE_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
enum FinishedStream { Prompt, Background }

impl FinishedStream {
    fn event(self) -> LiveEvent {
        match self {
            Self::Prompt => LiveEvent::TurnFinished,
            Self::Background => LiveEvent::BackgroundActivity { busy: false },
        }
    }
}

struct SessionRun {
    tx: std::sync::mpsc::Sender<LiveEvent>,
    events: std::sync::mpsc::Receiver<LiveEvent>,
    agent: Option<acp::Agent>,
    worker: Option<std::thread::JoinHandle<()>>,
    last_agent_use: std::time::Instant,
    show_created_notice: bool,
    prompt_in_flight: bool,
    background_busy: bool,
    pending_finish: Option<(std::time::Instant, FinishedStream)>,
    pending_file_summary_from: Option<usize>,
    completed: bool,
    progress: Option<RunProgress>,
    progress_started: std::time::Instant,
    run_started: Option<std::time::Instant>,
    last_run_ms: Option<f64>,
    session_speed: usage::SpeedStats,
    speed_generation: u64,
    call_waiting: bool,
    call_reserved: bool,
    last_error: String,
    lines: Option<Vec<ChatLine>>,
    parked_history: Option<history::HistorySnapshot>,
    history_events: Option<Vec<LiveEvent>>,
    cached_history_bytes: usize,
    history_touched: bool,
    history_truncated: bool,
    history_page: usize,
    opening_history: Option<u64>,
    opening_agent: bool,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    permissions: Vec<PermissionPrompt>,
    status: Notice,
    queue: VecDeque<QueuedTurn>,
    queue_paused: bool,
    pending_turn: Option<PendingTurn>,
    steer_pending: Option<QueuedTurn>,
    uncertain_steer: std::collections::BTreeSet<u64>,
    rejected_403: std::collections::BTreeSet<u64>,
    work: Option<work::WorkState>,
    turn_usage: crate::live_usage::TurnUsage,
    context_usage: crate::live_usage::ContextUsage,
    context_ui: context_status::ContextUi,
    auto_compact_latched: bool,
    config_generation: u64,
    plan_mode: bool,
    goal_resume_checked: bool,
    goal_control_reply: Option<String>,
    loop_label: Option<String>,
    commands: Vec<SlashHit>,
    live_models: Vec<(String, String, Option<u64>)>,
    codebase: Option<work::CodebaseChange>,
}

#[derive(Clone, Debug)]
struct QueuedTurn {
    id: u64,
    text: String,
    images: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl QueuedTurn {
    fn control_command(&self) -> Option<&str> {
        if !self.images.is_empty() || !self.files.is_empty() { return None; }
        let command = self.text.trim().strip_prefix('/')?.split_whitespace().next()?;
        ["goal", "plan", "loop", "compact"].into_iter().find(|name| command.eq_ignore_ascii_case(name))
    }
}

struct PendingTurn {
    item: QueuedTurn,
    dispatched: bool,
}

#[derive(PartialEq, Eq)]
enum RunProgress { Waiting, Thinking, Compacting, Tool(String) }

struct QueueEditor {
    session_id: String,
    queue_id: u64,
    input: Entity<TextInput>,
    _subscription: Subscription,
    blur: Option<Subscription>,
}

struct MemoryForm {
    id: Option<String>,
    kind: String,
    category: String,
    title: Entity<TextInput>,
    body: Entity<TextInput>,
    updated_at: String,
    body_height: f32,
}

struct SkillForm {
    skill: Option<Skill>,
    body: Entity<TextInput>,
}

#[derive(Clone)]
struct PermissionPrompt {
    request_id: serde_json::Value,
    title: String,
    choices: Vec<acp::PermissionChoice>,
}

impl SessionRun {
    fn new() -> Self {
        Self::with_events(std::sync::mpsc::channel())
    }

    fn with_events((tx, events): (std::sync::mpsc::Sender<LiveEvent>, std::sync::mpsc::Receiver<LiveEvent>)) -> Self {
        Self {
            tx, events, agent: None, worker: None, prompt_in_flight: false, background_busy: false, pending_finish: None,
            pending_file_summary_from: None, completed: false,
            last_agent_use: std::time::Instant::now(), show_created_notice: false,
            progress: None, progress_started: std::time::Instant::now(),
            run_started: None, last_run_ms: None,
            session_speed: usage::SpeedStats::default(), speed_generation: 0,
            call_waiting: false, call_reserved: false, last_error: String::new(),
            lines: None, parked_history: None, history_events: None, cached_history_bytes: 0, history_touched: false,
            history_truncated: false, history_page: 1, opening_history: None, opening_agent: false,
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            permissions: Vec::new(),
            status: Notice::default(),
            queue: VecDeque::new(),
            queue_paused: false,
            pending_turn: None,
            steer_pending: None,
            uncertain_steer: Default::default(),
            rejected_403: Default::default(),
            work: None,
            turn_usage: Default::default(), context_usage: Default::default(), context_ui: Default::default(),
            auto_compact_latched: false, config_generation: 0,
            plan_mode: false, goal_resume_checked: false, goal_control_reply: None, loop_label: None,
            commands: Vec::new(), live_models: Vec::new(), codebase: None,
        }
    }

    fn spawn_turn(&mut self, send: impl FnOnce(std::sync::mpsc::Sender<LiveEvent>,
        std::sync::Arc<std::sync::atomic::AtomicBool>) + Send + 'static) {
        let previous = self.worker.take();
        let tx = self.tx.clone();
        let cancelled = self.cancelled.clone();
        self.worker = Some(std::thread::spawn(move || {
            if let Some(previous) = previous { let _ = previous.join(); }
            if !cancelled.load(std::sync::atomic::Ordering::SeqCst) { send(tx, cancelled); }
        }));
    }

    fn cancel_runtime(&mut self) {
        self.cancel_context_activity();
        self.config_generation = self.config_generation.wrapping_add(1);
        self.pending_finish = None;
        self.opening_agent = false;
        self.cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
        self.cancelled = Default::default();
        let (tx, events) = std::sync::mpsc::channel();
        self.tx = tx;
        let old_events = std::mem::replace(&mut self.events, events);
        let agent = self.agent.take();
        let worker = self.worker.take();
        if worker.is_none() && agent.is_none() { return; }
        self.worker = Some(std::thread::spawn(move || {
            if let Some(agent) = agent { agent.cancel(); }
            if let Some(worker) = worker {
                // Ready may be in transit when Stop wins the race with CLI startup.
                // Keep ownership of the old channel until that worker has exited.
                while !worker.is_finished() {
                    match old_events.recv_timeout(std::time::Duration::from_millis(25)) {
                        Ok(LiveEvent::Ready(agent)) => agent.cancel(),
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        _ => {}
                    }
                }
                let _ = worker.join();
            }
            for event in old_events.try_iter() {
                if let LiveEvent::Ready(agent) = event { agent.cancel(); }
            }
        }));
    }

    fn sending(&self) -> bool {
        self.prompt_in_flight || self.background_busy || self.call_waiting
    }

    fn drain_live_events(&mut self, now: std::time::Instant, mut emit: impl FnMut(LiveEvent)) -> bool {
        const MAX_BATCH: usize = 128;
        let mut count = 0;
        for event in self.events.try_iter().take(MAX_BATCH) {
            count += 1;
            let end = match event {
                LiveEvent::TurnFinished => Some(FinishedStream::Prompt),
                LiveEvent::BackgroundActivity { busy: false } => Some(FinishedStream::Background),
                _ => None,
            };
            if let Some(end) = end {
                if let Some((_, held)) = self.pending_finish {
                    if end == held { continue; }
                    emit(held.event());
                }
                self.pending_finish = Some((now + TURN_SETTLE_DELAY, end));
                continue;
            }
            if matches!(event, LiveEvent::BackgroundActivity { busy: true }) {
                // Join the new stream before retiring the old foreground prompt.
                // A new background wake supersedes a pending background idle signal.
                emit(event);
                if let Some((_, FinishedStream::Prompt)) = self.pending_finish.take() {
                    emit(LiveEvent::TurnFinished);
                }
                continue;
            }
            if matches!(event, LiveEvent::Failed(_) | LiveEvent::TurnStopped | LiveEvent::BackgroundFailed(_)) {
                if let Some((_, held)) = self.pending_finish.take() {
                    let failed_background = matches!(event, LiveEvent::BackgroundFailed(_));
                    if failed_background != (held == FinishedStream::Background) { emit(held.event()); }
                }
            }
            emit(event);
        }
        // Never release a queued message while more protocol events may already be waiting.
        if count < MAX_BATCH && self.pending_finish.is_some_and(|(until, _)| now >= until) {
            if let Some((_, held)) = self.pending_finish.take() { emit(held.event()); }
        }
        count == MAX_BATCH
    }

    fn mark_history_touched(&mut self) {
        self.history_touched = true;
        self.cached_history_bytes = 0;
    }

    fn set_progress(&mut self, progress: Option<RunProgress>) {
        if self.progress != progress {
            self.progress = progress;
            self.progress_started = std::time::Instant::now();
        }
    }

    fn observe_progress(&mut self, event: &LiveEvent) {
        if !self.sending() { return; }
        match event {
            LiveEvent::Thought(text) if !text.trim().is_empty() && self.progress != Some(RunProgress::Compacting) => {
                self.set_progress(Some(RunProgress::Thinking));
            }
            LiveEvent::Assistant(text) if !text.trim().is_empty() => self.set_progress(None),
            LiveEvent::Tool { id, status, .. } if crate::tools::is_terminal_tool_status(status) => {
                if self.progress == Some(RunProgress::Tool(id.clone())) { self.set_progress(None); }
            }
            LiveEvent::Tool { id, status, .. } if !status.is_empty() && self.progress != Some(RunProgress::Compacting) => {
                self.set_progress(Some(RunProgress::Tool(id.clone())));
            }
            LiveEvent::Compacting(acp::Compaction::Started { .. }) => self.set_progress(Some(RunProgress::Compacting)),
            LiveEvent::Compacting(_) if self.progress == Some(RunProgress::Compacting) => {
                self.set_progress(Some(RunProgress::Thinking));
            }
            _ => {}
        }
    }

    fn apply_activity(&mut self, event: LiveEvent) -> Option<&'static str> {
        let was_sending = self.sending();
        let compact = self.context_ui.command && matches!(event, LiveEvent::TurnFinished | LiveEvent::TurnStopped | LiveEvent::Failed(_));
        if compact { self.context_ui.command = false; }
        let tool_status = match event {
            LiveEvent::TurnFinished => {
                self.pending_turn = None;
                self.prompt_in_flight = false;
                self.status = self.activity_notice();
                "completed"
            }
            LiveEvent::TurnStopped => {
                self.pending_turn = None;
                self.prompt_in_flight = false;
                self.last_error = "已停止".into();
                self.status = Notice::Key("run.stopped");
                self.queue_paused = true;
                "cancelled"
            }
            LiveEvent::Failed(text) => {
                if let Some(pending) = self.pending_turn.take() {
                    if text == acp::SERVICE_FORBIDDEN {
                        self.uncertain_steer.remove(&pending.item.id);
                        self.rejected_403.insert(pending.item.id);
                    } else if pending.dispatched {
                        self.uncertain_steer.insert(pending.item.id);
                    }
                    self.queue.push_front(pending.item);
                }
                self.prompt_in_flight = false;
                self.last_error = text.clone();
                self.status = text.into();
                self.queue_paused = true;
                "failed"
            }
            LiveEvent::BackgroundActivity { busy } => {
                if busy && !self.background_busy { self.set_progress(Some(RunProgress::Thinking)); }
                self.background_busy = busy;
                self.status = self.activity_notice();
                if self.last_error.is_empty() { "completed" } else { "failed" }
            }
            LiveEvent::BackgroundFailed(text) => {
                self.background_busy = false;
                if !self.sending() {
                    self.last_error = text;
                    self.queue_paused = true;
                }
                self.status = self.activity_notice();
                "failed"
            }
            _ => return None,
        };
        self.sync_run_clock();
        if self.sending() {
            self.completed = false;
            return None;
        }
        self.pending_file_summary_from = None;
        self.set_progress(None);
        self.permissions.clear();
        if was_sending { self.completed = !compact && tool_status == "completed"; }
        Some(tool_status)
    }

    fn activity_notice(&self) -> Notice {
        if !self.sending() && !self.last_error.is_empty() { return self.last_error.clone().into(); }
        Notice::Key(if self.call_waiting { "run.waitThread" }
            else if self.background_busy { "run.background" }
            else if self.prompt_in_flight { "run.working" }
            else { "run.done" })
    }

    fn apply_offscreen_event(&mut self, event: LiveEvent) {
        self.observe_progress(&event);
        match event {
            LiveEvent::Ready(agent) => self.agent = Some(agent),
            LiveEvent::Assistant(text) => Shell::append_stream_line(self.lines.get_or_insert_with(Vec::new), Role::Assistant, text),
            LiveEvent::Thought(text) => Shell::append_stream_line(self.lines.get_or_insert_with(Vec::new), Role::Thought, text),
            LiveEvent::Media(media) => Shell::append_media_line(self.lines.get_or_insert_with(Vec::new), media),
            LiveEvent::ToolContent { id, content } => Shell::apply_tool_content(self.lines.get_or_insert_with(Vec::new), &id, content),
            LiveEvent::Tool { id, title, kind, input, output, status } =>
                Shell::upsert_tool_line(self.lines.get_or_insert_with(Vec::new), id, title, kind, input, output, status),
            LiveEvent::Permission { request_id, title, choices } => {
                self.permissions.push(PermissionPrompt { request_id, title, choices });
                self.status = Notice::Key("run.permission");
            }
            event @ (LiveEvent::TurnFinished | LiveEvent::TurnStopped | LiveEvent::Failed(_) | LiveEvent::BackgroundActivity { .. } | LiveEvent::BackgroundFailed(_)) => {
                if let Some(status) = self.apply_activity(event) {
                    Shell::settle_tool_lines(self.lines.get_or_insert_with(Vec::new), status);
                }
            }
            LiveEvent::Note(text) => self.status = text.into(),
            LiveEvent::Usage(_) | LiveEvent::Commands(_) | LiveEvent::Models { .. } | LiveEvent::SessionConnected(_)
            | LiveEvent::Codebase(_) | LiveEvent::Compacting(_) | LiveEvent::ContextWindow { .. } | LiveEvent::PromptDispatch => {},
            LiveEvent::SessionMade { .. } | LiveEvent::DirPicked(_) | LiveEvent::FilesPicked { .. }
            | LiveEvent::InterjectResult { .. } | LiveEvent::Plan(_) | LiveEvent::Goal(_)
            | LiveEvent::Subagent(_) | LiveEvent::ChildStream { .. } => {}
        }
    }

    fn sync_run_clock(&mut self) {
        if self.sending() {
            self.run_started.get_or_insert_with(std::time::Instant::now);
        } else if let Some(started) = self.run_started.take() {
            self.last_run_ms = Some(started.elapsed().as_secs_f64() * 1000.);
        }
    }

    fn running_clock(&self) -> Option<String> {
        self.run_started.filter(|_| self.sending())
            .map(|start| time_format::format_elapsed_clock(start.elapsed().as_secs_f64() * 1000.))
    }

    fn take_next_queued(&mut self) -> Option<QueuedTurn> {
        if self.opening_history.is_some() || self.opening_agent || self.context_ui.busy() || self.sending() || self.call_reserved || self.queue_paused || self.steer_pending.is_some()
            || self.queue.front().is_some_and(|item| self.uncertain_steer.contains(&item.id)) { None }
        else { self.queue.pop_front() }
    }

    fn resolve_steer(&mut self, accepted: bool) -> Option<QueuedTurn> {
        let item = self.steer_pending.take()?;
        if accepted { Some(item) } else { self.queue.push_front(item); None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssistantKind { Progress, Live, Final }

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ToolCardKey { Message(usize), Transcript(usize, usize) }

impl std::fmt::Display for ToolCardKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(index) => write!(formatter, "{index}"),
            Self::Transcript(message, entry) => write!(formatter, "transcript-{message}-{entry}"),
        }
    }
}

#[derive(Clone, Copy)]
struct MarkdownLayout<'a> {
    text_system: &'a gpui::WindowTextSystem,
    width: f32,
    font_size: f32,
    line_height: f32,
    color: u32,
    surface: Option<u32>,
    scope: SelectionScope,
    compact: bool,
}

impl MarkdownLayout<'_> {
    fn heading_size(&self, level: u8) -> f32 {
        if self.compact {
            self.font_size + match level { 1 => 2., 2 => 1., _ => 0. }
        } else { self.font_size * heading_scale(level) }
    }
}

struct ParsedMarkdown {
    hash: u64,
    blocks: Rc<[Rc<Block>]>,
    closed: usize,
    closed_bytes: usize,
    closed_hash: u64,
}

fn session_project_roots(cwd: &Path, dirs: &[String]) -> Vec<PathBuf> {
    dirs.iter().map(PathBuf::from).filter(|path| path.is_absolute() && path != cwd).collect()
}

fn chat_column_width(panel_width: f32, max_width: f32) -> f32 {
    // The renderer caps the padded column, with 24px outside each edge.
    (panel_width - 48.).clamp(0., max_width)
}

fn restrict_scroll_to_axis<T: Styled>(mut element: T) -> T {
    // Keep a wheel event on its original axis in nested scroll regions.
    element.style().restrict_scroll_to_axis = Some(true);
    element
}

fn heading_scale(level: u8) -> f32 {
    match level { 1 => 1.45, 2 => 1.28, 3 => 1.12, _ => 1.02 }
}

fn assistant_kind(lines: &[ChatLine], index: usize, turn_end: usize, sending: bool) -> AssistantKind {
    let has_later_activity = lines[index + 1..turn_end].iter()
        .any(|line| matches!(line.role, Role::Assistant | Role::Thought | Role::Tool))
        || lines.get(turn_end).is_some_and(|line| line.interjection);
    if has_later_activity {
        AssistantKind::Progress
    } else if sending && turn_end == lines.len() {
        AssistantKind::Live
    } else {
        AssistantKind::Final
    }
}

struct DirTarget {
    key: String,
    name: String,
    session_ids: Vec<String>,
}

#[derive(Clone, Copy)]
struct SideDrag {
    start_x: f32,
    start_w: f32,
}

fn ui_font(locale: &str) -> gpui::Font {
    use std::sync::LazyLock;
    static SIMPLIFIED: LazyLock<gpui::FontFallbacks> = LazyLock::new(|| {
        gpui::FontFallbacks::from_fonts(vec![
            "Noto Sans SC".into(), "Microsoft YaHei".into(), "Segoe UI Emoji".into(),
        ])
    });
    static TRADITIONAL: LazyLock<gpui::FontFallbacks> = LazyLock::new(|| {
        gpui::FontFallbacks::from_fonts(vec![
            "Microsoft JhengHei".into(), "Noto Sans SC".into(), "Segoe UI Emoji".into(),
        ])
    });
    gpui::Font {
        family: "Segoe UI".into(),
        features: gpui::FontFeatures::default(),
        fallbacks: Some(if locale == "zh-Hant" { TRADITIONAL.clone() } else { SIMPLIFIED.clone() }),
        weight: gpui::FontWeight::NORMAL,
        style: gpui::FontStyle::Normal,
    }
}

fn pre_lines(log: &str) -> Vec<AnyElement> {
    log.lines()
        .map(|line| {
            let shown = if line.is_empty() {
                "\u{00a0}".to_string()
            } else {
                line.replace(' ', "\u{00a0}").replace('\t', "\u{00a0}\u{00a0}\u{00a0}\u{00a0}")
            };
            div().min_h(px(16.)).child(shown).into_any_element()
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Chat,
    Memory,
    Skills,
    Plugins,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Dock {
    Subagents,
    Plan,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ComposerPop {
    Access,
    Model,
    Models,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPanel {
    Profile,
    General,
    Appearance,
    Model,
    Memory,
    Permissions,
    Privacy,
    Skills,
    Plugins,
    Mcp,
    Automation,
    About,
}

enum MenuKind {
    Tab(String),
    Session(String),
    Project(String),
    Input(Entity<TextInput>),
    Text(String),
    PreviewText(String),
    File(String, Vec<FileEdit>),
    WebLink(std::sync::Arc<str>, String),
}

struct OpenMenu {
    kind: MenuKind,
    at: gpui::Point<gpui::Pixels>,
}

#[derive(Clone, Copy)]
struct Paint {
    bg: u32,
    side: u32,
    text: u32,
    muted: u32,
    dim: u32,
    line: u32,
    link: u32,
    card: u32,
    active: u32,
    hover: u32,
    ink: u32,
    on_ink: u32,
    ok: u32,
    bubble: u32,
    bubble_line: u32,
    elev: u32,
    warn: u32,
    err: u32,
    pre: u32,
}

impl Paint {
    fn access_color(&self, mode: &str) -> u32 {
        let color = match mode {
            "safe" => self.ok,
            "full" => self.warn,
            _ => self.link,
        };
        readable_text_color(color, [self.card], luminance(self.card) < 0.179)
    }
}

pub struct Shell {
    pub composer: Entity<TextInput>,
    search: Entity<TextInput>,
    settings: DesktopSettings,
    system_dark: bool,
    window_icons: Option<crate::app_icon::WindowIcons>,
    window_menu: Option<crate::window_menu::WindowMenu>,
    icon_shortcut_busy: bool,
    icon_shortcut_pending: Option<bool>,
    wallpaper_custom: Option<PreviewSource>,
    workspace_wallpaper_sources: HashMap<WorkspaceTheme, Option<PreviewSource>>,
    wallpaper_images: Entity<PreviewImages>,
    wallpaper_image_source: Option<PreviewSource>,
    wallpaper_dark: Option<bool>,
    chat_images: Entity<PreviewImages>,
    chat_image_session: Option<String>,
    chat_image_scale: f32,
    file_preview_images: Entity<PreviewImages>,
    file_image_generation: Option<u64>,
    lightbox: Option<PreviewSource>,
    lightbox_images: Entity<PreviewImages>,
    lightbox_image_source: Option<PreviewSource>,
    lightbox_focus: gpui::FocusHandle,
    lightbox_restore_focus: Option<gpui::FocusHandle>,
    file_sheet: Option<file_sheet::FileSheet>,
    file_sheet_generation: u64,
    file_sheet_restore_focus: Option<Option<gpui::FocusHandle>>,
    wallpaper_slider_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    wallpaper_slider_focus: gpui::FocusHandle,
    wallpaper_dim_drag: bool,
    wallpaper_dim_save_at: Option<(WorkspaceTheme, std::time::Instant)>,
    sessions: Vec<SessionRow>,
    active_id: Option<String>,
    open_tabs: Vec<String>,
    lines: Vec<ChatLine>,
    expanded_messages: HashSet<(String, usize)>,
    rewinding_sessions: HashSet<String>,
    pending_branch: Option<message_actions::PendingBranch>,
    thread_follow_bottom: bool,
    thread_layout: RefCell<ThreadLayout>,
    last_run_animation: std::time::Instant,
    scroll_drag: Option<ScrollDrag>,
    history_loading: Option<u64>,
    question_generation: u64,
    question_index: HashMap<String, Vec<history::QuestionMark>>,
    question_positions: RefCell<Vec<(history::HistoryPosition, usize)>>,
    pending_history_scroll: Option<(String, Option<history::HistoryPosition>, gpui::Pixels)>,
    session_calls: Vec<session_calls::SessionCall>,
    project_draft: Option<project_picker::ProjectDraft>,
    pending_project: Option<project_picker::ProjectDraft>,
    project_picker_generation: u64,
    last_new_session_cwd: String,
    #[allow(dead_code)]
    history_truncated: bool,
    history_page: usize,
    page: Page,
    docks: HashSet<Dock>,
    collapsed_subagents: HashSet<(String, String)>,
    query: String,
    search_generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
    search_results: HashMap<String, String>,
    search_pending: bool,
    startup_tx: std::sync::mpsc::Sender<StartupEvent>,
    expanded: HashSet<String>,
    collapsed: HashSet<String>,
    open_tools: HashSet<ToolCardKey>,
    pasted_transcripts: RefCell<HashMap<usize, pasted_transcript::TranscriptView>>,
    thought_expansion: HashMap<usize, bool>,
    open_groups: HashMap<usize, bool>,
    parsed: RefCell<HashMap<(SelectionScope, usize), ParsedMarkdown>>,
    file_link_checks: RefCell<file_sheet::FileLinkChecks>,
    message_icons: RefCell<HashMap<(&'static str, u32), std::sync::Arc<gpui::Image>>>,
    slash_index: usize,
    pop: Option<ComposerPop>,
    effort_slider: model_picker::EffortSlider,
    keep_pop: bool,
    models: Vec<desktop::ModelChoice>,
    models_generation: u64,
    models_loading: bool,
    choice_open: Option<(&'static str, usize)>,
    choice_scroll: ScrollHandle,
    cli_config: crate::cli_config::Summary,
    settings_form: SettingsForm,
    settings_message: Result<Notice, String>,
    drafts: HashMap<String, SharedString>,
    dirty_drafts: HashMap<String, std::time::Instant>,
    draft_images: HashMap<String, Vec<PathBuf>>,
    draft_files: HashMap<String, Vec<PathBuf>>,
    notes: Vec<Note>,
    note_at: Option<usize>,
    memory_form: Option<MemoryForm>,
    memory_resize: Option<(f32, f32)>,
    memory_enabled: bool,
    memory_filter: String,
    memory_category: String,
    memory_error: String,
    memory_message: String,
    dialog: Option<AppDialog>,
    dialog_restore_focus: Option<gpui::FocusHandle>,
    composer_focus_pending: bool,
    skills: Vec<Skill>,
    skill_form: Option<SkillForm>,
    skill_message: String,
    plugins: Vec<Plugin>,
    marketplace: Vec<Plugin>,
    plugin_loaded: bool,
    plugin_market: bool,
    plugin_busy: bool,
    plugin_message: String,
    plugin_confirm: Option<String>,
    plugin_refresh_pending: [bool; 2],
    plugin_install_pending: Option<(String, Option<Entity<TextInput>>)>,
    plugin_spec: Entity<TextInput>,
    settings_plugin_spec: Entity<TextInput>,
    mcp_servers: Vec<McpServer>,
    mcp_loaded: bool,
    mcp_busy: bool,
    mcp_message: String,
    mcp_refresh_pending: bool,
    mcp_add_pending: Option<(String, String)>,
    mcp_doctor_output: Option<String>,
    mcp_name: Entity<TextInput>,
    mcp_command: Entity<TextInput>,
    hooks: Vec<crate::hooks::Hook>,
    hooks_loaded: bool,
    hooks_loading: bool,
    hooks_generation: u64,
    thread_scroll: ScrollHandle,
    tab_scroll: ScrollHandle,
    side_scroll: ScrollHandle,
    side_w: f32,
    side_drag: Option<SideDrag>,
    side_resize_focus: gpui::FocusHandle,
    status: Notice,
    cli: CliHealth,
    cli_loading: bool,
    environment: environment_page::Environment,
    runtime_path: PathBuf,
    runtime_saved: String,
    runtime_loaded: bool,
    runtime_save_at: std::time::Instant,
    runtime_save_error: Option<Notice>,
    run_clock_origin: std::time::Instant,
    chat_width: f32,
    workspace_view: workspace_style::WorkspaceView,
    sessions_loading: bool,
    reload_generation: u64,
    history_generation: u64,
    account: cli::AccountProfile,
    usage_loading: bool,
    usage_refresh_pending: bool,
    usage_next_refresh: std::time::Instant,
    usage_speed: usage::SpeedStats,
    live_totals: crate::live_usage::LiveTotals,
    usage_cards_pending: Vec<String>,
    settings_panel: SettingsPanel,
    settings_content_width: f32,
    settings_nav_focus: gpui::FocusHandle,
    window_action_focus: gpui::FocusHandle,
    settings_nav_scroll: ScrollHandle,
    settings_body_scroll: ScrollHandle,
    settings_search: Entity<TextInput>,
    text_color_input: Entity<TextInput>,
    workspace_color_inputs: [Entity<TextInput>; WorkspaceColor::ALL.len()],
    display_settings_path: PathBuf,
    cli_config_path: PathBuf,
    nickname_input: Entity<TextInput>,
    proxy_input: Entity<TextInput>,
    settings_query: String,
    activity_mode: usage::ActivityMode,
    activity_month: Option<chrono::NaiveDate>,
    menu: Option<OpenMenu>,
    keep_menu: bool,
    plan: Vec<PlanEntry>,
    goal: Option<GoalInfo>,
    subagents: Vec<SubagentCard>,
    event_tx: std::sync::mpsc::Sender<LiveEvent>,
    events: std::sync::mpsc::Receiver<LiveEvent>,
    startup_events: std::sync::mpsc::Receiver<StartupEvent>,
    runs: HashMap<String, SessionRun>,
    creating_session: bool,
    pump: Option<smol::channel::Sender<()>>,
    pending_delete: Option<String>,
    dir_target: Option<DirTarget>,
    pending_images: Vec<PathBuf>,
    pending_files: Vec<PathBuf>,
    next_queue_id: u64,
    queue_editor: Option<QueueEditor>,
    pending_window_state: Option<(desktop::WindowState, std::time::Instant)>,
    pending_zoom_save: Option<std::time::Instant>,
    pending_sidebar_order_save: bool,
    navigation_drop: Option<(navigation_drag::Kind, String, bool)>,
    text_selection: RefCell<text_selection::Selection>,
    preview_selection: RefCell<text_selection::Selection>,
    selection_focus: gpui::FocusHandle,
    tray: Option<crate::tray::Tray>,
    _keep: Vec<Subscription>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.persist_runtime();
        self.flush_sidebar_order();
        self.persist_pending_wallpaper_dim();
        if let Some((state, _)) = self.pending_window_state.take() { let _ = desktop::save_window_state(state); }
        if self.pending_zoom_save.take().is_some() {
            let _ = desktop::save_display_setting("nativeWindowZoom", serde_json::json!(self.settings.window_zoom));
        }
        for id in self.dirty_drafts.keys() {
            if let (Some(session), Some(draft)) = (self.sessions.iter().find(|session| &session.id == id), self.drafts.get(id)) {
                let _ = desktop::save_session_draft(&session.dir, draft);
            }
        }
        while let Ok(event) = self.events.try_recv() {
            if let LiveEvent::SessionMade { agent, .. } = event { agent.shutdown(); }
        }
        for run in self.runs.values_mut() { run.cancel_runtime(); }
        for worker in self.runs.values_mut().filter_map(|run| run.worker.take()) { let _ = worker.join(); }
    }
}

impl Shell {
    pub fn new(mut settings: DesktopSettings, cx: &mut Context<Self>) -> Self {
        if let Ok(enabled) = crate::autostart::enabled() { settings.general.open_at_login = enabled; }
        let cli_config = crate::cli_config::summary().unwrap_or_default();
        let models = desktop::load_models();
        let mut shell = Self::new_view(settings, cli_config, models, cx);
        shell.load_startup(cx);
        shell.ensure_pump(cx);
        shell
    }

    fn new_view(
        settings: DesktopSettings,
        cli_config: crate::cli_config::Summary,
        models: Vec<desktop::ModelChoice>,
        cx: &mut Context<Self>,
    ) -> Self {
        let side_width = settings.sidebar_width;
        let composer = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "chat.inputPh"),
            settings.general.enter_to_send, cx).roomy().attachments().markdown_lists());
        let search = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "nav.searchPh"), false, cx));
        let settings_search = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "settings.searchPh"), false, cx));
        let text_color_input = cx.new(|cx| TextInput::new("#RRGGBB", true, cx).max_length(7));
        text_color_input.update(cx, |input, cx| {
            input.set_text(settings.text_color.map(|color| format!("#{color:06X}")).unwrap_or_default(), cx);
        });
        let on_text_color = cx.subscribe(&text_color_input, |shell, _, event, cx| {
            if let DraftEvent::Submit(text) = event { shell.apply_text_color(text, cx); }
        });
        let colors = settings.workspace_colors.get(&settings.workspace_theme).copied().unwrap_or_default();
        let workspace_color_inputs = WorkspaceColor::ALL.map(|role| {
            cx.new(|cx| {
                let mut input = TextInput::new("#RRGGBB", true, cx).max_length(24);
                input.set_text(colors.get(role).map(|color| format!("#{color:06X}")).unwrap_or_default(), cx);
                input
            })
        });
        let workspace_input_events = WorkspaceColor::ALL.map(|role| {
            cx.subscribe(&workspace_color_inputs[role as usize], move |shell, _, event, cx| match event {
                DraftEvent::Submit(text) => shell.apply_workspace_color(role, text, cx),
                DraftEvent::Changed(_) => cx.notify(),
                DraftEvent::Attach(_) => {}
            })
        });
        let nickname_input = cx.new(|cx| TextInput::new("你", false, cx).max_length(24));
        let proxy_input = cx.new(|cx| TextInput::new("http://127.0.0.1:7890", false, cx));
        proxy_input.update(cx, |input, cx| input.set_text(settings.proxy_url.clone(), cx));
        let plugin_spec = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "page.plugins.installPh"), false, cx));
        let settings_plugin_spec = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "settings.pluginInstallPh"), false, cx));
        let mcp_name = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "settings.mcpNamePh"), false, cx));
        let mcp_command = cx.new(|cx| TextInput::new(crate::i18n::text(&settings.locale, "settings.mcpCmdPh"), false, cx));
        let nick = settings.nickname.clone();
        nickname_input.update(cx, |input, cx| input.set_text(nick, cx));
        let (startup_tx, startup_events) = std::sync::mpsc::channel();
        let on_composer = cx.subscribe(&composer, |shell, _, event, cx| match event {
            DraftEvent::Submit(text) => shell.on_submit(text.to_string(), cx),
            DraftEvent::Changed(text) => {
                // A submit handler can restore text after the input queued an empty Changed event.
                let current = shell.composer.read(cx).text();
                if !std::ptr::eq(text.as_ref(), current) && text.as_ref() != current { return; }
                if let Some(id) = shell.active_id.clone() {
                    shell.drafts.insert(id.clone(), text.clone());
                    shell.dirty_drafts.insert(id, std::time::Instant::now());
                }
                shell.slash_index = 0;
                cx.notify();
            }
            DraftEvent::Attach(paths) => shell.attach_paths(paths.clone(), cx),
        });
        let on_search = cx.subscribe(&search, |shell, _, event, cx| {
            if let DraftEvent::Changed(text) = event {
                shell.query = text.to_string();
                shell.begin_search();
                cx.notify();
            }
        });
        let on_settings_search = cx.subscribe(&settings_search, |shell, _, event, cx| {
            if let DraftEvent::Changed(text) = event {
                shell.settings_query = text.to_string();
                cx.notify();
            }
        });
        let on_proxy = cx.subscribe(&proxy_input, |shell, _, event, cx| {
            if let DraftEvent::Changed(text) = event {
                let url = text.trim();
                match desktop::save_proxy(shell.settings.proxy_enabled, url) {
                    Ok(()) => shell.settings.proxy_url = url.to_string(),
                    Err(error) => shell.settings_message = Err(error),
                }
                cx.notify();
            }
        });
        let mut collapsed = HashSet::new();
        collapsed.insert("归档".into());
        let (event_tx, events) = std::sync::mpsc::channel();
        let settings_form = SettingsForm::new(&settings, &cli_config);
        let wallpaper_custom = crate::wallpaper::custom(&settings.wallpaper_data_url, &settings.wallpaper_path);
        let live_totals = crate::live_usage::LiveTotals::new(settings.daily_date.clone(), settings.daily_usage.clone());
        let shell = Self {
            composer,
            live_totals, usage_cards_pending: Vec::new(),
            search,
            settings, system_dark: false, window_icons: None, window_menu: None,
            icon_shortcut_busy: false, icon_shortcut_pending: None, wallpaper_custom, workspace_wallpaper_sources: HashMap::new(),
            wallpaper_images: cx.new(|_| PreviewImages::default()), wallpaper_image_source: None, wallpaper_dark: None,
            chat_images: cx.new(|_| PreviewImages::default()), chat_image_session: None, chat_image_scale: 1.,
            file_preview_images: cx.new(|_| PreviewImages::default()), file_image_generation: None,
            lightbox: None, lightbox_images: cx.new(|_| PreviewImages::default()), lightbox_image_source: None,
            lightbox_focus: cx.focus_handle(), lightbox_restore_focus: None,
            file_sheet: None, file_sheet_generation: 0, file_sheet_restore_focus: None,
            wallpaper_slider_bounds: Default::default(), wallpaper_slider_focus: cx.focus_handle(),
            wallpaper_dim_drag: false, wallpaper_dim_save_at: None,
            sessions: Vec::new(),
            active_id: None,
            open_tabs: Vec::new(),
            lines: Vec::new(),
            expanded_messages: HashSet::new(), rewinding_sessions: HashSet::new(), pending_branch: None,
            thread_follow_bottom: true,
            thread_layout: RefCell::new(ThreadLayout::default()),
            last_run_animation: std::time::Instant::now(),
            history_loading: None, question_generation: 0, question_index: HashMap::new(),
            question_positions: RefCell::new(Vec::new()), pending_history_scroll: None, scroll_drag: None,
            session_calls: Vec::new(),
            project_draft: None, pending_project: None, project_picker_generation: 0,
            last_new_session_cwd: String::new(),
            history_truncated: false,
            history_page: 1,
            page: Page::Chat,
            docks: HashSet::new(), collapsed_subagents: HashSet::new(),
            query: String::new(),
            search_generation: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            search_results: HashMap::new(),
            search_pending: false,
            startup_tx,
            expanded: HashSet::new(),
            collapsed,
            open_tools: HashSet::new(),
            pasted_transcripts: RefCell::default(),
            thought_expansion: HashMap::new(),
            open_groups: HashMap::new(),
            parsed: RefCell::new(HashMap::new()),
            file_link_checks: RefCell::default(),
            message_icons: RefCell::new(HashMap::new()),
            slash_index: 0,
            pop: None,
            effort_slider: Default::default(),
            keep_pop: false,
            models,
            models_generation: 0, models_loading: false, choice_open: None, choice_scroll: ScrollHandle::new(),
            cli_config, settings_form, settings_message: Ok(Notice::default()),
            drafts: HashMap::new(),
            dirty_drafts: HashMap::new(),
            draft_images: HashMap::new(),
            draft_files: HashMap::new(),
            notes: Vec::new(),
            note_at: None,
            memory_form: None,
            memory_resize: None,
            memory_enabled: false,
            memory_filter: "all".into(), memory_category: String::new(),
            memory_error: String::new(), memory_message: String::new(), dialog: None, dialog_restore_focus: None, composer_focus_pending: false,
            skills: Vec::new(),
            skill_form: None,
            skill_message: String::new(),
            plugins: Vec::new(), marketplace: Vec::new(), plugin_loaded: false, plugin_market: false,
            plugin_busy: false, plugin_message: String::new(), plugin_confirm: None, plugin_spec, settings_plugin_spec,
            plugin_refresh_pending: [false; 2], plugin_install_pending: None,
            mcp_servers: Vec::new(), mcp_loaded: false, mcp_busy: false, mcp_message: String::new(),
            mcp_refresh_pending: false, mcp_add_pending: None, mcp_doctor_output: None, mcp_name, mcp_command,
            hooks: Vec::new(), hooks_loaded: false, hooks_loading: false, hooks_generation: 0,
            thread_scroll: ScrollHandle::new(),
            tab_scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            side_w: side_width,
            side_drag: None,
            side_resize_focus: cx.focus_handle(),
            status: Notice::Key("run.loading"),
            cli: CliHealth::default(),
            cli_loading: true,
            environment: Default::default(), runtime_path: crate::paths::app_config_dir().join("native-runtime.json"),
            runtime_saved: String::new(), runtime_loaded: false, runtime_save_at: std::time::Instant::now(), runtime_save_error: None,
            run_clock_origin: std::time::Instant::now(), chat_width: 880.,
            workspace_view: Default::default(),
            sessions_loading: true, reload_generation: 0, history_generation: 0,
            account: cli::AccountProfile::default(),
            usage_loading: false, usage_refresh_pending: false,
            usage_next_refresh: std::time::Instant::now() + std::time::Duration::from_millis(2500), usage_speed: usage::SpeedStats::default(),
            settings_panel: SettingsPanel::Profile,
            settings_nav_focus: cx.focus_handle(),
            window_action_focus: cx.focus_handle(),
            settings_content_width: 0.,
            settings_nav_scroll: ScrollHandle::new(),
            settings_body_scroll: ScrollHandle::new(),
            settings_search, text_color_input, workspace_color_inputs,
            display_settings_path: crate::paths::desktop_settings_path(),
            cli_config_path: crate::cli_config::path(),
            nickname_input,
            proxy_input,
            settings_query: String::new(),
            activity_mode: usage::ActivityMode::Day,
            activity_month: None,
            menu: None,
            keep_menu: false,
            plan: Vec::new(),
            goal: None,
            subagents: Vec::new(),
            event_tx,
            events,
            startup_events,
            runs: HashMap::new(),
            creating_session: false,
            pump: None,
            pending_delete: None,
            dir_target: None,
            pending_images: Vec::new(),
            pending_files: Vec::new(),
            next_queue_id: 1,
            queue_editor: None,
            pending_window_state: None,
            pending_zoom_save: None,
            pending_sidebar_order_save: false,
            navigation_drop: None,
            text_selection: RefCell::new(Default::default()), preview_selection: RefCell::new(Default::default()), selection_focus: cx.focus_handle(),
            tray: None,
            _keep: [on_composer, on_search, on_settings_search, on_proxy, on_text_color].into_iter()
                .chain(workspace_input_events).collect(),
        };
        shell.thread_scroll.scroll_to_bottom();
        shell
    }

    fn load_startup(&self, cx: &mut Context<Self>) {
        let restore_id = self.settings.last_active_id.clone();
        let restore_tabs = self.settings.open_tabs.clone();
        let list = cx.background_spawn(async move {
            let sessions = sessions::list_sessions();
            let active_id = restore_id.filter(|id| sessions.iter().any(|session| &session.id == id))
                .or_else(|| sessions.first().map(|session| session.id.clone()));
            let mut open_tabs = restore_tabs;
            open_tabs.retain(|id| sessions.iter().any(|session| &session.id == id));
            if let Some(id) = &active_id {
                if !open_tabs.iter().any(|tab| tab == id) { open_tabs.insert(0, id.clone()); }
            }
            let dir = active_id.as_ref().and_then(|id| sessions.iter().find(|session| &session.id == id))
                .map(|session| session.dir.clone());
            let draft = dir.as_deref().and_then(desktop::load_session_draft);
            (sessions, active_id, open_tabs, draft)
        });
        cx.spawn(async move |shell, cx| {
            let (sessions, active_id, open_tabs, draft) = list.await;
            let _ = shell.update(cx, |shell, cx| shell.restore_session_list(sessions, active_id, open_tabs, draft, cx));
        }).detach();
        let cli_tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            let account = cli::read_profile();
            let _ = cli_tx.send(StartupEvent::Cli(cli::probe(), account));
        });
    }

    fn zh(&self) -> bool {
        self.settings.chinese()
    }

    pub fn observe_window(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        crate::instance::attach_window(window);
        window.set_content_zoom(self.settings.window_zoom);
        let handle = window.window_handle();
        let app = cx.to_async();
        match crate::window_menu::WindowMenu::new(window, &self.settings.locale, move |command| {
            app.spawn(async move |app| {
                let _ = handle.update(app, |_, window, cx| window.dispatch_action(command.action(), cx));
            }).detach();
        }) {
            Ok(menu) => self.window_menu = Some(menu),
            Err(error) => eprintln!("窗口菜单初始化失败：{error}"),
        }
        self.system_dark = matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
        let appearance = cx.observe_window_appearance(window, |shell, window, cx| {
            shell.system_dark = matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
            if shell.settings.theme == "system" { cx.notify(); }
        });
        self._keep.push(appearance);
        let nickname_focus = self.nickname_input.read(cx).focus_handle.clone();
        self._keep.push(cx.on_blur(&nickname_focus, window, |shell, _, cx| {
            if let Err(error) = shell.persist_nickname(cx) { shell.settings_message = Err(error); }
            cx.notify();
        }));
        match crate::app_icon::WindowIcons::new(window, self.settings.app_icon == "old") {
            Ok(icons) => self.window_icons = Some(icons),
            Err(error) => { self.status = error.into(); }
        }
        match crate::tray::Tray::new(window, self.settings.general.close_to_tray, self.settings.general.minimize_to_tray, self.zh(), self.settings.app_icon == "old") {
            Ok(tray) => {
                if !tray.available() { self.status = Notice::Key("run.trayUnavailable"); }
                self.tray = Some(tray);
            }
            Err(error) => { eprintln!("系统托盘不可用：{error}"); self.status = Notice::Fields("run.trayError", vec![("error", error.to_string())]); }
        }
        let subscription = cx.observe_window_bounds(window, |shell, window, _| {
            let current = window.window_bounds();
            let bounds = current.get_bounds();
            let state = desktop::WindowState {
                x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width), height: f32::from(bounds.size.height),
                maximized: matches!(current, gpui::WindowBounds::Maximized(_)),
            };
            if state.width >= 100. && state.height >= 100. {
                shell.pending_window_state = Some((state, std::time::Instant::now()));
            }
        });
        self._keep.push(subscription);
    }

    pub fn should_close_window(&self) -> bool {
        self.tray.as_ref().map(crate::tray::Tray::should_close_window).unwrap_or(true)
    }

    fn flush_window_state(&mut self) {
        if self.pending_window_state.as_ref().is_some_and(|(_, at)| at.elapsed() >= std::time::Duration::from_millis(500)) {
            if let Some((state, _)) = self.pending_window_state.take() {
                if let Err(error) = desktop::save_window_state(state) { self.status = Notice::Fields("run.windowError", vec![("error", error.to_string())]); }
            }
        }
        if self.pending_zoom_save.is_some_and(|at| at.elapsed() >= std::time::Duration::from_millis(500)) {
            self.pending_zoom_save = None;
            if let Err(error) = desktop::save_display_setting("nativeWindowZoom", serde_json::json!(self.settings.window_zoom)) {
                self.status = Notice::Fields("run.saveFailed", vec![("error", error)]);
            }
        }
    }

    fn change_window_zoom(&mut self, change: crate::window_zoom::Change, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let zoom = change.apply(window.content_zoom());
        if zoom == window.content_zoom() { return; }
        window.set_content_zoom(zoom);
        self.settings.window_zoom = zoom;
        self.pending_zoom_save = Some(std::time::Instant::now());
        if self.thread_follow_bottom { self.thread_scroll.scroll_to_bottom(); }
        cx.notify();
    }

    fn open_environment(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::Settings { self.select_settings_panel(SettingsPanel::About, cx); }
        else {
            self.settings_panel = SettingsPanel::About;
            self.settings_body_scroll.set_offset(point(px(0.), px(0.)));
            self.show_page(Page::Settings, cx);
        }
    }

    fn toggle_developer_tools(&self, window: &mut gpui::Window, cx: &mut App) {
        let paint = self.paint();
        let title = self.t("windowMenu.developerTools");
        let pick = self.t("windowMenu.pickElement");
        let close = self.t("windowMenu.closeInspector");
        cx.set_inspector_renderer(Box::new(move |inspector, window, cx| {
            let viewport = window.viewport_size();
            let dimensions = format!(
                "{:.0} × {:.0} · {:.0}%",
                f32::from(viewport.width),
                f32::from(viewport.height),
                window.content_zoom() * 100.0,
            );
            div().id("window-inspector").debug_selector(|| "window-inspector".into()).size_full().flex().flex_col()
                .overflow_y_scroll().p(px(12.)).gap(px(12.))
                .bg(rgb(paint.card)).text_color(rgb(paint.text)).text_size(px(12.))
                .border_l_1().border_color(rgb(paint.line))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                .child(div().text_color(rgb(paint.muted)).child(dimensions))
                .child(div().flex().flex_wrap().gap(px(8.))
                    .child(div().id("inspect-element").tab_index(0).cursor_pointer().px(px(8.)).py(px(4.))
                        .rounded(px(6.)).bg(rgb(paint.hover)).child(pick.clone())
                        .on_click(cx.listener(|inspector, _, window, cx| { inspector.start_picking(); window.refresh(); cx.notify(); })))
                    .child(div().id("close-inspector").tab_index(0).cursor_pointer().px(px(8.)).py(px(4.))
                        .rounded(px(6.)).bg(rgb(paint.hover)).child(close.clone())
                        .on_click(|_, window, cx| window.toggle_inspector(cx))))
                .when_some(inspector.active_element_id(), |panel, element| {
                    panel.child(div().child(element.path.global_id.to_string()))
                        .child(div().text_color(rgb(paint.muted)).child(element.path.source_location.to_string()))
                })
                .into_any_element()
        }));
        window.toggle_inspector(cx);
    }

    fn is_dark(&self) -> bool {
        match self.chat_workspace_theme() {
            WorkspaceTheme::Dispatch | WorkspaceTheme::Cyberpunk => return true,
            WorkspaceTheme::Storyboard | WorkspaceTheme::Review => return false,
            WorkspaceTheme::Classic => {}
        }
        if self.settings.wallpaper_auto_theme {
            if let Some(dark) = self.wallpaper_dark { return dark; }
        }
        self.settings.theme == "dark" || self.settings.theme == "system" && self.system_dark
    }

    fn paint(&self) -> Paint {
        if let Some(paint) = self.workspace_paint() { return paint; }
        let dark = self.is_dark();
        let mut paint = paint_palette(if dark { "dark" } else { "light" }, &self.settings.palette);
        if self.has_wallpaper() {
            let blend = |color, tint| u32::from(rgb(color).blend(rgba(tint))) >> 8;
            if dark {
                for surface in [&mut paint.bg, &mut paint.side, &mut paint.card, &mut paint.active,
                    &mut paint.hover, &mut paint.pre, &mut paint.elev, &mut paint.bubble] {
                    *surface = blend(*surface, 0x83909a26);
                }
                paint.text = blend(paint.text, 0xb8bbc162);
                paint.muted = blend(paint.muted, (paint.text << 8) | 0x1a);
                paint.dim = blend(paint.muted, (paint.bg << 8) | 0x18);
                paint.ok = 0x87b7a1;
                paint.warn = 0xd6b079;
                paint.err = 0xde97a2;
            } else {
                paint.muted = blend(paint.muted, (paint.text << 8) | 0x36);
                paint.dim = paint.muted;
            }
        }
        if let Some(color) = self.settings.text_color {
            paint.text = readable_text_color(color, [paint.bg, paint.side, paint.card, paint.active, paint.hover, paint.pre], dark);
        }
        paint
    }

    fn refresh_work(&mut self) {
        if let Some(work) = self.active_id.as_ref().and_then(|id| self.runs.get(id)).and_then(|run| run.work.as_ref()) {
            self.plan = work.plan.clone();
            self.goal = work.goal.clone();
            self.subagents = work.subagents.clone();
            return;
        }
        let dir = self.active().filter(|_| !self.history_opening()).map(|session| session.dir.clone());
        let (plan, goal, subagents) = loaded_work(dir.as_deref());
        self.plan = plan;
        self.goal = goal;
        self.subagents = subagents;
    }

    fn active(&self) -> Option<&SessionRow> {
        let id = self.active_id.as_deref()?;
        self.sessions.iter().find(|session| session.id == id)
    }

    fn active_sending(&self) -> bool {
        self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(SessionRun::sending)
    }

    fn file_summary_end(&self) -> usize {
        self.active_id.as_ref().and_then(|id| self.runs.get(id))
            .filter(|run| run.sending()).and_then(|run| run.pending_file_summary_from).unwrap_or(self.lines.len())
    }

    fn on_submit(&mut self, text: String, cx: &mut Context<Self>) {
        if self.active_id.as_ref().is_some_and(|id| self.rewinding_sessions.contains(id)) {
            self.put_composer(text, cx);
            self.status = Notice::Key("run.withdrawing");
            cx.notify();
            return;
        }
        let body = text.trim_matches(['\r', '\n']);
        let text = if body.trim().is_empty() { String::new() } else { body.to_string() };
        if text.is_empty() && self.pending_images.is_empty() && self.pending_files.is_empty() {
            return;
        }
        if !self.confirm_slash(&text, self.active_sending(), cx) {
            self.dispatch_prompt(text, cx);
        }
    }

    fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut usable = false;
        for path in paths {
            if pending_image_file(&path) {
                usable = true;
                if !self.pending_images.contains(&path) { self.pending_images.push(path); }
            } else if path.is_file() {
                usable = true;
                if !self.pending_files.contains(&path) { self.pending_files.push(path); }
            }
        }
        if !usable {
            self.status = Notice::Key("run.noAttachments");
        }
        cx.notify();
    }

    fn drop_pending(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.pending_images.len() {
            self.pending_images.remove(index);
            cx.notify();
        }
    }

    fn drop_pending_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.pending_files.len() {
            self.pending_files.remove(index);
            cx.notify();
        }
    }

    fn dispatch_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        let skill = text.trim().strip_prefix('/').and_then(|text| text.split_whitespace().next())
            .is_some_and(|name| self.slash_hits(name).iter().any(|hit| hit.name.eq_ignore_ascii_case(name) && hit.skill));
        if !skill && self.handle_call_command(&text, cx) { return; }
        if !skill && self.handle_local_command(&text, cx) { return; }
        if self.environment.installing {
            self.put_composer(text, cx);
            self.status = Notice::Key("run.updateWait");
            cx.notify(); return;
        }
        let Some(id) = self.active_id.clone() else {
            self.put_composer(text, cx);
            self.status = Notice::Key("run.openFirst");
            cx.notify();
            return;
        };
        if self.cli.path.is_empty() {
            self.put_composer(text, cx);
            self.status = Notice::Key(if self.cli_loading { "run.checkCli" } else { "run.missingCli" });
            cx.notify();
            return;
        }
        let item = QueuedTurn {
            id: self.next_queue_id,
            text,
            images: std::mem::take(&mut self.pending_images),
            files: std::mem::take(&mut self.pending_files),
        };
        self.next_queue_id = self.next_queue_id.wrapping_add(1);
        if self.active_sending() && item.images.is_empty() && item.files.is_empty() {
            let mut words = item.text.split_whitespace();
            if words.next().is_some_and(|word| word.eq_ignore_ascii_case("/goal"))
                && words.next().is_some_and(|word| word.eq_ignore_ascii_case("pause") || word.eq_ignore_ascii_case("clear"))
                && words.next().is_none() {
                let paused = self.runs.get(&id).is_some_and(|run| run.queue_paused);
                self.stop_active_run(cx);
                if let Some(run) = self.runs.get_mut(&id) { run.queue_paused = paused; }
            }
        }
        if !self.active_sending() && (self.history_opening() || self.runs.get(&id).is_some_and(|run| run.opening_agent || run.context_ui.busy())) {
            self.runs.entry(id).or_insert_with(SessionRun::new).queue.push_back(item);
            self.put_composer(String::new(), cx);
            self.status = Notice::Key("run.loadingQueued");
            cx.notify();
            return;
        }
        if self.active_sending() {
            let run = self.runs.entry(id.clone()).or_insert_with(SessionRun::new);
            // Mode commands must reach the CLI as commands and update the work panels.
            let can_steer = item.control_command().is_none() && !run.call_waiting && !run.context_ui.busy() && run.pending_finish.is_none()
                && item.images.is_empty() && item.files.is_empty() && !item.text.is_empty()
                && run.queue.is_empty() && run.steer_pending.is_none();
            let agent = if can_steer { run.agent.clone() } else { None };
            if let Some(agent) = agent {
                let text = self.sessions.iter().find(|session| session.id == id)
                    .map(|session| projects::prompt_text(session, &self.settings.projects, &self.settings.session_projects, &item.text))
                    .unwrap_or_else(|| item.text.clone());
                run.steer_pending = Some(item);
                let tx = run.tx.clone();
                std::thread::spawn(move || {
                    let result = agent.interject(&text);
                    let _ = tx.send(LiveEvent::InterjectResult {
                        accepted: result.is_ok(), error: result.err().unwrap_or_default(),
                    });
                });
                self.status = Notice::Key("run.joining");
            } else {
                run.queue.push_back(item);
                self.status = Notice::Key("run.queue");
            }
            self.put_composer(String::new(), cx);
            cx.notify();
            return;
        }
        if let Err(error) = self.start_session_turn(&id, item.clone(), cx) {
            self.pending_images = item.images;
            self.pending_files = item.files;
            self.put_composer(item.text, cx);
            self.status = error.into();
        } else {
            self.put_composer(String::new(), cx);
            self.page = Page::Chat;
        }
        cx.notify();
    }

    fn sync_auto_compact_latch(&mut self, id: &str) {
        let cap = self.sessions.iter().find(|session| session.id == id).map(|session| session.context_cap).unwrap_or(0);
        if let Some(run) = self.runs.get_mut(id) {
            run.auto_compact_latched = crate::live_usage::auto_compact_latched(cap, run.context_usage.used, run.auto_compact_latched);
        }
    }

    fn maybe_auto_compact(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.active_id.as_deref() != Some(id) || self.environment.installing || self.rewinding_sessions.contains(id) { return; }
        self.sync_auto_compact_latch(id);
        let cap = self.sessions.iter().find(|session| session.id == id).map(|session| session.context_cap).unwrap_or(0);
        let decision = self.runs.get(id).map(|run| {
            let busy = run.context_ui.busy() || run.context_usage.estimated || run.sending() || run.opening_agent || run.opening_history.is_some() || run.queue_paused
                || run.steer_pending.is_some() || !run.queue.is_empty() || run.call_reserved;
            crate::live_usage::should_auto_compact(cap, run.context_usage.used, run.auto_compact_latched, busy)
        });
        if decision != Some(true) { return; }
        if let Some(run) = self.runs.get_mut(id) { run.auto_compact_latched = true; }
        let compact = QueuedTurn { id: self.next_queue_id, text: "/compact".into(), images: Vec::new(), files: Vec::new() };
        self.next_queue_id = self.next_queue_id.wrapping_add(1);
        if let Err(error) = self.start_turn(id, compact, false, cx) {
            if let Some(run) = self.runs.get_mut(id) {
                run.auto_compact_latched = false;
                run.context_ui.show(Notice::Fields("context.failureReason", vec![("error", error.clone())]), true);
            }
            self.status = error.into();
        }
    }

    fn defer_for_auto_compact(&mut self, id: &str, item: &QueuedTurn) -> bool {
        if item.images.is_empty() && item.files.is_empty() {
            if let Some(command) = item.text.trim().strip_prefix('/') {
                if command.split_whitespace().next().is_some_and(|name| name.eq_ignore_ascii_case("compact")) { return false; }
            }
        }
        let cap = self.sessions.iter().find(|session| session.id == id).map(|session| session.context_cap).unwrap_or(0);
        let Some(run) = self.runs.get_mut(id) else { return false; };
        if run.context_usage.estimated || run.context_ui.busy() { return false; }
        let used = run.context_usage.used;
        run.auto_compact_latched = crate::live_usage::auto_compact_latched(cap, used, run.auto_compact_latched);
        crate::live_usage::should_auto_compact(cap, used, run.auto_compact_latched, false)
    }

    fn start_session_turn(&mut self, id: &str, item: QueuedTurn, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.defer_for_auto_compact(id, &item) { return self.start_turn(id, item, true, cx); }
        let queued_id = item.id;
        let run = self.runs.entry(id.to_string()).or_insert_with(SessionRun::new);
        run.auto_compact_latched = true;
        run.queue.push_front(item);
        let compact = QueuedTurn { id: self.next_queue_id, text: "/compact".into(), images: Vec::new(), files: Vec::new() };
        self.next_queue_id = self.next_queue_id.wrapping_add(1);
        match self.start_turn(id, compact, false, cx) {
            Ok(()) => Ok(()),
            Err(error) => {
                if let Some(run) = self.runs.get_mut(id) {
                    run.auto_compact_latched = false;
                    run.context_ui.show(Notice::Fields("context.failureReason", vec![("error", error.clone())]), true);
                    if run.queue.front().is_some_and(|queued| queued.id == queued_id) { run.queue.pop_front(); }
                }
                Err(error)
            }
        }
    }

    fn start_turn(&mut self, id: &str, item: QueuedTurn, echo: bool, cx: &mut Context<Self>) -> Result<(), String> {
        if self.runs.get(id).is_some_and(|run| run.opening_history.is_some() || run.opening_agent) { return Err(self.t("run.openingHistory")); }
        if self.rewinding_sessions.contains(id) { return Err(self.t("run.withdrawing")); }
        if self.environment.installing { return Err(self.t("run.updateWait")); }
        self.history_generation = self.history_generation.wrapping_add(1);
        let session = self.sessions.iter().find(|session| session.id == id).cloned()
            .ok_or_else(|| self.t("run.missing"))?;
        let cwd = PathBuf::from(&session.cwd);
        if !cwd.is_absolute() { return Err(self.t("chat.noCwd")); }
        let project_roots = session_project_roots(&cwd, projects::project_for_session(
            &session, &self.settings.projects, &self.settings.session_projects)
            .map(|project| project.dirs.as_slice()).unwrap_or_default());
        if self.cli.path.is_empty() { return Err(self.t("run.missingCli")); }
        if self.runs.get(id).is_some_and(|run| run.sending()) { return Err(self.t("run.prevBusy")); }
        self.note_automation(id, &item.text)?;
        let command = item.control_command();
        let prompt = if command.is_some() {
            item.text.trim().to_string()
        } else {
            projects::prompt_text(&session, &self.settings.projects, &self.settings.session_projects, &item.text)
        };
        desktop::save_session_stopped(&session.dir, false)?;
        if echo {
            self.runs.entry(id.into()).or_insert_with(SessionRun::new).pending_turn =
                Some(PendingTurn { item: item.clone(), dispatched: false });
            if let Err(error) = self.persist_runtime() {
                if let Some(run) = self.runs.get_mut(id) { run.pending_turn = None; }
                return Err(error);
            }
        }
        self.promote_running_sidebar(id);
        let file_summary_from = self.session_lines(id).len();
        let title = if echo && session.needs_title() { sessions::title_from_user_text(&item.text) } else { None };
        let title_save = title.and_then(|title| {
            let row = self.sessions.iter_mut().find(|row| row.id == id)?;
            row.set_title(title.clone());
            Some((session.dir.clone(), title, self.startup_tx.clone()))
        });
        let compact = command.is_some() && prompt.eq_ignore_ascii_case("/compact");
        if self.active_id.as_deref() == Some(id) {
            self.pop = None;
            self.status = if compact { Notice::Key("run.compacting") } else { Notice::default() };
            self.thread_follow_bottom = true;
            self.thread_scroll.scroll_to_bottom();
        }
        let run = self.runs.entry(session.id.clone()).or_insert_with(SessionRun::new);
        if compact && session.context_cap == crate::live_usage::CONTEXT_CAP_256K {
            run.auto_compact_latched = true;
        }
        run.context_ui.command = compact;
        if compact { run.begin_compaction(None, None); }
        run.rejected_403.remove(&item.id);
        run.last_agent_use = std::time::Instant::now();
        run.prompt_in_flight = true;
        run.pending_file_summary_from = Some(file_summary_from);
        run.completed = false;
        run.set_progress(Some(if compact { RunProgress::Compacting } else { RunProgress::Waiting }));
        run.sync_run_clock();
        run.last_error.clear();
        run.turn_usage.reset();
        run.status = Notice::Key(if compact { "run.compacting" } else { "run.working" });
        crate::diagnostics::record("prompt:start", true, 0);
        let agent = run.agent.clone();
        let cli = PathBuf::from(&self.cli.path);
        let id = session.id;
        let model = session.model;
        let effort = session.effort;
        let approve = acp::AccessMode::from_settings(&self.settings.access_mode, self.cli_config.yolo);
        let proxy = self.settings.active_proxy();
        let wake = self.pump.clone();
        run.spawn_turn(move |tx, cancelled| {
            if let Some((dir, proposed, events)) = title_save {
                if let Ok(saved) = desktop::save_automatic_session_title(&dir, &id, &proposed) {
                    if saved != proposed {
                        let _ = events.send(StartupEvent::SessionTitle { session_id: id.clone(), dir, proposed, saved });
                    }
                }
            }
            acp::send_turn(agent, &cli, &cwd, &id, &prompt, &item.images, &item.files, &model, &effort, session.context_cap, approve,
                &project_roots, proxy.as_deref(), acp::LiveSender::new(tx, wake), cancelled);
        });
        self.sync_desktop_busy();
        cx.notify();
        Ok(())
    }

    fn append_user_line(&mut self, id: &str, item: &QueuedTurn, interjection: bool) {
        let user_line = ChatLine {
            source_offset: None,
            usage: None,
            role: Role::User,
            interjection,
            created_at: chrono::Utc::now().to_rfc3339(),
            body: item.text.clone(),
            images: item.images.iter().map(|path| path.display().to_string()).collect(),
            inline_images: Vec::new(),
            files: item.files.iter().map(|path| path.display().to_string()).collect(),
            edit: None,
            tool_kind: String::new(),
            tool_input: String::new(),
            tool_output: String::new(), tool_content: serde_json::Value::Null,
            tool_id: String::new(),
            tool_status: String::new(),
        };
        if self.active_id.as_deref() == Some(id) {
            self.lines.push(user_line);
        } else {
            self.runs.entry(id.to_string()).or_insert_with(SessionRun::new)
                .lines.get_or_insert_with(Vec::new).push(user_line);
        }
    }

    fn session_lines(&self, id: &str) -> &[ChatLine] {
        if self.active_id.as_deref() == Some(id) { &self.lines }
        else { self.runs.get(id).and_then(|run| run.lines.as_deref()).unwrap_or_default() }
    }

    fn start_new_session(&mut self, cwd_override: Option<String>, cx: &mut Context<Self>) {
        if self.environment.installing { self.status = Notice::Key("run.updateWait"); cx.notify(); return; }
        if self.creating_session {
            self.status = Notice::Key("run.creating");
            cx.notify();
            return;
        }
        self.show_page(Page::Chat, cx);
        let Some(cwd) = cwd_override else { self.open_project_picker(cx); return; };
        if self.cli.path.is_empty() {
            self.status = Notice::Key(if self.cli_loading { "run.checkCli" } else { "run.missingCli" });
            cx.notify();
            return;
        }
        self.creating_session = true;
        self.status = Notice::Key("run.creating");
        self.last_new_session_cwd = cwd.clone();
        let cwd = PathBuf::from(cwd);
        let title = self.t("nav.newChat");
        let model = self.cli_config.default_model.clone();
        let cli = PathBuf::from(&self.cli.path);
        let approve = acp::AccessMode::from_settings(&self.settings.access_mode, self.cli_config.yolo);
        let proxy = self.settings.active_proxy();
        let tx = acp::LiveSender::new(self.event_tx.clone(), self.pump.clone());
        let project_roots = session_project_roots(&cwd, self.pending_project.as_ref().map(|draft| draft.dirs.as_slice()).unwrap_or_default());
        std::thread::spawn(move || acp::make_session(&cli, &cwd, &title, &model, approve, &project_roots, proxy.as_deref(), tx));
        cx.notify();
    }

    fn ensure_pump(&mut self, cx: &mut Context<Self>) {
        if self.pump.is_some() { return; }
        let (signal, wake) = smol::channel::bounded(1);
        self.pump = Some(signal);
        cx.spawn(async move |this, cx| {
            use std::time::{Duration, Instant};
            let mut delay_ms = 32;
            let mut last_batch: Option<Instant> = None;
            loop {
                // The timer also drives tray actions, drafts, and completion settling.
                // An idle window must not make the first reply wait for that timer.
                let timer = cx.background_executor().timer(Duration::from_millis(delay_ms));
                smol::future::or(async { let _ = wake.recv().await; }, timer).await;
                if let Some(remaining) = last_batch.and_then(|at| Duration::from_millis(16).checked_sub(at.elapsed())) {
                    cx.background_executor().timer(remaining).await;
                }
                // Consume the coalesced signal before draining. A concurrent send
                // after this point will wake the next frame, even at the batch limit.
                let _ = wake.try_recv();
                last_batch = Some(Instant::now());
                let next = this.update(cx, |shell, cx| {
                    shell.drain_events(cx);
                    let busy = shell.sync_desktop_busy();
                    if shell.page == Page::Chat && shell.active_sending() { 32 }
                    else if shell.cli_loading || shell.sessions_loading || shell.creating_session
                        || busy || !shell.rewinding_sessions.is_empty()
                        || shell.runs.values().any(|run| run.opening_agent) { 80 } else { 300 }
                });
                match next {
                    Ok(delay) => delay_ms = delay,
                    Err(_) => break,
                }
            }
        })
        .detach();
    }

    fn drain_events(&mut self, cx: &mut Context<Self>) {
        crate::instance::poll_activation();
        let tray_actions = self.tray.as_ref().map_or_else(Vec::new, crate::tray::Tray::take_actions);
        for action in tray_actions {
            if self.modal_open() { break; }
            match action {
                crate::tray::TrayAction::NewSession => self.start_new_session(None, cx),
                crate::tray::TrayAction::Settings => self.show_page(Page::Settings, cx),
            }
        }
        self.advance_session_calls(cx);
        self.environment_tick(cx);
        if let Some(run) = self.active_id.as_ref().and_then(|id| self.runs.get_mut(id)) {
            if run.context_ui.expire() { cx.notify(); }
        }
        self.maybe_resume_goal(cx);
        let terminal_live = self.chat_workspace_theme() == WorkspaceTheme::Cyberpunk
            && !self.workspace_view.show_history && self.active_sending();
        if self.page == Page::Chat && self.last_run_animation.elapsed() >= std::time::Duration::from_millis(if terminal_live { 40 } else { 110 })
            && self.runs.values().any(|run| run.sending() || run.context_ui.compacting()) {
            self.last_run_animation = std::time::Instant::now();
            cx.notify();
        }
        if std::time::Instant::now() >= self.runtime_save_at && self.runtime_loaded {
            self.runtime_save_at = std::time::Instant::now() + std::time::Duration::from_secs(1);
            let error = self.persist_runtime().err().map(|error| Notice::Fields("run.pendingSaveError", vec![("error", error)]));
            if self.runtime_save_error != error {
                self.runtime_save_error = error;
                cx.notify();
            }
        }
        self.flush_drafts(false);
        self.flush_sidebar_order();
        self.flush_window_state();
        self.flush_wallpaper_dim();
        if !self.usage_loading && std::time::Instant::now() >= self.usage_next_refresh { self.refresh_usage(); }
        let mut startup = Vec::new();
        while let Ok(event) = self.startup_events.try_recv() {
            startup.push(event);
        }
        let mut batch = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            batch.push(event);
        }
        let mut session_batch = Vec::new();
        let now = std::time::Instant::now();
        for (id, run) in &mut self.runs {
            let start = session_batch.len();
            let full = run.drain_live_events(now, |event| {
                if session_batch.len() > start {
                    match (session_batch.last_mut().map(|(_, event)| event), &event) {
                        (Some(LiveEvent::Assistant(text)), LiveEvent::Assistant(chunk))
                        | (Some(LiveEvent::Thought(text)), LiveEvent::Thought(chunk)) => {
                            text.push_str(chunk);
                            return;
                        }
                        _ => {}
                    }
                }
                session_batch.push((id.clone(), event));
            });
            if full {
                if let Some(wake) = &self.pump { let _ = wake.try_send(()); }
            }
        }
        if !batch.is_empty() || !session_batch.is_empty() { self.history_generation = self.history_generation.wrapping_add(1); }
        if startup.is_empty() && batch.is_empty() && session_batch.is_empty() {
            self.evict_background_history(BACKGROUND_HISTORY_BUDGET);
            return;
        }
        let mut needs_redraw = !startup.is_empty() || !batch.is_empty();
        for event in startup {
            match event {
                StartupEvent::SessionTitle { session_id, dir, proposed, saved } => {
                    if let Some(row) = self.sessions.iter_mut().find(|row| row.id == session_id && row.dir == dir && row.title == proposed) {
                        row.set_title(saved);
                    }
                }
                StartupEvent::Questions { session_id, generation, marks } => {
                    if generation == self.question_generation { self.question_index.insert(session_id, marks); }
                }
                StartupEvent::HistoryPage { session_id, generation, page, destination, result } => {
                    self.finish_history(&session_id, generation, page, destination, result);
                }
                StartupEvent::Reloaded { generation, history_generation, baseline, sessions, active_id, history, work } => {
                    if generation == self.reload_generation {
                        self.sessions_loading = false;
                        self.sessions = sessions::merge_refresh(&self.sessions, &baseline, sessions);
                        if history_generation == self.history_generation && active_id == self.active_id && !self.active_sending() {
                            if let Some(history) = history {
                                self.history_loading = None;
                                self.pending_history_scroll = None;
                                self.lines = history.lines; self.history_page = 1; self.history_truncated = history.truncated;
                                if let Some(run) = active_id.as_ref().and_then(|id| self.runs.get_mut(id)) { run.history_touched = false; }
                                self.refresh_question_index();
                                self.open_tools.clear(); self.thought_expansion.clear(); self.open_groups.clear();
                                self.pasted_transcripts.borrow_mut().clear(); self.parsed.borrow_mut().clear();
                                self.thread_layout.get_mut().reset();
                            }
                            if let Some((plan, goal, subagents)) = work { self.plan = plan; self.goal = goal; self.subagents = subagents; }
                        }
                        if self.history_generation == history_generation {
                            self.status = Notice::Fields("run.refresh", vec![("n", self.sessions.len().to_string())]);
                        }
                        if !self.query.trim().is_empty() { self.begin_search(); }
                    }
                }
                StartupEvent::Usage { result, speed } => {
                    self.usage_loading = false;
                    if let Ok(usage) = result { self.settings.usage = usage; self.usage_speed = speed; }
                    self.finish_usage_cards();
                    if self.usage_refresh_pending { self.usage_refresh_pending = false; self.refresh_usage(); }
                }
                StartupEvent::SessionSpeed { id, generation, speed } => {
                    if let Some(run) = self.runs.get_mut(&id).filter(|run| run.speed_generation == generation) {
                        run.session_speed = speed;
                    }
                }
                StartupEvent::IconUpdated { old, result } => {
                    self.icon_shortcut_busy = false;
                    if old == (self.settings.app_icon == "old") { if let Err(error) = result { self.settings_message = Err(error); } }
                    if let Some(old) = self.icon_shortcut_pending.take() { self.update_icon_shortcuts(old); }
                }
                StartupEvent::Cli(health, account) => {
                    self.cli = health;
                    self.account = account;
                    self.cli_loading = false;
                    if !self.environment.checked_setup {
                        self.environment.checked_setup = true;
                        self.environment.setup_pending = !self.settings.setup_dismissed || !self.cli.exists;
                    }
                    if self.page == Page::Settings { self.refresh_models(); }
                    if self.page == Page::Plugins && !self.plugin_loaded { self.load_plugins(false); }
                    if self.page == Page::Settings && self.settings_panel == SettingsPanel::Plugins && !self.plugin_loaded { self.load_plugins(false); }
                    if self.page == Page::Settings && self.settings_panel == SettingsPanel::Mcp && !self.mcp_loaded { self.load_mcp(); }
                    if let Some(id) = self.active_id.clone().filter(|_| self.page == Page::Chat) { self.connect_open_session(&id); }
                }
                StartupEvent::Models { generation, result } => {
                    if generation == self.models_generation {
                        self.models_loading = false;
                        if let Ok((models, default)) = result {
                            if !models.is_empty() { self.models = models; }
                            if self.settings_form.model.is_empty() {
                                self.settings_form.model = default.or_else(|| self.models.first().map(|model| model.id.clone())).unwrap_or_default();
                            }
                        }
                    }
                }
                StartupEvent::Search { generation, hits } => {
                    if generation == self.search_generation.load(std::sync::atomic::Ordering::SeqCst) {
                        self.search_results = hits;
                        self.search_pending = false;
                    }
                }
                StartupEvent::Integration { operation, cwd, result } => self.finish_integration(operation, &cwd, result, cx),
                StartupEvent::Updates { manual, desktop, cli } => self.finish_updates(manual, desktop, cli),
                StartupEvent::CliInstalled(result) => {
                    self.environment.installing = false;
                    match result {
                        Ok(true) => {
                            self.flush_drafts(true);
                            if let Err(error) = self.persist_runtime().and_then(|_| crate::updates::restart_native()) { self.status = error.into(); }
                            else { cx.quit(); }
                        }
                        result => {
                            self.environment.description = match result {
                                Err(error) => error.into(),
                                _ => Notice::Key("env.unchanged"),
                            };
                            self.status = self.environment.description.clone(); self.refresh_cli();
                        }
                    }
                }
                StartupEvent::DiagnosticsExported(result) => self.status = match result {
                    Ok(()) => Notice::Key("run.diagExported"),
                    Err(error) => error.into(),
                },
                StartupEvent::ModelConfigured { session_id, generation, result } => {
                    if !self.runs.get(&session_id).is_some_and(|run| run.config_generation == generation) { continue; }
                    if self.finish_context_switch(&session_id, &result, cx) { continue; }
                    if self.active_id.as_ref() == Some(&session_id) {
                        self.status = match result {
                            Ok(true) => Notice::Key("run.modelApplied"),
                            Err(error) => Notice::Fields("run.applyFailed", vec![("error", error)]),
                            _ => self.status.clone(),
                        };
                    }
                }
                StartupEvent::Rewound { session_id, draft, result } => self.finish_rewind(&session_id, draft, result, cx),
                StartupEvent::Hooks { generation, hooks } => {
                    if generation == self.hooks_generation {
                        self.hooks = hooks;
                        self.hooks_loading = false;
                        self.hooks_loaded = true;
                    }
                }
            }
        }
        let mut has_visible_events = !batch.is_empty();
        for event in batch {
            self.apply_live(event, cx);
        }
        let mut completions = HashMap::new();
        for (id, event) in session_batch {
            let active = self.active_id.as_deref() == Some(id.as_str());
            has_visible_events |= active;
            needs_redraw |= active || !matches!(&event, LiveEvent::Assistant(_) | LiveEvent::Thought(_));
            let completion = matches!(&event, LiveEvent::TurnFinished | LiveEvent::BackgroundActivity { busy: false });
            let was_sending = completion && self.runs.get(&id).is_some_and(SessionRun::sending);
            self.apply_session_live(&id, event, cx);
            if completion { *completions.entry(id).or_insert(false) |= was_sending; }
        }
        // The same read can contain a completion and a new background wake.
        // Apply both before advertising idle or releasing the next queued prompt.
        for (id, was_sending) in completions {
            if was_sending && self.runs.get(&id).is_some_and(|run| run.completed && !run.sending()) {
                self.notify_session_done(&id, self.active_id.as_deref() != Some(id.as_str()));
            }
            self.flush_session_queue(&id, cx);
            self.maybe_auto_compact(&id, cx);
        }
        self.evict_idle_agents();
        self.evict_background_history(BACKGROUND_HISTORY_BUDGET);
        if has_visible_events { self.last_run_animation = std::time::Instant::now(); }
        if needs_redraw { cx.notify(); }
    }

    fn apply_session_live(&mut self, id: &str, event: LiveEvent, cx: &mut Context<Self>) {
        let needs_history = matches!(&event, LiveEvent::Assistant(_) | LiveEvent::Thought(_) | LiveEvent::Media(_)
            | LiveEvent::Usage(_) | LiveEvent::Tool { .. } | LiveEvent::ToolContent { .. } | LiveEvent::PromptDispatch
            | LiveEvent::TurnFinished | LiveEvent::TurnStopped | LiveEvent::Failed(_) | LiveEvent::BackgroundFailed(_)
            | LiveEvent::BackgroundActivity { .. } | LiveEvent::InterjectResult { .. });
        if needs_history {
            if self.runs.get(id).is_some_and(|run| run.parked_history.is_some()) {
                if let Some(dir) = self.sessions.iter().find(|row| row.id == id).map(|row| row.dir.clone()) {
                    self.start_open_history(id.to_string(), dir, cx);
                }
            }
            if let Some(events) = self.runs.get_mut(id).and_then(|run| run.history_events.as_mut()) {
                events.push(event);
                return;
            }
        }
        // Tool updates may change a row that already has a source offset.
        if matches!(&event, LiveEvent::Assistant(_) | LiveEvent::Thought(_) | LiveEvent::Media(_) | LiveEvent::Usage(_)
            | LiveEvent::Tool { .. } | LiveEvent::ToolContent { .. } | LiveEvent::TurnFinished
            | LiveEvent::TurnStopped | LiveEvent::Failed(_) | LiveEvent::BackgroundFailed(_)
            | LiveEvent::BackgroundActivity { busy: false }) {
            if let Some(run) = self.runs.get_mut(id) { run.mark_history_touched(); }
        }
        self.observe_goal_reply(id, &event, cx);
        self.observe_call_activity(id, &event);
        let event = match event {
            LiveEvent::PromptDispatch => {
                let item = self.runs.get_mut(id).and_then(|run| run.pending_turn.as_mut()).and_then(|pending| {
                    if pending.dispatched { return None; }
                    pending.dispatched = true;
                    Some(pending.item.clone())
                });
                if let Some(item) = item { self.append_user_line(id, &item, false); }
                cx.notify();
                return;
            }
            LiveEvent::Usage(usage) => { self.apply_usage(id, usage, cx); return; }
            LiveEvent::Commands(commands) => {
                if let Some(run) = self.runs.get_mut(id) { run.commands = commands; }
                self.slash_index = 0; cx.notify(); return;
            }
            LiveEvent::Models { current, available } => {
                if let Some(run) = self.runs.get_mut(id).filter(|_| !available.is_empty()) { run.live_models = available; }
                if let Some(session) = self.sessions.iter_mut().find(|row| row.id == id && row.model.is_empty()) {
                    session.model = current;
                }
                cx.notify();
                return;
            }
            LiveEvent::SessionConnected(result) => {
                if let Some(run) = self.runs.get_mut(id) {
                    run.opening_agent = false;
                    if let Err(error) = result {
                        run.agent = None;
                        run.status = Notice::Fields("run.connectError", vec![("error", error)]);
                        if self.active_id.as_deref() == Some(id) { self.status = run.status.clone(); }
                    }
                }
                self.flush_session_queue(id, cx);
                self.maybe_auto_compact(id, cx);
                cx.notify();
                return;
            }
            LiveEvent::Codebase(change) => {
                if change != work::CodebaseChange::Empty {
                    if let Some(run) = self.runs.get_mut(id) { run.codebase = Some(change); }
                }
                cx.notify(); return;
            }
            LiveEvent::ContextWindow { model, size } => {
                self.confirm_context_window(id, &model, size, cx);
                return;
            }
            LiveEvent::Note(message @ Notice::Fields("run.applyFailed", _)) => {
                if let Some(run) = self.runs.get_mut(id) {
                    if !run.queue.is_empty() { run.queue_paused = true; }
                    run.context_ui.show(message, true);
                }
                cx.notify();
                return;
            }
            LiveEvent::Compacting(event) => {
                self.apply_compaction(id, event, cx);
                return;
            }
            event => event,
        };
        if self.runs.get(id).is_some_and(|run| run.context_ui.compacting()) {
            let terminal = match &event {
                LiveEvent::TurnFinished if self.runs[id].context_ui.command =>
                    Some(acp::Compaction::Completed { before: None, after: None }),
                LiveEvent::TurnFinished => Some(acp::Compaction::Failed(self.t("context.noResult"))),
                LiveEvent::TurnStopped => Some(acp::Compaction::Cancelled),
                LiveEvent::Failed(error) | LiveEvent::BackgroundFailed(error) => Some(acp::Compaction::Failed(error.clone())),
                _ => None,
            };
            if let Some(compaction) = terminal { self.apply_compaction(id, compaction, cx); }
        }
        match &event {
            LiveEvent::TurnFinished => crate::diagnostics::record("prompt:finished", true, 0),
            LiveEvent::TurnStopped => crate::diagnostics::record("prompt:stopped", true, 0),
            LiveEvent::Failed(_) | LiveEvent::BackgroundFailed(_) => crate::diagnostics::record("prompt:failed", false, 0),
            LiveEvent::Permission { .. } => crate::diagnostics::record("permission:requested", true, 0),
            _ => {}
        }
        if matches!(&event, LiveEvent::Plan(_) | LiveEvent::Goal(_) | LiveEvent::Subagent(_) | LiveEvent::ChildStream { .. }) {
            self.apply_session_work(id, event, cx);
            return;
        }
        let event = match event {
            LiveEvent::InterjectResult { accepted, error } => {
                self.finish_interject(id, accepted, &error, cx);
                return;
            }
            other => other,
        };
        if matches!(&event, LiveEvent::TurnFinished | LiveEvent::TurnStopped | LiveEvent::BackgroundActivity { busy: false }) {
            self.refresh_session_speed(id);
            if self.usage_loading { self.usage_refresh_pending = true; }
            else { self.usage_next_refresh = std::time::Instant::now() + std::time::Duration::from_millis(800); }
        }
        if matches!(&event, LiveEvent::BackgroundActivity { busy: true })
            && self.runs.get(id).is_some_and(|run| !run.sending())
        {
            // A background wake continues the last user turn, including edits made before the wake.
            let from = self.session_lines(id).iter().rposition(|line| line.role == Role::User && !line.interjection).unwrap_or(0);
            if let Some(run) = self.runs.get_mut(id) { run.pending_file_summary_from = Some(from); }
            self.promote_running_sidebar(id);
        }
        let active = self.active_id.as_deref() == Some(id);
        if matches!(event, LiveEvent::TurnFinished | LiveEvent::TurnStopped | LiveEvent::BackgroundActivity { busy: false }) {
            if let Some(session) = self.sessions.iter().find(|s| s.id == id) {
                let roots = [Path::new(&session.cwd), session.dir.as_path()];
                let lines = if active { Some(&mut self.lines) } else { self.runs.get_mut(id).and_then(|run| run.lines.as_mut()) };
                if let Some(lines) = lines { for line in lines.iter_mut().rev().take_while(|line| line.role != Role::User) {
                    if line.role == Role::Assistant { history::resolve_markdown_images(line, &roots); }
                } }
            }
        }
        if !active {
            if let Some(run) = self.runs.get_mut(id) {
                run.apply_offscreen_event(event);
            } else if let LiveEvent::Ready(agent) = event {
                agent.shutdown();
            }
            self.attach_turn_usage(id);
            return;
        }
        if let Some(run) = self.runs.get_mut(id) { run.observe_progress(&event); }
        match event {
            LiveEvent::Ready(agent) => {
                if let Some(run) = self.runs.get_mut(id) { run.agent = Some(agent); }
                else { agent.shutdown(); }
            }
            LiveEvent::Assistant(text) => self.apply_session_stream(id, Role::Assistant, text),
            LiveEvent::Thought(text) => self.apply_session_stream(id, Role::Thought, text),
            LiveEvent::Media(media) => Self::append_media_line(&mut self.lines, media),
            LiveEvent::ToolContent { id, content } => Self::apply_tool_content(&mut self.lines, &id, content),
            LiveEvent::Tool { id: tool_id, title, kind, input, output, status } => {
                if active {
                    self.upsert_tool(tool_id, title, kind, input, output, status);
                } else if let Some(run) = self.runs.get_mut(id) {
                    Self::upsert_tool_line(run.lines.get_or_insert_with(Vec::new), tool_id, title, kind, input, output, status);
                }
            }
            LiveEvent::Permission { request_id, title, choices } => {
                if let Some(run) = self.runs.get_mut(id) {
                    run.permissions.push(PermissionPrompt { request_id, title, choices });
                    run.status = Notice::Key("run.permission");
                }
                if active { self.status = Notice::Key("run.permission"); }
            }
            event @ (LiveEvent::TurnFinished | LiveEvent::TurnStopped | LiveEvent::Failed(_) | LiveEvent::BackgroundActivity { .. } | LiveEvent::BackgroundFailed(_)) => {
                let refresh_work = matches!(&event, LiveEvent::TurnFinished);
                if let Some(run) = self.runs.get_mut(id) {
                    if let Some(status) = run.apply_activity(event) {
                        Self::settle_tool_lines(&mut self.lines, status);
                    }
                    self.status = run.status.clone();
                }
                if refresh_work { self.refresh_work(); }
            }
            LiveEvent::Note(text) => { if active { self.status = text.into(); } }
            LiveEvent::Usage(_) | LiveEvent::Commands(_) | LiveEvent::Models { .. } | LiveEvent::SessionConnected(_)
            | LiveEvent::Codebase(_) | LiveEvent::Compacting(_) | LiveEvent::ContextWindow { .. } | LiveEvent::PromptDispatch => {},
            LiveEvent::SessionMade { .. } | LiveEvent::DirPicked(_) | LiveEvent::FilesPicked { .. }
            | LiveEvent::InterjectResult { .. } | LiveEvent::Plan(_) | LiveEvent::Goal(_)
            | LiveEvent::Subagent(_) | LiveEvent::ChildStream { .. } => {}
        }
        self.attach_turn_usage(id);
        cx.notify();
    }

    fn sync_desktop_busy(&self) -> bool {
        let count = self.runs.values().filter(|run| run.sending()).count();
        if let Some(tray) = &self.tray { tray.set_busy_count(count); }
        count != 0
    }

    fn notify_session_done(&self, id: &str, force: bool) {
        if !self.settings.general.notify_on_done { return; }
        let Some(tray) = self.tray.as_ref() else { return; };
        let title = self.sessions.iter().find(|session| session.id == id).map(|session| session.title.as_str()).unwrap_or("Grok");
        tray.notify_done(title, force);
    }

    fn apply_session_work(&mut self, id: &str, event: LiveEvent, cx: &mut Context<Self>) {
        let Some(dir) = self.sessions.iter().find(|session| session.id == id).map(|session| session.dir.clone()) else { return; };
        let run = self.runs.entry(id.to_string()).or_insert_with(SessionRun::new);
        let work = run.work.get_or_insert_with(|| work::WorkState::load(&dir));
        let result = match event {
            LiveEvent::Plan(update) => work.apply_plan(&dir, &update),
            LiveEvent::Goal(update) => {
                let result = work.apply_goal(&dir, &update);
                if result.is_ok() && work.goal.is_none() { run.plan_mode = false; }
                result
            }
            LiveEvent::Subagent(update) => { work.apply_subagent(&update); Ok(()) }
            LiveEvent::ChildStream { child_id, update } => { work.apply_child_stream(&child_id, &update); Ok(()) }
            _ => return,
        };
        if let Err(error) = result {
            run.status = Notice::Fields("run.saveFailed", vec![("error", error.to_string())]);
            if self.active_id.as_deref() == Some(id) { self.status = run.status.clone(); }
        }
        if self.active_id.as_deref() == Some(id) { self.refresh_work(); }
        cx.notify();
    }

    fn flush_session_queue(&mut self, id: &str, cx: &mut Context<Self>) {
        let next = self.runs.get_mut(id).and_then(SessionRun::take_next_queued);
        let Some(item) = next else { return; };
        if let Err(error) = self.start_session_turn(id, item.clone(), cx) {
            if let Some(run) = self.runs.get_mut(id) {
                run.queue.push_front(item);
                run.queue_paused = true;
                run.status = error.clone().into();
            }
            if self.active_id.as_deref() == Some(id) { self.status = error.into(); }
        }
    }

    fn finish_interject(&mut self, id: &str, accepted: bool, _error: &str, cx: &mut Context<Self>) {
        if !self.runs.get(id).is_some_and(|run| run.steer_pending.is_some()) { return; }
        let item = self.runs.get_mut(id).and_then(|run| run.resolve_steer(accepted));
        if accepted {
            if let Some(item) = item { self.append_user_line(id, &item, true); }
            if let Some(run) = self.runs.get_mut(id) {
                run.status = Notice::Key(if run.sending() { "run.joined" } else { "run.done" });
                if self.active_id.as_deref() == Some(id) { self.status = run.status.clone(); }
            }
        } else if let Some(run) = self.runs.get_mut(id) {
            run.status = Notice::Key("run.queueFallback");
            if self.active_id.as_deref() == Some(id) { self.status = run.status.clone(); }
        }
        self.flush_session_queue(id, cx);
        cx.notify();
    }

    fn remove_queued_turn(&mut self, session_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        if let Some(run) = self.runs.get_mut(session_id) {
            run.queue.retain(|item| item.id != queue_id);
            run.uncertain_steer.remove(&queue_id);
            run.rejected_403.remove(&queue_id);
        }
        if self.queue_editor.as_ref().is_some_and(|editor| editor.session_id == session_id && editor.queue_id == queue_id) {
            self.queue_editor = None;
        }
        cx.notify();
    }

    fn edit_queued_turn(&mut self, session_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        if self.queue_editor.as_ref().is_some_and(|editor| editor.session_id == session_id && editor.queue_id == queue_id) { return; }
        self.save_queue_editor(cx);
        let Some(text) = self.runs.get(session_id).and_then(|run| run.queue.iter().find(|item| item.id == queue_id))
            .map(|item| item.text.clone()) else { return; };
        let placeholder = self.t("queue.editHint");
        let input = cx.new(|cx| TextInput::new(placeholder, true, cx).roomy());
        input.update(cx, |input, cx| input.set_text(text, cx));
        let sid = session_id.to_string();
        let subscription = cx.subscribe(&input, move |shell, _, event, cx| {
            if let DraftEvent::Submit(text) = event { shell.finish_queue_edit(&sid, queue_id, text.to_string(), cx); }
        });
        self.queue_editor = Some(QueueEditor { session_id: session_id.to_string(), queue_id, input, _subscription: subscription, blur: None });
        cx.notify();
    }

    fn save_queue_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.queue_editor.as_ref() {
            let (id, queue_id, text) = (editor.session_id.clone(), editor.queue_id, editor.input.read(cx).text().to_string());
            self.finish_queue_edit(&id, queue_id, text, cx);
        }
    }

    fn finish_queue_edit(&mut self, session_id: &str, queue_id: u64, text: String, cx: &mut Context<Self>) {
        if let Some(item) = self.runs.get_mut(session_id).and_then(|run| run.queue.iter_mut().find(|item| item.id == queue_id)) {
            if !text.trim_end().is_empty() { item.text = text.trim_end().to_string(); }
        }
        self.queue_editor = None;
        cx.notify();
    }

    fn interrupt_for_queued_turn(&mut self, session_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        if self.active_id.as_deref() != Some(session_id) { return; }
        let Some(run) = self.runs.get_mut(session_id) else { return; };
        run.queue_paused = true;
        let Some(index) = run.queue.iter().position(|item| item.id == queue_id) else { return; };
        let Some(item) = run.queue.remove(index) else { return; };
        run.uncertain_steer.remove(&queue_id);
        self.queue_editor = None;
        if self.active_sending() { self.stop_active_run(cx); }
        if let Err(error) = self.start_session_turn(session_id, item.clone(), cx) {
            if let Some(run) = self.runs.get_mut(session_id) { run.queue.push_front(item); run.queue_paused = true; }
            self.status = error.into();
        } else if let Some(run) = self.runs.get_mut(session_id) {
            run.queue_paused = false;
        }
        cx.notify();
    }

    fn resume_session_queue(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if let Some(run) = self.runs.get_mut(session_id) { run.queue_paused = false; run.uncertain_steer.clear(); }
        self.flush_session_queue(session_id, cx);
        cx.notify();
    }

    fn apply_session_stream(&mut self, id: &str, role: Role, text: String) {
        if self.active_id.as_deref() == Some(id) {
            self.append_stream(role, text);
        } else if let Some(run) = self.runs.get_mut(id) {
            Self::append_stream_line(run.lines.get_or_insert_with(Vec::new), role, text);
        }
    }

    fn apply_live(&mut self, event: LiveEvent, cx: &mut Context<Self>) {
        match event {
            LiveEvent::Note(text) => self.status = text.into(),
            LiveEvent::Usage(_) | LiveEvent::Commands(_) | LiveEvent::Models { .. } | LiveEvent::SessionConnected(_)
            | LiveEvent::Codebase(_) | LiveEvent::Compacting(_) | LiveEvent::ContextWindow { .. } | LiveEvent::PromptDispatch => {},
            LiveEvent::Ready(agent) => agent.shutdown(),
            LiveEvent::Assistant(text) => self.append_stream(Role::Assistant, text),
            LiveEvent::Thought(text) => self.append_stream(Role::Thought, text),
            LiveEvent::Media(media) => Self::append_media_line(&mut self.lines, media),
            LiveEvent::ToolContent { id, content } => Self::apply_tool_content(&mut self.lines, &id, content),
            LiveEvent::Tool { id, title, kind, input, output, status } => self.upsert_tool(id, title, kind, input, output, status),
            LiveEvent::TurnFinished => {
                self.status = Notice::Key("run.done");
                self.refresh_work();
            }
            LiveEvent::TurnStopped => self.status = Notice::Key("run.stopped"),
            LiveEvent::Failed(text) => {
                self.creating_session = false;
                self.pending_branch = None;
                if self.pending_project.take().is_some() {
                    self.finish_project_picker(Some(text.clone()));
                }
                self.status = text.into();
            }
            LiveEvent::SessionMade { session, agent, events } => {
                self.creating_session = false;
                let id = session.id.clone();
                self.sessions.retain(|row| row.id != id);
                self.sessions.insert(0, session);
                let mut run = SessionRun::with_events(events);
                run.agent = Some(agent);
                run.lines = Some(Vec::new());
                run.show_created_notice = true;
                run.status = Notice::Key("run.created");
                self.runs.insert(id.clone(), run);
                if self.pending_project.is_some() { self.finish_project_picker(None); }
                self.open_session(&id, cx);
                self.finish_project_session(&id, cx);
                self.finish_branch(&id, cx);
                self.composer_focus_pending = true;
            }
            LiveEvent::DirPicked(path) => {
                let target = self.dir_target.take();
                if path.is_empty() {
                    self.status = Notice::Key("run.noDir");
                    return;
                }
                let Some(target) = target else {
                    self.status = Notice::Key("run.projectMissing");
                    return;
                };
                let mut projects = self.settings.projects.clone();
                let mut links = self.settings.session_projects.clone();
                match projects::attach_directory(&mut projects, &mut links, &target.key, &path, &target.name, &target.session_ids)
                {
                    Ok(id) => {
                        if self.remember_project(&mut projects, &links, &id).is_ok() { self.status = Notice::Key("run.dirAdded"); }
                    }
                    Err(err) => self.status = Notice::Fields("run.dirError", vec![("error", err.to_string())]),
                }
            }
            LiveEvent::Permission { .. } => {}
            LiveEvent::InterjectResult { .. } => {}
            LiveEvent::BackgroundActivity { .. } | LiveEvent::BackgroundFailed(_) => {}
            LiveEvent::Plan(_) | LiveEvent::Goal(_) | LiveEvent::Subagent(_) | LiveEvent::ChildStream { .. } => {}
            LiveEvent::FilesPicked { session_id, paths } => {
                if self.active_id.as_deref() == Some(session_id.as_str()) {
                    self.attach_paths(paths, cx);
                } else {
                    for path in paths {
                        let target = if pending_image_file(&path) {
                            self.draft_images.entry(session_id.clone()).or_default()
                        } else if path.is_file() {
                            self.draft_files.entry(session_id.clone()).or_default()
                        } else { continue; };
                        if !target.contains(&path) { target.push(path); }
                    }
                }
            }
        }
    }

    fn evict_idle_agents(&mut self) {
        const MAX_AGENTS: usize = 6;
        while self.runs.values().filter(|run| run.agent.is_some()).count() > MAX_AGENTS {
            let victim = self.runs.iter_mut().filter(|(id, run)| {
                self.active_id.as_deref() != Some(id.as_str()) && run.agent.is_some() && !run.sending() && !run.opening_agent && !run.call_reserved
            }).min_by_key(|(_, run)| run.last_agent_use);
            let Some((_, run)) = victim else { break; };
            run.cancel_runtime();
        }
    }

    fn append_stream(&mut self, role: Role, text: String) {
        Self::append_stream_line(&mut self.lines, role, text);
    }

    fn live_tool_revision(&self, range: std::ops::Range<usize>) -> usize {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.open_groups.get(&range.start).hash(&mut hasher);
        for index in range {
            let line = &self.lines[index];
            if line.role != Role::Tool { continue; }
            line.tool_status.hash(&mut hasher);
            if self.open_tools.contains(&ToolCardKey::Message(index)) {
                index.hash(&mut hasher);
                line.tool_input.len().hash(&mut hasher);
                line.tool_output.len().hash(&mut hasher);
            }
        }
        hasher.finish() as usize
    }

    fn append_stream_line(lines: &mut Vec<ChatLine>, role: Role, text: String) {
        let continue_last = lines.last().is_some_and(|line| line.role == role);
        if continue_last {
            if let Some(line) = lines.last_mut() {
                line.body.push_str(&text);
            }
        } else {
            lines.push(ChatLine {
                source_offset: None,
                usage: None,
                role,
                interjection: false,
                created_at: chrono::Utc::now().to_rfc3339(),
                body: text,
                images: Vec::new(),
                inline_images: Vec::new(),
                files: Vec::new(),
                edit: None,
                tool_kind: String::new(),
                tool_input: String::new(),
                tool_output: String::new(), tool_content: serde_json::Value::Null,
                tool_id: String::new(),
                tool_status: String::new(),
            });
        }
    }

    fn append_media_line(lines: &mut Vec<ChatLine>, media: crate::media::Media) {
        if !lines.last().is_some_and(|line| line.role == Role::Assistant) {
            Self::append_stream_line(lines, Role::Assistant, String::new());
        }
        let Some(line) = lines.last_mut() else { return; };
        history::merge_media(line, media);
    }

    fn upsert_tool(&mut self, id: String, title: String, kind: String, input: String, output: String, status: String) {
        Self::upsert_tool_line(&mut self.lines, id, title, kind, input, output, status);
    }

    fn upsert_tool_line(lines: &mut Vec<ChatLine>, id: String, title: String, kind: String, input: String, output: String, status: String) {
        if let Some(line) = lines.iter_mut().rev().find(|line| line.role == Role::Tool && line.tool_id == id) {
            if !title.is_empty() {
                line.body = title;
            }
            if !kind.is_empty() {
                line.tool_kind = kind;
            }
            if !input.is_empty() {
                line.tool_input = input;
            }
            if !output.is_empty() {
                line.tool_output = output;
            }
            if !status.is_empty() && (!tools::is_terminal_tool_status(&line.tool_status) || tools::is_terminal_tool_status(&status)) {
                line.tool_status = status;
            }
            line.edit = history::file_edit_from_call(if line.tool_kind.is_empty() { &line.body } else { &line.tool_kind },
                &serde_json::json!({"id":line.tool_id, "input":line.tool_input, "status":line.tool_status, "content":line.tool_content}));
            return;
        }
        let edit = history::file_edit_from_call(if kind.is_empty() { &title } else { &kind }, &serde_json::json!({"id":id, "input":input, "status":status}));
        lines.push(ChatLine {
            interjection: false,
            source_offset: None,
            usage: None,
            role: Role::Tool,
            created_at: chrono::Utc::now().to_rfc3339(),
            body: if title.is_empty() { "工具".into() } else { title },
            images: Vec::new(),
            inline_images: Vec::new(),
            files: Vec::new(),
            edit,
            tool_kind: kind,
            tool_input: input,
            tool_output: output, tool_content: serde_json::Value::Null,
            tool_id: id,
            tool_status: if status.is_empty() { "running".into() } else { status },
        });
    }

    fn apply_tool_content(lines: &mut [ChatLine], id: &str, content: serde_json::Value) {
        let Some(line) = lines.iter_mut().rev().find(|line| line.role == Role::Tool && line.tool_id == id) else { return; };
        line.tool_content = content;
        line.edit = history::file_edit_from_call(if line.tool_kind.is_empty() { &line.body } else { &line.tool_kind },
            &serde_json::json!({"id":line.tool_id, "input":line.tool_input, "status":line.tool_status, "content":line.tool_content}));
    }

    fn settle_tool_lines(lines: &mut [ChatLine], status: &str) {
        for line in lines.iter_mut().filter(|line| line.role == Role::Tool) {
            if !tools::is_terminal_tool_status(&line.tool_status) {
                line.tool_status = status.to_string();
                line.edit = history::file_edit_from_call(if line.tool_kind.is_empty() { &line.body } else { &line.tool_kind },
                    &serde_json::json!({"id":line.tool_id, "input":line.tool_input, "status":line.tool_status, "content":line.tool_content}));
            }
        }
    }

    fn remember_project(&mut self, projects: &mut Vec<projects::Project>, links: &HashMap<String, String>, id: &str) -> Result<(), String> {
        let mut order = self.settings.project_order.clone();
        if !order.iter().any(|item| item == id) {
            order.insert(0, id.to_string());
        }
        self.persist_projects(projects.clone(), links.clone(), order)
    }

    fn persist_projects(&mut self, projects: Vec<projects::Project>, links: HashMap<String, String>, order: Vec<String>) -> Result<(), String> {
        match desktop::save_project_records(&projects, &links, &order) {
            Ok(()) => {
                self.settings.projects = projects;
                self.settings.session_projects = links;
                self.settings.project_order = order;
                Ok(())
            }
            Err(err) => { self.status = Notice::Fields("run.projectError", vec![("error", err.to_string())]); Err(err) }
        }
    }

    fn sessions_for_key(&self, key: &str) -> Vec<String> {
        self.sessions
            .iter()
            .filter(|session| {
                projects::sidebar_project_key(session, &self.settings.projects, &self.settings.session_projects) == key
            })
            .map(|session| session.id.clone())
            .collect()
    }

    fn stash_draft(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_id.clone() else {
            return;
        };
        let text = self.composer.read(cx).shared_text();
        if self.drafts.get(&id) != Some(&text) {
            self.drafts.insert(id.clone(), text);
            self.dirty_drafts.insert(id.clone(), std::time::Instant::now());
        }
        self.flush_drafts(true);
        self.draft_images.insert(id.clone(), std::mem::take(&mut self.pending_images));
        self.draft_files.insert(id, std::mem::take(&mut self.pending_files));
    }

    fn flush_drafts(&mut self, force: bool) {
        let ready: Vec<_> = self.dirty_drafts.iter().filter(|(_, at)| force || at.elapsed() >= std::time::Duration::from_millis(750))
            .map(|(id, _)| id.clone()).collect();
        for id in ready {
            let Some(dir) = self.sessions.iter().find(|session| session.id == id).map(|session| session.dir.clone()) else { continue; };
            let Some(draft) = self.drafts.get(&id) else { continue; };
            match desktop::save_session_draft(&dir, draft) {
                Ok(()) => { self.dirty_drafts.remove(&id); }
                Err(error) => {
                    self.status = Notice::Fields("run.draftError", vec![("error", error.to_string())]);
                    self.dirty_drafts.insert(id, std::time::Instant::now());
                }
            }
        }
    }

    fn persist_navigation(&mut self) {
        if let Err(error) = desktop::save_navigation(&self.display_settings_path, self.active_id.as_deref(), &self.open_tabs) {
            self.status = Notice::Fields("run.sessionError", vec![("error", error.to_string())]);
        }
    }

    fn open_session(&mut self, id: &str, cx: &mut Context<Self>) {
        self.text_selection.borrow_mut().clear();
        self.history_generation = self.history_generation.wrapping_add(1);
        if let Some(run) = self.runs.get_mut(id) {
            run.last_agent_use = std::time::Instant::now();
            run.completed = false;
        }
        if self.active_id.as_deref() != Some(id) {
            self.docks.clear(); self.file_sheet = None; self.lightbox = None; self.pop = None;
            self.choice_open = None;
            self.hooks_generation = self.hooks_generation.wrapping_add(1);
            self.hooks_loaded = false;
            self.hooks_loading = false;
            self.plugin_loaded = false;
            self.mcp_loaded = false;
            self.stash_draft(cx);
            self.stash_active_run();
            self.save_queue_editor(cx);
            self.active_id = Some(id.to_string());
            self.history_page = 1;
            if !self.open_tabs.iter().any(|tab| tab == id) {
                self.open_tabs.push(id.to_string());
            }
            let dir = self
                .sessions
                .iter()
                .find(|session| session.id == id)
                .map(|session| session.dir.clone());
            let cached = self.runs.get_mut(id).and_then(|run| {
                run.cached_history_bytes = 0;
                run.lines.take().map(|lines| (lines, run.history_truncated, run.history_page))
            });
            if let Some((lines, truncated, page)) = cached {
                self.lines = lines;
                self.history_truncated = truncated;
                self.history_page = page;
            } else if let Some(dir) = dir.filter(|_| !self.history_opening()) {
                self.lines.clear();
                self.history_truncated = false;
                self.start_open_history(id.to_string(), dir, cx);
            } else {
                self.lines.clear();
                self.history_truncated = false;
            }
            self.status = self.runs.get(id).map(|run| run.status.clone()).unwrap_or_default();
            self.pending_images = self.draft_images.remove(id).unwrap_or_default();
            self.pending_files = self.draft_files.remove(id).unwrap_or_default();
            let draft = self.drafts.get(id).cloned().or_else(|| self.sessions.iter().find(|session| session.id == id)
                .and_then(|session| desktop::load_session_draft(&session.dir)).map(SharedString::from)).unwrap_or_default();
            self.drafts.insert(id.to_string(), draft.clone());
            self.composer
                .update(cx, |input, cx| input.set_text(draft, cx));
            self.thread_follow_bottom = true;
            self.thread_scroll.scroll_to_bottom();
            self.open_tools.clear();
            self.pasted_transcripts.borrow_mut().clear();
            self.thought_expansion.clear();
            self.open_groups.clear();
            self.parsed.borrow_mut().clear();
            self.thread_layout.get_mut().reset();
        }
        self.history_loading = None; self.pending_history_scroll = None;
        if let Some(index) = self.open_tabs.iter().position(|tab| tab == id) { self.tab_scroll.scroll_to_item(index); }
        if !self.history_opening() { self.refresh_question_index(); }
        self.refresh_session_speed(id);
        self.pending_delete = None;
        self.refresh_work();
        self.page = Page::Chat;
        self.menu = None;
        if !self.history_opening() { self.load_context_usage(); }
        self.persist_navigation();
        self.connect_open_session(id);
        self.evict_background_history(BACKGROUND_HISTORY_BUDGET);
        cx.notify();
    }

    fn connect_open_session(&mut self, id: &str) {
        if self.cli.path.is_empty() || self.environment.installing || self.rewinding_sessions.contains(id) { return; }
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else { return; };
        let project_roots = session_project_roots(Path::new(&session.cwd), projects::project_for_session(
            session, &self.settings.projects, &self.settings.session_projects).map(|project| project.dirs.as_slice()).unwrap_or_default());
        let run = self.runs.entry(id.to_string()).or_insert_with(SessionRun::new);
        if run.agent.is_some() || run.opening_agent || run.sending() || run.call_reserved { return; }
        let (id, cwd, cli) = (id.to_string(), PathBuf::from(&session.cwd), PathBuf::from(&self.cli.path));
        if cwd.as_os_str().is_empty() { return; }
        let access = acp::AccessMode::from_settings(&self.settings.access_mode, self.cli_config.yolo);
        let proxy = self.settings.active_proxy();
        run.opening_agent = true;
        let context_cap = session.context_cap;
        let wake = self.pump.clone();
        run.spawn_turn(move |tx, cancelled| acp::connect_session(&cli, &cwd, &id, context_cap, access, &project_roots,
            proxy.as_deref(), acp::LiveSender::new(tx, wake), cancelled));
    }

    fn close_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open_tabs.iter().any(|tab| tab == id) { return; }
        if self.queue_editor.as_ref().is_some_and(|editor| editor.session_id == id) { self.save_queue_editor(cx); }
        if self.runs.get(id).is_some_and(|run| run.sending()) {
            self.stop_session_run(id, cx);
        } else if let Some(run) = self.runs.get_mut(id) {
            run.cancel_runtime();
            run.pending_turn = None;
        }
        self.close_tabs(&[id.to_string()], cx);
    }

    fn tab_close_targets(&self, id: &str, action: &str) -> Vec<String> {
        let Some(clicked) = self.open_tabs.iter().position(|tab| tab == id) else { return Vec::new(); };
        let project_key = |tab: &str| {
            let session = self.sessions.iter().find(|session| session.id == tab)?;
            projects::project_for_session(session, &self.settings.projects, &self.settings.session_projects)
                .filter(|project| !project.id.is_empty())
                .map(|project| (true, project.id.clone()))
                .or_else(|| {
                    let dir = projects::dir_key(&session.cwd);
                    (!dir.is_empty()).then_some((false, dir))
                })
        };
        let project = (action == "tab-close-project").then(|| project_key(id)).flatten();
        self.open_tabs.iter().enumerate().filter(|(index, tab)| match action {
            "tab-close-current" => *index == clicked,
            "tab-close-others" => *index != clicked,
            "tab-close-left" => *index < clicked,
            "tab-close-right" => *index > clicked,
            "tab-close-project" => project.is_some() && project_key(tab) == project,
            "tab-close-all" => true,
            _ => false,
        }).map(|(_, tab)| tab.clone()).collect()
    }

    fn close_tabs(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if ids.is_empty() { return; }
        if self.queue_editor.as_ref().is_some_and(|editor| ids.contains(&editor.session_id)) {
            self.save_queue_editor(cx);
        }
        for id in ids {
            if let Some(run) = self.runs.get_mut(id) { run.show_created_notice = false; }
        }
        self.open_tabs.retain(|tab| !ids.contains(tab));
        if self.active_id.as_ref().is_some_and(|id| ids.contains(id)) {
            let next = self.open_tabs.first().cloned();
            if let Some(next) = next {
                self.open_session(&next, cx);
                return;
            }
            self.stash_draft(cx);
            self.stash_active_run();
            self.active_id = None;
            self.docks.clear();
            self.lines.clear();
        }
        self.persist_navigation();
        cx.notify();
    }

    fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.open_tabs.is_empty() { return; }
        let current = self.active_id.as_ref().and_then(|id| self.open_tabs.iter().position(|tab| tab == id)).unwrap_or(0);
        let next = (current as isize + step).rem_euclid(self.open_tabs.len() as isize) as usize;
        let id = self.open_tabs[next].clone();
        self.open_session(&id, cx);
    }

    fn restore_session_list(&mut self, sessions: Vec<SessionRow>, active_id: Option<String>, open_tabs: Vec<String>, draft: Option<String>, cx: &mut Context<Self>) {
        self.sessions_loading = false;
        // Do not replace a session the user opened while startup was in progress.
        if self.sessions.is_empty() && self.active_id.is_none() {
            self.sessions = sessions;
            self.restore_runtime();
            self.active_id = active_id;
            if let Some(id) = self.active_id.clone() { self.refresh_session_speed(&id); }
            self.restore_active_attachments();
            self.open_tabs = open_tabs;
            if let Some(session) = self.active() {
                self.start_open_history(session.id.clone(), session.dir.clone(), cx);
            }
            if let (Some(id), Some(draft)) = (self.active_id.clone(), draft) {
                if self.composer.read(cx).text().is_empty() {
                    let draft = SharedString::from(draft);
                    self.drafts.insert(id, draft.clone());
                    self.composer.update(cx, |input, cx| input.set_text(draft, cx));
                } else {
                    self.drafts.insert(id.clone(), self.composer.read(cx).shared_text());
                    self.dirty_drafts.insert(id, std::time::Instant::now());
                }
            }
            if self.tray.as_ref().is_some_and(crate::tray::Tray::available) { self.status = Notice::default(); }
            self.thread_scroll.scroll_to_bottom();
            if !self.query.trim().is_empty() { self.begin_search(); }
        } else {
            self.sessions = sessions::merge_refresh(&self.sessions, &[], sessions);
            self.restore_runtime();
            self.restore_active_attachments();
        }
        cx.notify();
    }

    fn start_open_history(&mut self, id: String, dir: PathBuf, cx: &mut Context<Self>) {
        let generation = self.history_generation;
        let run = self.runs.entry(id.clone()).or_insert_with(SessionRun::new);
        if run.opening_history.is_some() { return; }
        run.opening_history = Some(generation);
        let page = run.history_page;
        let parked = run.parked_history.take();
        if parked.is_some() { run.history_events = Some(Vec::new()); }
        let truncated = run.history_truncated;
        let load = cx.background_spawn(async move {
            let history = parked.and_then(|snapshot| snapshot.unpack()).map(|lines| history::HistoryView { lines, truncated })
                .unwrap_or_else(|| history::load_history_page(&dir, page));
            let bytes = history::resident_bytes(&history.lines);
            (history, bytes, work::WorkState::load(&dir))
        });
        cx.spawn(async move |this, cx| {
            let (history, bytes, work) = load.await;
            let _ = this.update(cx, |shell, cx| {
                let Some(run) = shell.runs.get_mut(&id) else { return; };
                if run.opening_history != Some(generation) { return; }
                run.opening_history = None;
                let events = run.history_events.take().unwrap_or_default();
                run.work.get_or_insert(work);
                run.history_page = page;
                run.history_truncated = history.truncated;
                if shell.active_id.as_deref() == Some(&id) {
                    shell.lines = history.lines;
                    shell.thread_layout.get_mut().reset();
                    shell.history_page = page;
                    shell.history_truncated = history.truncated;
                    shell.load_context_usage();
                    shell.refresh_work();
                    shell.refresh_question_index();
                    shell.thread_scroll.scroll_to_bottom();
                } else {
                    run.cached_history_bytes = bytes;
                    run.lines = Some(history.lines);
                }
                for event in events { shell.apply_session_live(&id, event, cx); }
                shell.flush_session_queue(&id, cx);
                shell.maybe_auto_compact(&id, cx);
                cx.notify();
            });
        }).detach();
    }

    fn history_opening(&self) -> bool {
        self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| run.opening_history.is_some())
    }

    fn stash_active_run(&mut self) {
        if self.history_opening() { return; }
        let Some(id) = self.active_id.as_ref() else { return; };
        if let Some(run) = self.runs.get_mut(id) {
            run.lines = Some(std::mem::take(&mut self.lines));
            run.cached_history_bytes = history::resident_bytes(run.lines.as_deref().unwrap_or_default());
            run.history_truncated = self.history_truncated;
            run.history_page = self.history_page;
        }
    }

    fn evict_background_history(&mut self, budget: usize) {
        let bytes = self.runs.values().map(|run| run.cached_history_bytes).sum::<usize>();
        if bytes <= budget && !self.runs.values().any(|run| run.lines.is_some() && run.history_touched
            && !run.sending() && (run.cached_history_bytes == 0 || run.cached_history_bytes >= LARGE_LIVE_HISTORY)) {
            return;
        }
        let mut candidates: Vec<_> = self.runs.iter().filter(|(id, run)| {
            self.active_id.as_deref() != Some(id) && run.lines.is_some()
                && !run.sending() && run.worker.as_ref().is_none_or(|worker| worker.is_finished())
                && run.opening_history.is_none() && !run.opening_agent && !run.call_reserved
                && run.queue.is_empty() && run.steer_pending.is_none() && run.permissions.is_empty()
                && !self.rewinding_sessions.contains(*id) && !self.session_call_pending(id)
        }).map(|(id, run)| (id.clone(), run.last_agent_use)).collect();
        for (id, _) in &candidates {
            let run = self.runs.get_mut(id).unwrap();
            if run.cached_history_bytes == 0 && run.history_touched {
                run.cached_history_bytes = history::resident_bytes(run.lines.as_deref().unwrap_or_default());
            }
        }
        let mut bytes = self.runs.values().map(|run| run.cached_history_bytes).sum::<usize>();
        candidates.sort_by_key(|(_, accessed)| *accessed);
        for (id, _) in candidates {
            let Some(session) = self.sessions.iter().find(|session| session.id == id) else { continue; };
            let run = self.runs.get_mut(&id).unwrap();
            let snapshot_bytes = run.cached_history_bytes;
            if snapshot_bytes == 0 || (bytes <= budget && !(run.history_touched && snapshot_bytes >= LARGE_LIVE_HISTORY)) { continue; }
            let lines = run.lines.take().unwrap_or_default();
            if !run.history_touched && run.agent.is_none() && history::cached_history_on_disk(&session.dir, &lines) {
                run.history_page = run.history_page.max(history::pages_for_cached_turns(&lines));
            } else if snapshot_bytes >= LARGE_LIVE_HISTORY || (bytes > budget && run.history_touched) {
                run.parked_history = Some(history::HistorySnapshot::pack(lines, snapshot_bytes));
            } else {
                run.lines = Some(lines);
                continue;
            }
            run.cached_history_bytes = 0;
            bytes -= snapshot_bytes;
        }
    }

    fn load_earlier_history(&mut self, cx: &mut Context<Self>) {
        self.request_history(history_navigation::HistoryDestination::PreservePosition, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_generation = self.reload_generation.wrapping_add(1);
        let generation = self.reload_generation;
        let history_generation = self.history_generation;
        self.sessions_loading = true;
        let baseline = self.sessions.clone();
        let active_id = self.active_id.clone();
        let dir = self.active().filter(|_| !self.active_sending()).map(|session| session.dir.clone());
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            let sessions = sessions::list_sessions();
            let history = dir.as_deref().map(history::load_history);
            let work = dir.as_deref().map(|dir| loaded_work(Some(dir)));
            let _ = tx.send(StartupEvent::Reloaded { generation, history_generation, baseline, sessions, active_id, history, work });
        });
        self.refresh_cli();
        cx.notify();
    }

    fn refresh_cli(&mut self) {
        if self.cli_loading { return; }
        self.cli_loading = true;
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || { let _ = tx.send(StartupEvent::Cli(cli::probe(), cli::read_profile())); });
    }

    fn refresh_usage(&mut self) {
        if self.usage_loading { self.usage_refresh_pending = true; return; }
        self.usage_loading = true;
        self.usage_next_refresh = std::time::Instant::now() + std::time::Duration::from_secs(30 * 60);
        let agent = self.runs.values().find_map(|run| run.agent.clone());
        let live = self.live_totals.clone();
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            let billing = agent.and_then(|agent| agent.billing().ok()).and_then(|value| usage::parse_billing_payload(&value));
            let log = usage::read_log_tail(&crate::paths::grok_home().join("logs").join("unified.jsonl"), 12_000_000);
            let speed = usage::speed_stats_from_log(&log, 0);
            let result = desktop::refresh_usage_cache(&log, billing, &live);
            let _ = tx.send(StartupEvent::Usage { result, speed });
        });
    }

    fn refresh_session_speed(&mut self, id: &str) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else { return; };
        let path = session.dir.join("updates.jsonl");
        let run = self.runs.entry(id.into()).or_insert_with(SessionRun::new);
        run.speed_generation = run.speed_generation.wrapping_add(1);
        let generation = run.speed_generation;
        let (id, tx) = (id.to_string(), self.startup_tx.clone());
        std::thread::spawn(move || {
            let speed = usage::session_speed_from_updates(&usage::read_log_tail(&path, 24_000_000));
            let _ = tx.send(StartupEvent::SessionSpeed { id, generation, speed });
        });
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.pop = None;
        self.choice_open = None;
        if page == Page::Memory { self.refresh_memory(); }
        if page == Page::Skills { self.refresh_skills(); }
        if page == Page::Plugins && !self.cli_loading { self.load_plugins(false); }
        if page == Page::Settings {
            if self.page == Page::Settings {
                if let Err(error) = self.persist_nickname(cx) { self.settings_message = Err(error); cx.notify(); return; }
            }
            self.refresh_usage();
            match crate::cli_config::summary() {
                Ok(config) => { self.cli_config = config; self.settings_message = Ok(Notice::default()); }
                Err(error) => self.settings_message = Err(error),
            }
            self.settings_form = SettingsForm::new(&self.settings, &self.cli_config);
            if self.settings_form.model.is_empty() {
                self.settings_form.model = self.models.first().map(|model| model.id.clone())
                    .or_else(|| self.active().map(|session| session.model.clone())).unwrap_or_default();
            }
            self.choice_open = None;
            self.refresh_models();
            let fresh = DesktopSettings::load();
            if fresh.usage.is_some() {
                self.settings.usage = fresh.usage;
            }
            self.settings.profile_avatar = fresh.profile_avatar;
            self.settings.nickname = fresh.nickname.clone();
            let nick = fresh.nickname;
            self.nickname_input.update(cx, |input, cx| input.set_text(nick, cx));
            self.select_settings_panel(self.settings_panel, cx);
        }
        self.page = page;
        cx.notify();
    }

    fn load_hooks(&mut self) {
        self.hooks_generation = self.hooks_generation.wrapping_add(1);
        let generation = self.hooks_generation;
        let cwd = self.active().map(|session| PathBuf::from(&session.cwd));
        let tx = self.startup_tx.clone();
        self.hooks_loading = true;
        std::thread::spawn(move || {
            let hooks = crate::hooks::list(cwd.as_deref());
            let _ = tx.send(StartupEvent::Hooks { generation, hooks });
        });
    }

    fn start_integration(&mut self, operation: IntegrationOperation, args: Vec<String>, timeout: u64) {
        let plugin = matches!(operation, IntegrationOperation::Plugins | IntegrationOperation::Marketplace | IntegrationOperation::PluginAction | IntegrationOperation::PluginDetails);
        if (plugin && self.plugin_busy) || (!plugin && self.mcp_busy) { return; }
        if self.cli.path.is_empty() {
            let message = if self.cli_loading { "正在检查 Grok CLI…" } else { "未检测到 Grok CLI" }.to_string();
            if plugin { self.plugin_message = message; } else { self.mcp_message = message; }
            return;
        }
        if plugin { self.plugin_busy = true; self.plugin_message = match operation {
            IntegrationOperation::Marketplace => "拉取市场…", IntegrationOperation::Plugins => "加载中…", _ => "正在连接 CLI…",
        }.into(); }
        else {
            self.mcp_busy = true;
            if !matches!(operation, IntegrationOperation::McpDoctor) { self.mcp_message = if self.zh() { "加载中…" } else { "Loading…" }.into(); }
        }
        let cli = PathBuf::from(&self.cli.path);
        let cwd = self.integration_cwd();
        let proxy = self.settings.active_proxy();
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            let result = integrations::run(&cli, &cwd, &args, proxy.as_deref(), std::time::Duration::from_secs(timeout));
            let _ = tx.send(StartupEvent::Integration { operation, cwd, result });
        });
    }

    fn integration_cwd(&self) -> PathBuf {
        self.active().map(|session| PathBuf::from(&session.cwd)).filter(|cwd| cwd.is_dir())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }

    fn load_plugins(&mut self, marketplace: bool) {
        self.plugin_refresh_pending[usize::from(marketplace)] = self.plugin_busy;
        if self.plugin_busy { return; }
        let mut args: Vec<String> = ["plugin", "list", "--json"].into_iter().map(str::to_string).collect();
        if marketplace { args.push("--available".into()); }
        self.start_integration(if marketplace { IntegrationOperation::Marketplace } else { IntegrationOperation::Plugins }, args, if marketplace { 180 } else { 30 });
    }

    fn refresh_plugins(&mut self, include_marketplace: bool) {
        self.load_plugins(false);
        if include_marketplace { self.load_plugins(true); }
    }

    fn load_mcp(&mut self) {
        if self.mcp_busy { self.mcp_refresh_pending = true; return; }
        self.start_integration(IntegrationOperation::Mcp, ["mcp", "list"].into_iter().map(str::to_string).collect(), 30);
    }

    fn finish_integration(&mut self, operation: IntegrationOperation, cwd: &Path, result: Result<String, String>, cx: &mut Context<Self>) {
        let plugin = matches!(operation, IntegrationOperation::Plugins | IntegrationOperation::Marketplace | IntegrationOperation::PluginAction | IntegrationOperation::PluginDetails);
        if plugin { self.plugin_busy = false; } else { self.mcp_busy = false; }
        let is_listing = matches!(operation, IntegrationOperation::Plugins | IntegrationOperation::Marketplace | IntegrationOperation::Mcp);
        if is_listing && self.integration_cwd() != cwd {
            if plugin {
                self.plugin_refresh_pending = [false; 2];
                if self.page == Page::Plugins { self.refresh_plugins(self.plugin_market); }
                if self.page == Page::Settings && self.settings_panel == SettingsPanel::Plugins { self.load_plugins(false); }
            } else {
                self.mcp_refresh_pending = false;
                if self.page == Page::Settings && self.settings_panel == SettingsPanel::Mcp { self.load_mcp(); }
            }
            return;
        }
        match (operation, result) {
            (IntegrationOperation::Plugins, Ok(output)) => match integrations::plugins(&output) {
                Ok(items) => { self.plugins = items; self.plugin_loaded = true; self.plugin_message.clear(); }
                Err(error) => self.plugin_message = error,
            },
            (IntegrationOperation::Marketplace, Ok(output)) => match integrations::plugins(&output) {
                Ok(items) => { self.marketplace = items; self.plugin_message.clear(); }
                Err(error) => self.plugin_message = error,
            },
            (IntegrationOperation::Mcp, Ok(output)) => match integrations::mcp_servers(&output) {
                Ok(items) => { self.mcp_message = if items.is_empty() { output } else { String::new() }; self.mcp_servers = items; self.mcp_loaded = true; }
                Err(error) => self.mcp_message = error,
            },
            (IntegrationOperation::PluginAction, Ok(output)) => {
                self.plugin_message = output; self.plugin_confirm = None;
                if let Some((spec, Some(input))) = self.plugin_install_pending.take() {
                    if input.read(cx).text().trim() == spec {
                        input.update(cx, |input, cx| input.set_text("", cx));
                    }
                }
                self.refresh_plugins(self.plugin_market);
            }
            (IntegrationOperation::McpAction, Ok(_)) => {
                if let Some((name, command)) = self.mcp_add_pending.take() {
                    if self.mcp_name.read(cx).text().trim() == name { self.mcp_name.update(cx, |input, cx| input.set_text("", cx)); }
                    if self.mcp_command.read(cx).text().trim() == command { self.mcp_command.update(cx, |input, cx| input.set_text("", cx)); }
                }
                self.mcp_refresh_pending = false; self.load_mcp();
            }
            (IntegrationOperation::PluginDetails, Ok(output)) => self.plugin_message = output,
            (IntegrationOperation::McpDoctor, Ok(output)) => {
                self.mcp_message.clear(); self.mcp_doctor_output = Some(if output.is_empty() { "完成".into() } else { output });
            }
            (IntegrationOperation::McpDoctor, Err(error)) => { self.mcp_message.clear(); self.mcp_doctor_output = Some(error); }
            (_, Err(error)) => if plugin { self.plugin_message = error; self.plugin_install_pending = None; } else { self.mcp_message = error; self.mcp_add_pending = None; },
        }
        if !plugin && !self.mcp_busy && self.mcp_refresh_pending {
            self.mcp_refresh_pending = false; self.load_mcp();
        }
        if plugin && !self.plugin_busy {
            if let Some(index) = self.plugin_refresh_pending.iter().position(|pending| *pending) {
                self.load_plugins(index == 1);
            }
        }
    }

    fn plugin_command(&mut self, action: &str, name: String, cx: &mut Context<Self>) {
        if self.plugin_busy { return; }
        let name = name.trim().to_string();
        if name.is_empty() || name.starts_with('-') { self.plugin_message = "请输入有效的插件名称或来源".into(); cx.notify(); return; }
        if action == "uninstall" {
            self.open_dialog(DialogAction::UninstallPlugin(name), cx); return;
        }
        self.execute_plugin_command(action, name, cx);
    }

    fn execute_plugin_command(&mut self, action: &str, name: String, cx: &mut Context<Self>) {
        if self.plugin_busy { return; }
        let installing = (action == "install").then(|| name.clone());
        let mut args = vec!["plugin".into(), action.to_string(), name];
        if action == "install" { args.push("--trust".into()); }
        if action == "uninstall" { args.push("--confirm".into()); }
        let operation = if action == "details" { IntegrationOperation::PluginDetails } else { IntegrationOperation::PluginAction };
        self.start_integration(operation, args, if action == "install" { 300 } else { 120 });
        if self.plugin_busy {
            self.plugin_install_pending = installing.map(|name| (name, None));
        }
        cx.notify();
    }

    fn remove_mcp(&mut self, name: String, cx: &mut Context<Self>) {
        if self.mcp_busy { return; }
        self.start_integration(IntegrationOperation::McpAction, vec!["mcp".into(), "remove".into(), name], 120);
        cx.notify();
    }

    fn add_mcp(&mut self, cx: &mut Context<Self>) {
        if self.mcp_busy { return; }
        let name = self.mcp_name.read(cx).text().trim().to_string();
        let command = self.mcp_command.read(cx).text().trim().to_string();
        if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
            self.mcp_message = "填写名称和命令".into(); cx.notify(); return;
        }
        let parts = match integrations::mcp_command_parts(&command) {
            Ok(parts) => parts,
            Err(error) => { self.mcp_message = error; cx.notify(); return; }
        };
        self.mcp_add_pending = Some((name.clone(), command));
        let mut args = vec!["mcp".into(), "add".into(), name];
        args.extend(parts);
        self.start_integration(IntegrationOperation::McpAction, args, 120);
        cx.notify();
    }

    fn edit_memory(&mut self, index: Option<usize>, kind: &str, cx: &mut Context<Self>) {
        let note = index.and_then(|index| self.notes.get(index)).cloned();
        let title = cx.new(|cx| TextInput::new("", false, cx));
        let body = cx.new(|cx| TextInput::new("", false, cx).editor().fill_height());
        if let Some(note) = &note {
            title.update(cx, |input, cx| input.set_text(note.title.clone(), cx));
            body.update(cx, |input, cx| input.set_text(note.body.clone(), cx));
        }
        self.note_at = index;
        self.memory_resize = None;
        self.memory_form = Some(MemoryForm {
            id: note.as_ref().map(|note| note.id.clone()),
            kind: note.as_ref().map(|note| note.kind.clone()).unwrap_or_else(|| kind.to_string()),
            category: note.as_ref().map(|note| note.category.clone()).unwrap_or_else(|| "other".into()),
            title, body, updated_at: note.as_ref().map(|note| note.updated_at.clone()).unwrap_or_default(),
            body_height: 200.,
        });
        cx.notify();
    }

    fn refresh_memory(&mut self) -> bool {
        self.memory_error.clear();
        match library::memory_enabled() {
            Ok(enabled) => self.memory_enabled = enabled,
            Err(error) => self.memory_error = error,
        }
        match library::load_notes() {
            Ok(notes) => {
                self.notes = notes;
                if let Some(id) = self.memory_form.as_ref().and_then(|form| form.id.as_ref()) {
                    self.note_at = self.notes.iter().position(|note| &note.id == id);
                    if self.note_at.is_none() { self.memory_form = None; }
                }
                true
            }
            Err(error) => { self.memory_error = error; false }
        }
    }

    fn save_memory(&mut self, cx: &mut Context<Self>) {
        self.memory_error.clear(); self.memory_message.clear();
        let Some(form) = self.memory_form.as_ref() else { return; };
        let title = form.title.read(cx).text().to_string();
        let body = form.body.read(cx).text().to_string();
        match library::save_note(form.id.as_deref(), &title, &body, &form.kind, &form.category) {
            Ok(id) => {
                if self.refresh_memory() {
                    let index = self.notes.iter().position(|note| note.id == id);
                    self.edit_memory(index, "note", cx);
                    self.memory_message = self.t("page.memory.saved");
                }
            }
            Err(error) => self.memory_error = error,
        }
        cx.notify();
    }

    fn delete_memory(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.memory_form.as_ref().and_then(|form| form.id.clone()) else { return; };
        self.open_dialog(DialogAction::DeleteMemory(id), cx);
    }

    fn edit_skill(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let skill = index.and_then(|index| self.skills.get(index)).cloned();
        let markdown = match skill.as_ref().map(library::read_skill).transpose() {
            Ok(markdown) => markdown.unwrap_or_default(),
            Err(error) => { self.skill_message = format!("读取 Skill 失败：{error}"); cx.notify(); return; }
        };
        let body = cx.new(|cx| TextInput::new("", false, cx).editor().fill_height());
        body.update(cx, |input, cx| input.set_text(markdown, cx));
        self.skill_form = Some(SkillForm { skill, body });
        self.skill_message.clear();
        cx.notify();
    }

    fn save_skill(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.skill_form.as_ref() else { return; };
        let Some(skill) = form.skill.clone() else { return; };
        let markdown = form.body.read(cx).text().to_string();
        match library::write_skill(&skill, &markdown) {
            Ok(()) => {
                let cwd = self.active().map(|session| session.cwd.clone());
                self.skills = library::load_skills(cwd.as_deref().map(Path::new));
                if let Some(updated) = self.skills.iter().find(|item| item.file == skill.file).cloned() {
                    if let Some(form) = &mut self.skill_form { form.skill = Some(updated); }
                }
                self.skill_message = "已保存".into();
            }
            Err(error) => self.skill_message = format!("保存 Skill 失败：{error}"),
        }
        cx.notify();
    }

    fn run_skill(&mut self, name: &str, cx: &mut Context<Self>) {
        self.page = Page::Chat;
        if self.active_id.is_none() {
            self.status = Notice::Key("run.openFirst");
            cx.notify();
            return;
        }
        let draft = self.composer.read(cx).text().to_string();
        let images = std::mem::take(&mut self.pending_images);
        let files = std::mem::take(&mut self.pending_files);
        self.page = Page::Chat;
        self.dispatch_prompt(format!("/{name}"), cx);
        self.pending_images = images;
        self.pending_files = files;
        self.put_composer(draft, cx);
        cx.notify();
    }

    fn run_goal_control(&mut self, action: &str, cx: &mut Context<Self>) {
        if self.active_id.is_none() { return; }
        if self.active_sending() && matches!(action, "pause" | "clear") { self.stop_active_run(cx); }
        let draft = self.composer.read(cx).text().to_string();
        let images = std::mem::take(&mut self.pending_images);
        let files = std::mem::take(&mut self.pending_files);
        self.dispatch_prompt(format!("/goal {action}"), cx);
        self.pending_images = images;
        self.pending_files = files;
        self.put_composer(draft, cx);
        cx.notify();
    }

    fn matched(&self) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
        let query = self.query.trim().to_lowercase();
        let mut matched = Vec::new();
        for (index, session) in self.sessions.iter().enumerate() {
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {}",
                    session.title, session.summary, session.cwd, session.id
                )
                .to_lowercase();
                if !hay.contains(&query) && !self.search_results.contains_key(&session.id) {
                    continue;
                }
            }
            matched.push(index);
        }
        let pinned: HashSet<&str> = self.settings.pinned.iter().map(String::as_str).collect();
        let mut pin_rows = Vec::new();
        let mut rest = Vec::new();
        let mut archived = Vec::new();
        for index in matched {
            let id = self.sessions[index].id.as_str();
            if self.settings.archived.contains(id) {
                archived.push(index);
            } else if pinned.contains(id) {
                pin_rows.push(index);
            } else {
                rest.push(index);
            }
        }
        (pin_rows, rest, archived)
    }

    fn begin_search(&mut self) {
        use std::sync::atomic::Ordering;
        let generation = self.search_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.search_results.clear();
        let query = self.query.trim().to_lowercase();
        self.search_pending = !query.is_empty();
        if query.is_empty() { return; }
        let sessions = self.sessions.iter().take(300).map(|session| (session.id.clone(), session.dir.clone())).collect::<Vec<_>>();
        let cancel = self.search_generation.clone();
        let tx = self.startup_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let mut hits = HashMap::new();
            for (id, dir) in sessions {
                if cancel.load(Ordering::SeqCst) != generation { return; }
                if let Some(snippet) = history::search_history(&dir, &query) { hits.insert(id, snippet); }
            }
            let _ = tx.send(StartupEvent::Search { generation, hits });
        });
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_default_action_target(&self.window_action_focus);
        let scale = window.scale_factor();
        if self.chat_image_session != self.active_id || self.chat_image_scale != scale {
            self.chat_images.update(cx, |cache, cx| cache.clear(window, cx));
            self.chat_image_session.clone_from(&self.active_id);
            self.chat_image_scale = scale;
        }
        let file_generation = self.file_sheet.as_ref().map(|_| self.file_sheet_generation);
        if self.file_image_generation != file_generation {
            self.file_preview_images.update(cx, |cache, cx| cache.clear(window, cx));
            self.file_image_generation = file_generation;
        }
        if self.lightbox_image_source != self.lightbox {
            self.lightbox_images.update(cx, |cache, cx| cache.clear(window, cx));
            self.lightbox_image_source.clone_from(&self.lightbox);
        }
        let viewport_width = f32::from(window.root_viewport_size().width);
        self.chat_width = if viewport_width >= 1600. { 1280. } else if viewport_width >= 1280. { 1080. } else { 880. };
        if let Some((id, target, distance)) = self.pending_history_scroll.take() {
            let entity = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = entity.update(cx, |shell, cx| {
                    if shell.active_id.as_deref() != Some(&id) || shell.page != Page::Chat || shell.thread_follow_bottom { return; }
                    if let Some(index) = target.and_then(|offset| shell.question_positions.borrow().iter().find(|(pos, _)| *pos == offset).map(|(_, index)| *index)) {
                        shell.reveal_thread_item(index);
                    } else {
                        let mut offset = shell.thread_scroll.offset();
                        offset.y = distance - shell.thread_scroll.max_offset().height;
                        shell.thread_scroll.set_offset(offset);
                    }
                    cx.notify();
                });
            });
        }
        let composer_disabled = self.active_id.is_none() || self.environment.installing;
        let placeholder = if self.active_sending() {
            if !self.pending_images.is_empty() || !self.pending_files.is_empty() { self.t("run.inputFiles") }
            else if self.composer.read(cx).text().trim().is_empty() { self.t("run.inputStop") }
            else { self.t("run.inputGuide") }
        } else if self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| run.plan_mode) {
            self.t("mode.planInputPh")
        } else { self.t("chat.inputPh") };
        self.composer.update(cx, |input, cx| {
            input.set_read_only(composer_disabled, cx);
            input.set_placeholder(placeholder, cx);
        });
        if let Some(sheet) = &self.file_sheet {
            if self.file_sheet_restore_focus.is_none() {
                self.file_sheet_restore_focus = Some(window.focused(cx));
            }
            if self.lightbox.is_none() && !sheet.focus.contains_focused(window, cx) { window.focus(&sheet.focus); }
        } else if let Some(Some(focus)) = self.file_sheet_restore_focus.take() { window.focus(&focus); }
        if self.lightbox.is_some() && self.lightbox_restore_focus.is_none() {
            self.lightbox_restore_focus = window.focused(cx); window.focus(&self.lightbox_focus);
        } else if self.lightbox.is_none() {
            if let Some(focus) = self.lightbox_restore_focus.take() { window.focus(&focus); }
        }
        if let Some(dialog) = self.dialog.as_mut() {
            if dialog.focus_pending {
                if self.dialog_restore_focus.is_none() { self.dialog_restore_focus = window.focused(cx); }
                if let Some(input) = &dialog.input { window.focus(&input.read(cx).focus_handle); }
                else { window.focus(&dialog.focus); }
                dialog.focus_pending = false;
            }
        } else if let Some(focus) = self.dialog_restore_focus.take() { window.focus(&focus); }
        if !self.modal_open() && self.composer_focus_pending {
            window.focus(&self.composer.read(cx).focus_handle); self.composer_focus_pending = false;
        }
        if let Some(editor) = self.queue_editor.as_mut().filter(|editor| editor.blur.is_none()) {
            let focus = editor.input.read(cx).focus_handle.clone();
            let (id, queue_id) = (editor.session_id.clone(), editor.queue_id);
            editor.blur = Some(cx.on_blur(&focus, window, move |shell, _, cx| {
                if shell.queue_editor.as_ref().is_some_and(|editor| editor.session_id == id && editor.queue_id == queue_id) {
                    shell.save_queue_editor(cx);
                }
            }));
            window.focus(&focus);
        }
        let wallpaper = self.wallpaper_layer(window, cx);
        if matches!(self.pop, Some(ComposerPop::Model | ComposerPop::Models)) && (self.page != Page::Chat || !self.model_enabled() || self.modal_open()) {
            self.pop = None;
        }
        if !matches!(self.pop, Some(ComposerPop::Model | ComposerPop::Models)) {
            self.effort_slider = Default::default();
        }
        let paint = self.paint();
        let text_system = window.text_system().clone();
        let body = if self.page == Page::Settings {
            self.settings_page(window.root_viewport_size(), cx).into_any_element()
        } else {
            let show_sidebar = self.sidebar_visible();
            let sidebar_on_right = self.chat_workspace_theme() == WorkspaceTheme::Cyberpunk;
            // Keep the saved width for larger windows. At high zoom leave room for the composer.
            let sidebar_width = if !show_sidebar { 0. } else if self.page == Page::Chat {
                self.side_w.min((viewport_width - 360.).max((viewport_width * 0.38).min(240.)))
            } else { self.side_w };
            let main = if self.page == Page::Chat {
                self.chat((viewport_width - sidebar_width).max(0.), window, cx).into_any_element()
            } else if self.page == Page::Memory {
                self.memory_page(cx)
            } else if self.page == Page::Skills {
                self.skills_page(cx)
            } else if self.page == Page::Plugins {
                self.plugins_page(cx)
            } else {
                div().into_any_element()
            };
            div()
                .flex()
                .flex_grow()
                .min_h_0()
                .when(show_sidebar && !sidebar_on_right, |row| row.child(self.sidebar(sidebar_width, cx)))
                .child(main)
                .when(show_sidebar && sidebar_on_right, |row| row.child(self.sidebar(sidebar_width, cx)))
                .into_any_element()
        };
        self.text_selection.borrow_mut().finish_render();
        let menu = self.menu_layer(cx);
        div()
            .track_focus(&self.window_action_focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(paint.bg))
            .text_color(rgb(paint.text))
            .font(ui_font(&self.settings.locale))
            .text_size(px(if self.settings.density == "compact" { 12.5 } else { 13.5 }))
            .line_height(relative(1.45))
            .on_action(cx.listener(|shell, _: &FocusNext, window, cx| {
                if shell.move_project_dialog_focus(false, window, cx) { return; }
                if !shell.modal_open() {
                    if shell.choice_open.take().is_some() { cx.notify(); }
                    window.focus_next();
                }
            }))
            .on_action(cx.listener(|shell, _: &FocusPrevious, window, cx| {
                if shell.move_project_dialog_focus(true, window, cx) { return; }
                if !shell.modal_open() {
                    if shell.choice_open.take().is_some() { cx.notify(); }
                    window.focus_prev();
                }
            }))
            .on_action(cx.listener(|shell, _: &NewChat, _, cx| { if !shell.modal_open() { shell.start_new_session(None, cx); } }))
            .on_action(cx.listener(|shell, _: &SearchChats, window, cx| {
                if shell.modal_open() { return; }
                shell.page = Page::Chat;
                if shell.chat_workspace_theme() == WorkspaceTheme::Storyboard { shell.workspace_view.show_projects = true; }
                let focus = shell.search.read(cx).focus_handle.clone();
                window.focus(&focus); cx.notify();
            }))
            .on_action(cx.listener(|shell, _: &OpenSettings, _, cx| { if !shell.modal_open() { shell.show_page(Page::Settings, cx); } }))
            .on_action(cx.listener(|_, _: &ToggleFullScreen, window, _| window.toggle_fullscreen()))
            .on_action(cx.listener(|shell, _: &HideWindow, window, _| {
                if !shell.tray.as_ref().is_some_and(crate::tray::Tray::hide_if_enabled) { window.minimize_window(); }
            }))
            .on_action(cx.listener(|shell, _: &ReloadWindow, _, cx| {
                shell.reload(cx);
                if !shell.modal_open() && shell.page != Page::Chat { shell.show_page(shell.page, cx); }
            }))
            .on_action(cx.listener(|shell, _: &ToggleDeveloperTools, window, cx| shell.toggle_developer_tools(window, cx)))
            .on_action(cx.listener(|shell, _: &ZoomIn, window, cx| shell.change_window_zoom(crate::window_zoom::Change::In, window, cx)))
            .on_action(cx.listener(|shell, _: &ZoomOut, window, cx| shell.change_window_zoom(crate::window_zoom::Change::Out, window, cx)))
            .on_action(cx.listener(|shell, _: &ResetZoom, window, cx| shell.change_window_zoom(crate::window_zoom::Change::Reset, window, cx)))
            .on_action(cx.listener(|shell, _: &CheckWindowUpdates, _, cx| {
                if !shell.modal_open() { shell.open_environment(cx); shell.check_updates(true, cx); }
            }))
            .on_action(cx.listener(|shell, _: &OpenAbout, _, cx| { if !shell.modal_open() { shell.open_environment(cx); } }))
            .on_action(cx.listener(|_, _: &OpenReleases, _, cx| cx.open_url(crate::updates::RELEASES)))
            .on_action(cx.listener(|_, _: &OpenRepository, _, cx| cx.open_url("https://github.com/AvaterXXX/grok-desktop")))
            .on_action(cx.listener(|shell, _: &TogglePlan, _, cx| {
                if shell.modal_open() || shell.page != Page::Chat || shell.active_id.is_none() { return; }
                if !shell.docks.insert(Dock::Plan) { shell.docks.remove(&Dock::Plan); }
                cx.notify();
            }))
            .on_action(cx.listener(|shell, _: &CloseTab, _, cx| {
                if shell.modal_open() { return; }
                if let Some(id) = shell.active_id.clone() { shell.close_tab(&id, cx); }
            }))
            .on_action(cx.listener(|shell, _: &NextTab, _, cx| { if !shell.modal_open() { shell.cycle_tab(1, cx); } }))
            .on_action(cx.listener(|shell, _: &PreviousTab, _, cx| { if !shell.modal_open() { shell.cycle_tab(-1, cx); } }))
            .on_action(cx.listener(|_, _: &Quit, _, cx| cx.quit()))
            .on_action(cx.listener(|shell, _: &DismissDialog, _, cx| {
                if shell.menu.take().is_some() { cx.notify(); return; }
                if shell.lightbox.take().is_some() { cx.notify(); return; }
                if shell.file_sheet.take().is_some() { cx.notify(); return; }
                if shell.pop.take().is_some() { shell.composer_focus_pending = true; cx.notify(); return; }
                if shell.queue_editor.take().is_some() { shell.composer_focus_pending = true; cx.notify(); return; }
                shell.cancel_dialog(cx); shell.choice_open = None; cx.notify();
            }))
            .children(wallpaper)
            .child(self.chrome(cx))
            .children(self.update_banner(cx))
            .child(body)
            .children(self.dialog_layer(window, cx))
            .children(self.file_sheet_layer(window.root_viewport_size(), &text_system, cx))
            .children(self.lightbox_layer(cx))
            .children(menu)
            .on_mouse_move(cx.listener(|shell, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    shell.text_selection.borrow_mut().cancel_link_drag(event.position);
                }
                if shell.wallpaper_dim_drag {
                    if event.pressed_button == Some(MouseButton::Left) { shell.drag_wallpaper_dim(event.position.x, cx); }
                    else { shell.wallpaper_dim_drag = false; }
                }
                if let Some((start_y, start_height)) = shell.memory_resize {
                    if event.pressed_button == Some(MouseButton::Left) && shell.page == Page::Memory {
                        if let Some(form) = shell.memory_form.as_mut() {
                            form.body_height = (start_height + f32::from(event.position.y) - start_y).clamp(200., 1800.);
                            cx.notify();
                        }
                    } else {
                        shell.memory_resize = None;
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|shell, _, _, _| {
                shell.wallpaper_dim_drag = false;
                shell.memory_resize = None;
                shell.text_selection.borrow_mut().end_drag();
                shell.preview_selection.borrow_mut().end_drag();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|shell, _, _, cx| {
                    let mut changed = false;
                    if shell.choice_open.take().is_some() { changed = true; }
                    if shell.keep_pop {
                        shell.keep_pop = false;
                    } else if shell.pop.take().is_some() {
                        changed = true;
                    }
                    if shell.menu.take().is_some() {
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|shell, event: &MouseDownEvent, _, cx| {
                    if shell.keep_menu {
                        shell.keep_menu = false;
                    } else {
                        let input = cx.try_global::<crate::input::ContextRequest>().and_then(|request| request.0.clone());
                        cx.set_global(crate::input::ContextRequest(None));
                        let kind = input.map(MenuKind::Input).or_else(|| {
                            (shell.page == Page::Chat && shell.active_id.is_some() && !shell.modal_open())
                                .then(|| MenuKind::Text(shell.text_selection.borrow().text()))
                        });
                        shell.menu = kind.map(|kind| OpenMenu { kind, at: event.position });
                    }
                    cx.notify();
                }),
            )
    }
}

impl Shell {
    fn chrome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let label = self.t("nav.settings");
        let chips = self.quota_chips(self.settings.usage.as_ref());
        let on = self.page == Page::Settings;
        let row = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .w_full()
            .h(px(36.))
            .px(px(14.))
            .gap(px(8.))
            .overflow_hidden()
            .border_b_1()
            .border_color(rgb(paint.line))
            .bg(self.wallpaper_surface(paint.side, 0xd9));
        row.child(
            div()
                .id("nav-settings")
                .flex_shrink_0()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(6.))
                .text_size(px(13.))
                .text_color(rgb(if on { paint.text } else { paint.muted }))
                .when(on, |button| button.font_weight(FontWeight::BOLD))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(|shell, _, _, cx| shell.show_page(Page::Settings, cx))),
        )
        .children(chips)
    }

    fn quota_chips(&self, usage: Option<&AccountUsage>) -> Vec<AnyElement> {
        let paint = self.paint();
        let locale = self.settings.locale.as_str();
        let mut chips = Vec::new();
        let percent = usage.and_then(|usage| usage.percent);
        let (pct, width, hot) = match percent {
            Some(percent) => {
                let clamped = percent.clamp(0.0, 100.0);
                (format!("{}%", usage::percent_label(clamped)), 44.0 * clamped / 100.0, clamped >= 90.0)
            }
            None => ("—".to_string(), 0.0, false),
        };
        let warn = percent.unwrap_or(0.0) >= 75.0;
        let fill = if hot {
            paint.err
        } else if warn {
            paint.warn
        } else {
            paint.text
        };
        let week_name = self.t("usage.week");
        chips.push(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .h(px(22.))
                .px(px(8.))
                .gap(px(6.))
                .rounded_full()
                .bg(rgb(paint.hover))
                .text_xs()
                .child(div().text_color(rgb(paint.muted)).child(week_name))
                .child(
                    div()
                        .w(px(44.))
                        .h(px(4.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(rgb(paint.line))
                        .child(div().h(px(4.)).w(px(width as f32)).bg(rgb(fill))),
                )
                .child(pct)
                .into_any_element(),
        );
        let reset = usage.map(|usage| usage::quota_reset_text(&usage.reset_at, &usage.reset, locale)).filter(|reset| !reset.is_empty());
        chips.push(self.plain_chip("quota-reset", reset.unwrap_or_else(|| if self.zh() { "刷新 —" } else { "Resets —" }.into()), None));
        if let Some(week) = usage.and_then(|usage| usage::week_chip(usage, locale)) {
            let mut row = div()
                .id("quota-daily")
                .flex()
                .items_center()
                .flex_shrink_0()
                .h(px(22.))
                .px(px(8.))
                .rounded_full()
                .bg(rgb(paint.hover))
                .text_xs()
                .text_color(rgb(paint.muted))
                .child(week.prefix)
                .when_some(week.details, |row, details| row.tooltip(move |_, cx| {
                    cx.new(|_| library_pages::PathTooltip(details.clone())).into()
                }));
            if let Some((hit, details)) = week.hit {
                row = row.child(div().id("quota-cache-hit").text_color(rgb(paint.text)).child(format!(" · {hit}"))
                    .tooltip(move |_, cx| {
                        cx.new(|_| library_pages::PathTooltip(details.clone())).into()
                    }));
            }
            if let Some(money) = week.money {
                row = row.child(format!(" · {money}"));
            }
            chips.push(row.into_any_element());
        }
        let today = usage.and_then(|usage| usage::today_chip_text(usage, locale));
        let today_detail = usage.and_then(|usage| usage.daily_tokens).and_then(usage::token_hover);
        chips.push(self.plain_chip("quota-today", today.unwrap_or_else(|| if self.zh() { "当日 —" } else { "Today —" }.into()), today_detail));
        let speed = &self.usage_speed;
        let rate = usage::format_speed(speed.rate);
        if !rate.is_empty() && speed.calls > 0 {
            let duration = time_format::format_duration(speed.ms, locale, None);
            let tooltip = if self.zh() { format!("全部对话平均生成速度 {rate}\n按模型时间计：{} token 用时 {duration}\n统计 {} 个对话 / {} 次模型调用\n含思考 token，不含工具执行与排队等待", usage::format_tokens(speed.generated), speed.sessions, speed.calls) }
                else { format!("Average generation speed {rate}\nModel time: {} tokens in {duration}\n{} chats / {} model calls\nIncludes thinking tokens. Excludes tool time and queue wait.", usage::format_tokens(speed.generated), speed.sessions, speed.calls) };
            chips.push(div().id("quota-speed").h(px(22.)).px(px(8.)).rounded_full().bg(rgb(paint.hover)).text_xs().text_color(rgb(paint.muted))
                .child(format!("{} {rate}", if self.zh() { "平均" } else { "Avg" }))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tooltip.clone())).into()).into_any_element());
        }
        chips
    }

    fn plain_chip(&self, id: &'static str, text: String, detail: Option<String>) -> AnyElement {
        let paint = self.paint();
        div()
            .id(id)
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(px(22.))
            .px(px(8.))
            .rounded_full()
            .bg(rgb(paint.hover))
            .when_some(detail, |chip, detail| chip.tooltip(move |_, cx| {
                cx.new(|_| library_pages::PathTooltip(detail.clone())).into()
            }))
            .text_xs()
            .text_color(rgb(paint.muted))
            .child(text)
            .into_any_element()
    }

    fn sidebar_visible(&self) -> bool {
        self.chat_workspace_theme() != WorkspaceTheme::Storyboard || self.active_id.is_none()
            || self.workspace_view.show_projects
    }

    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let on_right = self.chat_workspace_theme() == WorkspaceTheme::Cyberpunk;
        let (pinned, rest, archived) = self.matched();
        let mut blocks: Vec<AnyElement> = Vec::new();
        if !pinned.is_empty() {
            let name = if self.zh() {
                format!("置顶 · {}", pinned.len())
            } else {
                format!("Pinned · {}", pinned.len())
            };
            blocks.push(self.marker_group("pin", &name, "📌", &pinned, cx).into_any_element());
        }
        let limit = if self.query.trim().is_empty() {
            PROJECT_SESSION_PREVIEW_LIMIT
        } else {
            0
        };
        let groups = sidebar::group_sessions(
            &self.sessions,
            &rest,
            |session| sidebar_project_name(session, &self.settings.projects, &self.settings.session_projects),
            |session| sidebar_project_key(session, &self.settings.projects, &self.settings.session_projects),
            &self.settings.session_order,
            &self.settings.project_order,
        );
        for group in &groups {
            blocks.push(self.project_group(group, limit, cx).into_any_element());
        }
        if !archived.is_empty() {
            let name = if self.zh() {
                format!("归档 · {}", archived.len())
            } else {
                format!("Archived · {}", archived.len())
            };
            blocks.push(self.flat_group("归档", &name, &archived, false, cx).into_any_element());
        }
        if blocks.is_empty() {
            blocks.push(
                div()
                    .px_2()
                    .py_2()
                    .text_sm()
                    .text_color(rgb(paint.muted))
                    .child(if self.query.trim().is_empty() {
                        if self.zh() {
                            "还没有会话".to_string()
                        } else {
                            "No sessions yet".to_string()
                        }
                    } else if self.search_pending && self.zh() {
                        "正在搜索对话内容…".to_string()
                    } else if self.search_pending {
                        "Searching conversation text…".to_string()
                    } else if self.zh() {
                        "没有匹配的会话".to_string()
                    } else {
                        "No matching sessions".to_string()
                    })
                    .into_any_element(),
            );
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .debug_selector(|| "workspace-sidebar".into())
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .bg(self.wallpaper_surface(paint.side, 0xae))
            .when(on_right, |side| side.border_l_1())
            .when(!on_right, |side| side.border_r_1())
            .border_color(rgb(paint.line))
            .child(self.rail(cx))
            .when(self.page == Page::Chat, |side| side.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mx_3()
                    .my_2()
                    .px_2()
                    .h(px(32.))
                    .rounded(px(8.))
                    .bg(rgb(paint.card))
                    .border_1()
                    .border_color(rgb(paint.line))
                    .child(div().text_color(rgb(paint.dim)).child("⌕"))
                    .child(div().flex_grow().min_w_0().child(self.search.clone())),
            ))
            .when(self.page == Page::Chat, |side| side.child(
                div().relative().flex_1().min_h_0().child(div()
                    .id("session-list").size_full().scrollbar_width(px(8.))
                    .flex()
                    .flex_col()
                    .flex_grow()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.side_scroll)
                    .px_2()
                    .py_1()
                    .gap_1()
                    .children(blocks)).child(self.vertical_scrollbar(ScrollArea::Sessions, &self.side_scroll, cx)),
            ))
            .when(self.page == Page::Chat && !self.status.is_empty(), |side| {
                let status = self.status.render(&self.settings.locale);
                side.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(rgb(paint.muted))
                        .child(status),
                )
            })
            .children(self.runtime_save_error.as_ref().map(|notice| div().px_3().py_1().text_xs().text_color(rgb(paint.err)).child(notice.render(&self.settings.locale))))
            .child(self.side_foot(cx))
            .when(width >= 280., |side| side.child(self.side_resizer(on_right, width, cx)))
    }

    fn side_resizer(&self, on_right: bool, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let line = self.paint().line;
        let focus_line = self.paint().text;
        let entity = cx.entity().clone();
        let dragging = self.side_drag.is_some();
        let direction = if on_right { -1. } else { 1. };
        div()
            .id("sidebar-resizer")
            .absolute()
            .top_0()
            .bottom_0()
            .when(on_right, |handle| handle.left_0())
            .when(!on_right, |handle| handle.right_0())
            .w(px(6.))
            .track_focus(&self.side_resize_focus)
            .tab_stop(true)
            .focus(move |handle| handle.bg(rgb(focus_line)))
            .cursor_ew_resize()
            .hover(move |handle| handle.bg(rgb(line)))
            .when(dragging, move |handle| handle.bg(rgb(line)))
            .on_key_down(cx.listener(move |shell, event: &gpui::KeyDownEvent, _, cx| {
                let step = direction * if event.keystroke.modifiers.shift { 40. } else { 10. };
                let next = match event.keystroke.key.as_str() {
                    "left" => width - step,
                    "right" => width + step,
                    "home" => 280.,
                    "end" => 480.,
                    _ => return,
                };
                shell.side_w = next.round().clamp(280., 480.);
                shell.save_sidebar_width(cx);
                cx.stop_propagation();
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        window.on_mouse_event({
                            let entity = entity.clone();
                            move |ev: &MouseDownEvent, phase, window, cx| {
                                if !phase.bubble() || ev.button != MouseButton::Left || !bounds.contains(&ev.position) {
                                    return;
                                }
                                entity.update(cx, |shell, cx| {
                                    window.focus(&shell.side_resize_focus);
                                    shell.side_drag = Some(SideDrag {
                                        start_x: f32::from(ev.position.x),
                                        start_w: width,
                                    });
                                    cx.notify();
                                });
                            }
                        });
                        window.on_mouse_event({
                            let entity = entity.clone();
                            move |ev: &MouseMoveEvent, _, _, cx| {
                                let drag = { entity.read(cx).side_drag };
                                let Some(drag) = drag else { return };
                                let next = (drag.start_w + direction * (f32::from(ev.position.x) - drag.start_x))
                                    .clamp(280.0, 480.0);
                                entity.update(cx, |shell, cx| {
                                    if (shell.side_w - next).abs() >= 1.0 {
                                        shell.side_w = next;
                                        cx.notify();
                                    }
                                });
                            }
                        });
                        window.on_mouse_event({
                            let entity = entity.clone();
                            move |ev: &MouseUpEvent, _, _, cx| {
                                if ev.button != MouseButton::Left {
                                    return;
                                }
                                entity.update(cx, |shell, cx| {
                                    if shell.side_drag.take().is_some() { shell.save_sidebar_width(cx); }
                                });
                            }
                        });
                    },
                )
                .size_full(),
            )
    }

    fn save_sidebar_width(&mut self, cx: &mut Context<Self>) {
        self.side_w = self.side_w.round();
        if let Err(error) = desktop::save_sidebar_width(self.side_w) {
            self.status = error.into();
        }
        cx.notify();
    }

    fn side_foot(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let label = if self.cli_loading {
            if self.zh() { "正在检查 CLI…".into() } else { "Checking CLI…".into() }
        } else {
            cli::sidebar_label(&self.cli, self.zh())
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(rgb(paint.line))
            .child(
                div()
                    .id("btn-open-cmd")
                    .h(px(22.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(paint.line))
                    .bg(rgb(paint.card))
                    .text_size(px(10.))
                    .font_family("Consolas")
                    .cursor_pointer()
                    .child("CMD")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let cwd = shell
                            .active()
                            .map(|session| PathBuf::from(&session.cwd))
                            .filter(|path| !path.as_os_str().is_empty())
                            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
                        if !cwd.is_dir() {
                            shell.status = Notice::Key("project.invalidDir");
                            cx.notify();
                            return;
                        }
                        let proxy_on = shell.settings.proxy_enabled && !shell.settings.proxy_url.is_empty();
                        cli::open_workspace_cli(&cwd, proxy_on, &shell.settings.proxy_url);
                        shell.status = Notice::Key("run.openCli");
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("cli-info")
                    .flex_grow()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(px(10.))
                    .font_family("Consolas")
                    .text_color(rgb(if self.cli.exists || self.cli_loading { paint.dim } else { paint.err }))
                    .truncate()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        if shell.page == Page::Settings { shell.select_settings_panel(SettingsPanel::About, cx); }
                        else { shell.settings_panel = SettingsPanel::About; shell.show_page(Page::Settings, cx); }
                    })),
            )
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let chat = if self.zh() { "对话" } else { "Chat" };
        let memory = if self.zh() { "记忆" } else { "Memory" };
        let skills = if self.zh() { "技能" } else { "Skills" };
        let plugins = if self.zh() { "插件" } else { "Plugins" };
        div()
            .flex()
            .items_center()
            .px(px(8.))
            .pt(px(4.))
            .pb(px(2.))
            .child(self.rail_item("nav-chat", chat, self.page == Page::Chat, cx, Page::Chat))
            .child(self.plus(cx))
            .child(self.rail_item("nav-memory", memory, self.page == Page::Memory, cx, Page::Memory))
            .child(self.rail_item("nav-skills", skills, self.page == Page::Skills, cx, Page::Skills))
            .child(self.rail_item("nav-plugins", plugins, self.page == Page::Plugins, cx, Page::Plugins))
            .child(self.refresh_button(cx))
    }

    fn rail_item(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        page: Page,
    ) -> impl IntoElement {
        let paint = self.paint();
        div()
            .id(id)
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .text_size(px(12.5))
            .text_color(rgb(if on { paint.text } else { paint.muted }))
            .cursor_pointer()
            .hover(|item| item.bg(rgb(paint.hover)))
            .when(on, |item| item.bg(rgb(paint.hover)))
            .child(label.to_string())
            .on_click(cx.listener(move |shell, _, _, cx| shell.show_page(page, cx)))
    }

    fn refresh_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        div()
            .id("nav-refresh")
            .ml_auto()
            .w(px(26.))
            .h(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .text_size(px(14.))
            .text_color(rgb(paint.muted))
            .cursor_pointer()
            .child("↻")
            .on_click(cx.listener(|shell, _, _, cx| shell.reload(cx)))
    }

    fn plus(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        div()
            .id("nav-new")
            .w(px(28.))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_size(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(paint.muted))
            .cursor_pointer()
            .hover(|button| button.bg(rgb(paint.hover)))
            .child("+")
            .on_click(cx.listener(|shell, _, _, cx| shell.start_new_session(None, cx)))
    }

    fn small_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
        action: fn(&mut Shell, &mut Context<Shell>),
    ) -> impl IntoElement {
        let paint = self.paint();
        div()
            .id(id)
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .bg(rgb(paint.card))
            .child(label.to_string())
            .on_click(cx.listener(move |shell, _, _, cx| action(shell, cx)))
    }

    fn flat_group(
        &self,
        key: &str,
        name: &str,
        indices: &[usize],
        start_open: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = !self.query.trim().is_empty() || if start_open {
            !self.collapsed.contains(key)
        } else {
            !self.collapsed.contains(key)
        };
        let _ = start_open;
        self.group_block(key, name, "", indices, open, 0, cx)
    }

    fn project_group(&self, group: &Group, limit: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let fold = if !group.key.is_empty() {
            group.key.as_str()
        } else {
            group.name.as_str()
        };
        let expand = if !group.cwd.is_empty() {
            group.cwd.clone()
        } else {
            group.name.clone()
        };
        let open = !self.query.trim().is_empty() || !self.collapsed.contains(fold);
        let expanded = self.expanded.contains(&expand);
        let fold_view = sidebar::preview(
            &group.sessions,
            &self.sessions,
            limit,
            expanded,
            self.active_id.as_deref(),
        );
        let paint = self.paint();
        let fold_key = fold.to_string();
        let mut body: Vec<AnyElement> = Vec::new();
        if open {
            for index in &fold_view.shown {
                body.push(self.session_row(*index, cx).into_any_element());
            }
            if fold_view.hidden > 0 || (fold_view.overflow && fold_view.expanded && !fold_view.force_all) {
                let expand_key = expand.clone();
                let label = if fold_view.hidden > 0 {
                    if self.zh() {
                        format!("显示更多 · {}", fold_view.hidden)
                    } else {
                        format!("Show {} more", fold_view.hidden)
                    }
                } else if self.zh() {
                    "收起".into()
                } else {
                    "Show less".into()
                };
                let hiding = fold_view.hidden > 0;
                body.push(
                    div()
                        .id(SharedString::from(format!("more-{expand_key}")))
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(13.))
                        .text_color(rgb(paint.muted))
                        .cursor_pointer()
                        .child(label)
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if hiding {
                                shell.expanded.insert(expand_key.clone());
                            } else {
                                shell.expanded.remove(&expand_key);
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        let project = group.sessions.first().and_then(|index| self.sessions.get(*index))
            .and_then(|session| projects::project_for_session(session, &self.settings.projects, &self.settings.session_projects));
        let cwd = project.and_then(|project| project.dirs.first()).cloned().unwrap_or_else(|| group.cwd.clone());
        let dirs = project.map(|project| project.dirs.as_slice()).unwrap_or_else(|| std::slice::from_ref(&group.cwd));
        let count = (dirs.len() > 1).then(|| self.t("project.dirCount").replace("{n}", &dirs.len().to_string()));
        let paths = dirs.join("\n");
        let add_id = SharedString::from(format!("add-{fold_key}"));
        let head_id = SharedString::from(format!("fold-{fold_key}"));
        let fold_for_click = fold_key.clone();
        let menu_key = fold_key.clone();
        let name = group.name.clone();
        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .mb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(head_id)
                            .when(true, |row| self.navigation_drag(row, navigation_drag::Kind::Project, fold_key.clone(), name.clone(), cx))
                            .flex()
                            .flex_grow()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .bg(rgb(paint.hover))
                            .text_size(px(13.5))
                            .line_height(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(paths.clone())).into())
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                                    shell.keep_menu = true;
                                    shell.menu = Some(OpenMenu {
                                        kind: MenuKind::Project(menu_key.clone()),
                                        at: event.position,
                                    });
                                    cx.notify();
                                }),
                            )
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                if shell.collapsed.contains(&fold_for_click) {
                                    shell.collapsed.remove(&fold_for_click);
                                } else {
                                    shell.collapsed.insert(fold_for_click.clone());
                                }
                                cx.notify();
                            }))
                            .child(div().text_size(px(16.)).child("📁"))
                            .child(
                                div()
                                    .flex_grow()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex().items_center()
                                    .child(div().min_w_0().truncate().child(name))
                                    .when_some(count, |label, count| label.child(
                                        div().flex_shrink_0().font_weight(FontWeight::MEDIUM).text_color(rgb(paint.muted)).child(format!(" · {count}")))),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(paint.muted))
                                    .child(if open { "▾" } else { "▸" }),
                            ),
                    )
                    .when(!cwd.is_empty(), |row| {
                        row.child(
                            div()
                                .id(add_id)
                                .w(px(22.))
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_size(px(16.))
                                .text_color(rgb(paint.muted))
                                .child("+")
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.start_new_session(Some(cwd.clone()), cx);
                                })),
                        )
                    }),
            )
            .when(open, |group| {
                group.child(
                    div()
                        .w_full()
                        .pl(px(14.))
                        .pt(px(2.))
                        .pb(px(4.))
                        .border_l_2()
                        .border_color(rgb(paint.line))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(body),
                )
            })
    }

    fn marker_group(
        &self,
        key: &str,
        name: &str,
        icon: &str,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let paint = self.paint();
        let key_owned = key.to_string();
        let open = !self.query.trim().is_empty() || !self.collapsed.contains(key);
        let mut body: Vec<AnyElement> = Vec::new();
        if open {
            for index in indices {
                body.push(self.session_row(*index, cx).into_any_element());
            }
        }
        let fold = key_owned.clone();
        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .mb(px(14.))
            .child(
                div()
                    .id(SharedString::from(format!("fold-{key}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(rgb(paint.hover))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if shell.collapsed.contains(&fold) {
                            shell.collapsed.remove(&fold);
                        } else {
                            shell.collapsed.insert(fold.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().flex_shrink_0().text_size(px(16.)).child(icon.to_string()))
                    .child(
                        div()
                            .flex_grow()
                            .flex_basis(px(0.))
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .child(name.to_string()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(rgb(paint.muted))
                            .child(if open { "▾" } else { "▸" }),
                    ),
            )
            .when(open, |group| {
                group.child(
                    div()
                        .w_full()
                        .pl(px(14.))
                        .pt(px(2.))
                        .pb(px(4.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(body),
                )
            })
    }

    fn group_block(
        &self,
        key: &str,
        name: &str,
        _cwd: &str,
        indices: &[usize],
        open: bool,
        _limit: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let paint = self.paint();
        let key_owned = key.to_string();
        let mut body: Vec<AnyElement> = Vec::new();
        if open {
            for index in indices {
                body.push(self.session_row(*index, cx).into_any_element());
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(format!("fold-{key}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(paint.muted))
                    .child(format!("{} {name}", if open { "▾" } else { "▸" }))
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if shell.collapsed.contains(&key_owned) {
                            shell.collapsed.remove(&key_owned);
                        } else {
                            shell.collapsed.insert(key_owned.clone());
                        }
                        cx.notify();
                    })),
            )
            .children(body)
    }

    fn session_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let Some(session) = self.sessions.get(index) else {
            return div().into_any_element();
        };
        let id = session.id.clone();
        let menu_id = id.clone();
        let on = self.active_id.as_deref() == Some(session.id.as_str());
        let run = self.runs.get(&id);
        let working = run.is_some_and(SessionRun::sending);
        let completed = run.is_some_and(|run| run.completed) && !working;
        let when = run.and_then(SessionRun::running_clock)
            .map(|clock| format!("{} {clock}", self.t("run.running")))
            .unwrap_or_else(|| when_label(&session.updated_at, self.zh()));
        let title = session.title.clone();
        let snippet = self.search_results.get(&id).cloned().filter(|_| !self.query.trim().is_empty());
        div()
            .id(SharedString::from(format!("sess-{id}")))
            .debug_selector(|| format!("session-{id}-{}", if working { "running" } else { "idle" }))
            .when(true, |row| self.navigation_drag(row, navigation_drag::Kind::Session, id.clone(), title.clone(), cx))
            .flex()
            .flex_shrink_0()
            .items_center()
            .w_full()
            .overflow_hidden()
            .min_h(px(34.))
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(!on, |row| row.hover(|row| row.bg(rgb(paint.hover))))
            .when(on, |row| row.bg(rgb(paint.active)))
            .when(working, |row| row.child(self.run_spinner(10., 2., 0.5)))
            .when(completed, |row| row.child(div().flex_shrink_0().size(px(10.)).rounded_full().bg(rgb(paint.ok))))
            .when(!working && !completed, |row| row.child(div().flex_shrink_0().size(px(5.)).rounded_full().bg(rgba((paint.dim << 8) | 0x80))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_grow()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .overflow_hidden()
                    .child(div().text_size(px(13.5)).line_height(px(19.))
                        .when(on, |label| label.font_weight(FontWeight::MEDIUM)).truncate().child(title))
                    .when_some(snippet, |col, snippet| col.child(
                        div().text_size(px(11.)).text_color(rgb(paint.muted)).truncate().child(snippet)
                    )),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(rgb(if working { paint.text } else if completed { paint.ok } else { paint.muted }))
                    .whitespace_nowrap()
                    .child(when),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                    shell.keep_menu = true;
                    shell.menu = Some(OpenMenu {
                        kind: MenuKind::Session(menu_id.clone()),
                        at: event.position,
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |shell, _, _, cx| shell.open_session(&id, cx)))
            .into_any_element()
    }

    fn system_card(&self, index: usize) -> gpui::Div {
        let line = &self.lines[index];
        let p = self.paint();
        div().debug_selector(|| format!("system-card-{index}")).min_w_0().my(px(12.)).p(px(14.))
            .rounded(px(10.)).border_1().border_color(rgb(p.line)).bg(rgb(p.card)).text_color(rgb(p.text))
            .child(div().mb(px(8.)).font_weight(FontWeight::SEMIBOLD).child(line.tool_input.clone()))
            .child(div().text_size(px(13.)).text_color(rgb(p.muted)).children(line.body.lines().map(|text| div().child(text.to_string()))))
    }

    fn gallery_card(&self, index: usize, width: f32, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let pictures = self.media_row(index, &self.lines[index].images, &[], width, false, cx);
        div().my(px(8.)).text_color(rgb(p.muted))
            .child(div().text_size(px(12.)).child(self.t("preview.noMessages")))
            .child(div().my(px(8.)).p(px(12.)).border_1().border_color(rgb(p.line)).rounded(px(12.))
                .child(div().mb(px(8.)).text_size(px(11.5)).child(self.t("preview.gallery")))
                .children(pictures))
    }

    fn chat(&self, panel_width: f32, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        self.text_selection.borrow_mut().begin_render();
        self.prepare_file_links();
        if self.chat_workspace_theme() != WorkspaceTheme::Classic && !self.workspace_view.show_history
            && self.active().is_some() && !self.history_opening() {
            return self.workspace_chat(panel_width, window, cx);
        }
        let text_system = window.text_system();
        let column_width = chat_column_width(panel_width, self.chat_width);
        let (dock_space, docks) = self.chat_docks(panel_width, cx);
        let width = (chat_column_width(panel_width - dock_space, self.chat_width) - 64.).max(0.);
        let paint = self.paint();
        let mut thread = self.thread_layout.borrow_mut().begin(LayoutKey {
            session: self.active_id.clone(),
            width,
            locale: self.settings.locale.clone(),
            compact: self.settings.density == "compact",
            avatar: !self.settings.profile_avatar.is_empty(),
            show_thinking: self.settings.general.show_thinking,
            collapse_thinking: self.settings.general.collapse_thinking,
        }, &self.thread_scroll, self.thread_follow_bottom);
        let mut questions: Vec<AnyElement> = Vec::new();
        let mut question_labels = Vec::new();
        let pending_question = self.workspace_view.pending_question.take();
        let reveal_question = std::cell::Cell::new(None);
        self.question_positions.borrow_mut().clear();
        if let Some(first) = self.lines.iter().find_map(|line| line.source_offset) {
            if let Some(marks) = self.active_id.as_ref().and_then(|id| self.question_index.get(id)) {
                questions.extend(marks.iter().take_while(|mark| mark.position.before(first)).map(|mark| self.unloaded_question_mark(mark, cx)));
            }
        }
        let mut question_items: Vec<(usize, usize)> = Vec::new();
        if self.history_truncated {
            thread.push(
                div()
                    .id("load-earlier-history")
                    .flex_shrink_0()
                    .mx_auto()
                    .mb(px(16.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(paint.muted))
                    .child(self.t(if self.history_loading.is_some() { "preview.historyLoading" } else { "preview.earlier" }))
                    .on_click(cx.listener(|shell, _, _, cx| shell.load_earlier_history(cx)))
                    .into_any_element(),
            );
        }
        if !self.history_truncated && self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| run.show_created_notice) {
            thread.push(Self::chat_row(width).child(div().mt(px(8.)).mb(px(12.)).px(px(14.)).py(px(10.)).rounded(px(12.))
                .text_size(px(12.5)).bg(rgb(paint.card)).border_1().border_color(rgb(paint.line))
                .child(self.t("chat.createdNotice"))).into_any_element());
        }
        let mut starts = vec![0usize];
        for (index, line) in self.lines.iter().enumerate().skip(1) {
            if line.role == Role::User {
                starts.push(index);
            }
        }
        starts.push(self.lines.len());
        // An accepted interjection adds a user row without ending the ongoing run.
        // Only seal edits before the run began, even when the transcript gains another user row.
        let file_summary_before = self.file_summary_end();
        for turn in 0..starts.len().saturating_sub(1) {
            let turn_end = starts[turn + 1];
            let mut files = Vec::new();
            let mut index = starts[turn];
            while index < turn_end {
                match self.lines[index].role {
                    Role::MediaGallery => {
                        let images = &self.lines[index].images;
                        thread.push_row(RowKey { kind: RowKind::Gallery, start: index, end: index + 1, revision: (images.len(), 0, 0) },
                            &self.thread_scroll, &self.text_selection, || self.gallery_card(index, width, cx).into_any_element());
                        index += 1;
                    }
                    Role::System => {
                        let line = &self.lines[index];
                        if let Some(card) = self.session_call_card(&line.tool_id, cx) {
                            thread.push(card); index += 1; continue;
                        }
                        thread.push_row(RowKey { kind: RowKind::System, start: index, end: index + 1, revision: (line.body.len(), line.tool_input.len(), 0) },
                            &self.thread_scroll, &self.text_selection, || self.system_card(index).into_any_element());
                        index += 1;
                    }
                    Role::User => {
                        let mark = thread.len();
                        question_items.push((mark, index));
                        if pending_question == Some(index) { reveal_question.set(Some(mark)); }
                        if let Some(offset) = self.lines[index].source_offset { self.question_positions.borrow_mut().push((offset, mark)); }
                        let line = &self.lines[index];
                        let preview = if !line.body.trim().is_empty() { history::question_preview(&line.body) }
                            else if !line.images.is_empty() || !line.inline_images.is_empty() { self.t("preview.imageOnly") }
                            else { self.t("preview.fileOnly") };
                        question_labels.push((mark, index, preview));
                        let after_reply = index > 0 && self.lines[index - 1].role == Role::Assistant;
                        let expanded = self.active_id.as_ref().is_some_and(|id| self.expanded_messages.contains(&(id.clone(), index)));
                        thread.push_row(RowKey { kind: RowKind::User, start: index, end: index + 1,
                            revision: (line.body.len(), line.images.len() + line.inline_images.len() + line.files.len(), usize::from(expanded)) },
                            &self.thread_scroll, &self.text_selection, || {
                                self.user_block(line, index, width, text_system, after_reply, cx)
                            });
                        index += 1;
                    }
                    Role::Assistant => {
                        let line = &self.lines[index];
                        let kind = assistant_kind(&self.lines, index, turn_end, self.active_sending());
                        let after_user = index > 0 && self.lines[index - 1].role == Role::User;
                        let layout = MarkdownLayout {
                            text_system,
                            width,
                            font_size: if kind == AssistantKind::Progress { 14. } else { 15. },
                            line_height: match kind {
                                AssistantKind::Progress => 25.,
                                AssistantKind::Live => 31.,
                                AssistantKind::Final => 35.,
                            },
                            color: paint.text,
                            surface: None,
                            scope: SelectionScope::Chat,
                            compact: false,
                        };
                        let visible = self.thread_scroll.bounds_for_item(thread.len()).filter(|_| thread.viewport.size.height > px(0.)).map(|bounds| {
                            let top = thread.viewport.top() - thread.offset - bounds.top();
                            top - thread.viewport.size.height .. top + thread.viewport.size.height * 2.
                        });
                        thread.push_row(RowKey { kind: RowKind::Assistant(kind), start: index, end: index + 1,
                            revision: (line.body.len(), line.images.len() + line.inline_images.len(), usize::from(self.active_sending())) },
                            &self.thread_scroll, &self.text_selection, || {
                                self.assistant_block(&line.body, &line.images, &line.inline_images, index, kind, layout, visible, after_user, cx)
                            });
                        index += 1;
                    }
                    Role::Thought => {
                        if !self.settings.general.show_thinking || self.lines[index].body.trim().is_empty() {
                            index += 1;
                            continue;
                        }
                        let slot = index;
                        while index < turn_end && matches!(self.lines[index].role, Role::Thought | Role::Tool) {
                            if index < file_summary_before && self.lines[index].edit.is_some() { files.push(index); }
                            index += 1;
                        }
                        let open = self.thought_expansion.get(&slot).copied().unwrap_or(!self.settings.general.collapse_thinking);
                        let revision = (self.lines[index - 1].body.len(), self.live_tool_revision(slot..index), usize::from(open));
                        thread.push_row(RowKey { kind: RowKind::Thought, start: slot, end: index, revision },
                            &self.thread_scroll, &self.text_selection,
                            || self.thought_block(slot..index, width, text_system, cx));
                    }
                    Role::Tool => {
                        if self.lines[index].edit.is_some() {
                            if index < file_summary_before { files.push(index); }
                            index += 1;
                            continue;
                        }
                        let slot = index;
                        while index < turn_end
                            && self.lines[index].role == Role::Tool
                            && self.lines[index].edit.is_none()
                        {
                            index += 1;
                        }
                        let revision = (0, self.live_tool_revision(slot..index), 0);
                        thread.push_row(RowKey { kind: RowKind::Tools, start: slot, end: index, revision },
                            &self.thread_scroll, &self.text_selection, || {
                                let ids: Vec<_> = (slot..index).collect();
                                Self::chat_row(width).child(self.tool_group(slot, &ids, cx)).into_any_element()
                            });
                    }
                }
            }
            if !files.is_empty() {
                thread.push_row(RowKey { kind: RowKind::Files, start: starts[turn], end: turn_end, revision: (files.len(), 0, 0) },
                    &self.thread_scroll, &self.text_selection,
                    || self.file_card(starts[turn], &files, width, cx));
            }
        }
        if self.lines.last().is_none_or(|line| line.role == Role::User) {
            if let Some(run) = self.active_id.as_ref().and_then(|id| self.runs.get(id))
                .filter(|run| run.prompt_in_flight && run.progress == Some(RunProgress::Waiting)) {
                thread.push(self.typing_wait(width, run.progress_started));
            }
        }
        if thread.len() == 0 {
            if self.active_id.is_none() { thread.push(self.welcome_content(cx)); }
            else { thread.push(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(rgb(paint.muted))
                    .child(if self.history_opening() { if self.zh() { "正在加载…" } else { "Loading…" } } else if self.zh() {
                        "这条会话还没有对话。"
                    } else {
                        "This session has no messages."
                    })
                    .into_any_element(),
            ); }
        }
        let viewport = thread.viewport;
        let offset = thread.offset;
        let mut current_question = None;
        let mut visible_question = false;
        let mut first_visible_question = None;
        for &(mark, index) in &question_items {
            if let Some(bounds) = self.thread_scroll.bounds_for_item(mark) {
                if bounds.bottom() + offset > viewport.top() + px(8.) && bounds.top() + offset < viewport.bottom() - px(8.) {
                    visible_question = true;
                    if first_visible_question.is_none() { first_visible_question = Some((mark, index)); }
                }
                if bounds.top() + offset <= viewport.top() + px(8.) { current_question = Some((mark, index)); }
            }
        }
        let pinned = if visible_question { None } else { current_question.filter(|(_, index)| !self.lines[*index].body.trim().is_empty()) };
        let active_question = current_question.or(first_visible_question).map(|(mark, _)| mark);
        questions.extend(question_labels.into_iter().map(|(mark, index, preview)| self.question_mark(mark, index, &preview, active_question == Some(mark), cx)));
        let thread = thread.finish(&mut self.thread_layout.borrow_mut());
        self.check_rendered_file_links(cx);
        if self.active_id.is_some() && self.thread_follow_bottom { self.thread_scroll.scroll_to_bottom(); }
        let jump_enabled = self.active_id.is_some() && !self.history_opening();
        let jump_scroll = self.thread_scroll.clone();
        let (truncated, following) = (self.history_truncated, self.thread_follow_bottom);
        let jump_visibility = Self::thread_jump_visibility(&jump_scroll, truncated, following);
        let jump_buttons = jump_enabled.then(|| self.thread_jump_buttons(history_navigation::ChatJumpView::History, dock_space, cx)).flatten();
        let file_drop = cx.entity();
        let wallpaper_opacity = if self.wallpaper_dark.is_some_and(|dark| dark != self.is_dark()) { 0xb0 } else { 0x42 };
        let page = div()
            .flex()
            .flex_col()
            .flex_grow()
            .h_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(self.has_wallpaper(), |page| page.bg(self.wallpaper_surface(paint.bg, wallpaper_opacity)))
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                let files = paths.paths().to_vec();
                file_drop.update(cx, |shell, cx| shell.attach_paths(files, cx));
            })
            .child(self.tabs(cx))
            .children(self.workspace_navigation(cx))
            .when(self.active_id.is_some(), |page| page.child(self.live_strip()))
            .children(pinned.map(|(mark, index)| {
                div().flex_shrink_0().flex().justify_center().px(px(28.)).pt(px(8.)).pb(px(6.))
                    .child(div().id("pinned-prompt").w_full().max_w(px(self.chat_width.min(720.))).max_h(px(56.)).overflow_hidden().px(px(14.)).py(px(8.))
                        .rounded(px(14.)).border_1().border_color(rgb(paint.line)).bg(rgb(paint.active)).text_size(px(13.)).line_height(relative(1.45)).cursor_pointer()
                        .hover(move |style| style.bg(rgb(paint.hover))).child(div().line_clamp(2).child(self.lines[index].body.split_whitespace().collect::<Vec<_>>().join(" ")))
                        .on_click(cx.listener(move |shell, _, _, cx| shell.jump_question(mark, index, cx))))
            }))
            .child(
                div()
                    .flex_grow()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .overflow_hidden()
                    .group(history_navigation::CHAT_JUMP_HOVER_GROUP)
                    .child(div().absolute().inset_0().right(px(dock_space)).child(
                        div()
                            .id("thread")
                            .debug_selector(|| "view-chat".into())
                            .absolute()
                            .top(px(0.))
                            .left(px(0.))
                            .right(px(0.))
                            .bottom(px(0.))
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .map(restrict_scroll_to_axis)
                            .track_scroll(&self.thread_scroll)
                            .scrollbar_width(px(8.))
                            .on_scroll_wheel(cx.listener(|shell, event: &gpui::ScrollWheelEvent, _, cx| {
                                let delta = event.delta.pixel_delta(px(20.)).y;
                                if delta == px(0.) { return; }
                                // GPUI's own scroll listener has already moved the handle.
                                let follow = delta < px(0.)
                                    && shell.thread_scroll.max_offset().height + shell.thread_scroll.offset().y <= px(1.);
                                if shell.thread_follow_bottom != follow {
                                    shell.thread_follow_bottom = follow;
                                    cx.notify();
                                }
                            }))
                            .px(px(32.))
                            .pt(px(20.))
                            .pb(px(48.))
                            .gap_0()
                            .children(thread),
                    )
                    .child(self.vertical_scrollbar(ScrollArea::Thread, &self.thread_scroll, cx)))
                    .child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .left(px(8.))
                            .bottom(px(10.))
                            .w(px(26.))
                            .flex()
                            .flex_col()
                            .items_start()
                            .id("question-rail")
                            .overflow_y_scroll()
                            .child(div().my_auto().flex_shrink_0().flex().flex_col().gap(px(1.)).children(questions)),
                    )
                    .children(docks)
                    .children(jump_buttons)
                    .when(jump_enabled, |row| row.on_children_prepainted(move |_, window, _| {
                        // A fresh scroll handle only knows the viewport origin after prepaint.
                        if let Some(mark) = reveal_question.take() {
                            jump_scroll.scroll_to_top_of_item(mark);
                            window.request_animation_frame();
                        }
                        if Self::thread_jump_visibility(&jump_scroll, truncated, following) != jump_visibility {
                            window.request_animation_frame();
                        }
                    })),
            );
        self.chat_footer(page, column_width, window, cx)
    }

    fn chat_footer(&self, page: gpui::Div, column_width: f32, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        page
            .children(self.loop_card(cx))
            .children(self.context_feedback((column_width - 64.).max(0.)))
            .children(self.run_status((column_width - 64.).max(0.)))
            .when(!self.sidebar_visible(), |page| {
                let p = self.paint();
                let notice = |id: &'static str, message: &Notice, color| {
                    let text = message.render(&self.settings.locale);
                    div().id(id).debug_selector(|| id.into()).flex_shrink_0().min_w_0().px(px(20.)).py(px(3.)).text_xs().text_color(rgb(color))
                        .bg(rgb(p.card)).child(div().line_clamp(2).child(text.clone()))
                        .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(text.clone())).into())
                };
                let feedback = match &self.status {
                    Notice::Fields(_, fields) if fields.iter().any(|(key, _)| *key == "error") => Some(p.err),
                    Notice::Key("run.applyModel" | "run.modelApplied" | "chat.context256kOn" | "chat.contextDefaultOn")
                    | Notice::Fields("run.selected" | "picker.modelOnly", _) => Some(p.muted),
                    _ => None,
                };
                page.children(feedback.map(|color| notice("chat-feedback", &self.status, color)))
                    .children(self.runtime_save_error.as_ref().map(|error| notice("chat-save-error", error, p.err)))
            })
            .when(self.slash_open(cx), |col| col.child(self.slash_menu(cx)))
            .when(self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| !run.queue.is_empty() || run.steer_pending.is_some()),
                |col| col.child(self.queue_panel(cx)))
            .when(self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| !run.permissions.is_empty()),
                |col| col.child(self.permission_panel(cx)))
            .child(self.composer_box(column_width, window, cx))
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let mut tabs: Vec<AnyElement> = Vec::new();
        for id in &self.open_tabs {
            let session = self.sessions.iter().find(|session| &session.id == id);
            let title = session.map(|session| session.title.clone()).unwrap_or_else(|| id.chars().take(8).collect());
            let tip = session.filter(|session| !session.cwd.is_empty()).map_or_else(|| title.clone(),
                |session| format!("{title}\n{}", session.cwd));
            let on = self.active_id.as_deref() == Some(id.as_str());
            let open_id = id.clone();
            let close_id = id.clone();
            let menu_id = id.clone();
            tabs.push(
                div()
                    .debug_selector(|| format!("tab-item-{menu_id}"))
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .w(px(220.))
                    .min_w(px(108.))
                    .max_w(px(220.))
                    .flex_shrink()
                    .rounded(px(8.))
                    .when(on, |tab| {
                        tab.bg(rgb(paint.card)).border_1().border_color(rgb(paint.line))
                    })
                    .on_mouse_down(MouseButton::Right, cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                        if !shell.modal_open() {
                            shell.menu = Some(OpenMenu { kind: MenuKind::Tab(menu_id.clone()), at: event.position });
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-{open_id}")))
                            .tab_index(0)
                            .when(true, |row| self.navigation_drag(row, navigation_drag::Kind::Tab, open_id.clone(), title.clone(), cx))
                            .flex_grow()
                            .min_w_0()
                            .h_full()
                            .pl(px(10.))
                            .pr_1()
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .text_color(rgb(if on { paint.text } else { paint.muted }))
                            .cursor_pointer()
                            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                            .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(title))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.open_session(&open_id, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tabx-{close_id}")))
                            .tab_index(0)
                            .w(px(18.))
                            .h(px(18.))
                            .mr_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(paint.muted))
                            .cursor_pointer()
                            .tooltip({
                                let label = self.t("nav.closeTab");
                                move |_, cx| cx.new(|_| library_pages::PathTooltip(label.clone())).into()
                            })
                            .child("×")
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.close_tab(&close_id, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        if tabs.is_empty() {
            tabs.push(div().truncate().text_size(px(15.)).font_weight(FontWeight(650.))
                .child(self.t("chat.welcomeTitle")).into_any_element());
        }
        let goal_mode = self.goal.as_ref().is_some_and(|goal| goal.kind == "goal");
        let subagents = self.t("chat.subagent");
        let plan_label = self.t(if goal_mode { "chat.goal" } else { "chat.plan" });
        let total_subagents = self.subagents.len();
        let plan_n = self.plan.len();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .pt(px(14.))
            .px(px(28.))
            .pb(px(12.))
            .when(self.has_wallpaper(), |bar| bar.bg(self.wallpaper_surface(paint.side, 0xa6)))
            .border_b_1()
            .border_color(rgb(paint.line))
            .child(
                div().relative().flex().flex_grow().min_w_0().child(div()
                    .id("session-tabs")
                    .debug_selector(|| "session-tabs".into())
                    .flex()
                    .flex_grow()
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .on_scroll_wheel(cx.listener(|shell, event: &gpui::ScrollWheelEvent, _, cx| {
                        let delta = event.delta.pixel_delta(px(20.));
                        let max = shell.tab_scroll.max_offset().width;
                        if max > px(0.) && delta.y.abs() > delta.x.abs() {
                            let mut offset = shell.tab_scroll.offset();
                            offset.x = (offset.x + delta.y).clamp(-max, px(0.));
                            shell.tab_scroll.set_offset(offset);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .children(tabs))
                    .child(self.scrollbar(ScrollArea::Tabs, &self.tab_scroll, cx)),
            )
            .when(self.active_id.is_some(), |bar| bar.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(2.)).h(px(34.)).px(px(3.)).rounded_full().border_1().border_color(rgb(paint.line)).bg(rgb(paint.card))
                    .child(self.dock_button("dock-subagents", subagents, total_subagents, Dock::Subagents, cx))
                    .child(self.dock_button("dock-plan", plan_label, plan_n, Dock::Plan, cx)),
            ))
    }

    fn subagent_summary(&self) -> (String, u32) {
        let p = self.paint();
        let total = self.subagents.len();
        if total == 0 { return (String::new(), p.text); }
        let running = work::running_count(&self.subagents);
        let failed = self.subagents.iter().filter(|c| c.status_label == "失败").count();
        let done = self.subagents.iter().filter(|c| !c.running && c.status_label == "完成").count();
        let summary = if running > 0 {
            self.t("picker.agentsProgress").replace("{running}", &running.to_string())
        } else if failed > 0 {
            self.t("picker.agentsFailed").replace("{failed}", &failed.to_string())
        } else {
            format!("{} {done}/{total}", self.t("chat.subagentDone"))
        };
        let color = if failed > 0 { p.err } else if done == total { p.ok } else { p.text };
        (summary.replace("{total}", &total.to_string()), color)
    }

    fn goal_summary(&self, goal: &GoalInfo, controls: bool, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.paint();
        let action = if goal.paused { "resume" } else { "pause" };
        let label = self.t(if goal.paused { "chat.goalPaused" } else { "chat.goalInProgress" });
        let accent = readable_text_color(if goal.paused { p.warn } else { p.ok }, [p.elev], self.is_dark());
        div().flex().flex_col().min_w_0().gap(px(7.)).px(px(10.)).py(px(9.)).rounded(px(10.))
            .border_1().border_color(rgb(p.line)).bg(rgb(p.elev))
            .child(div().text_size(px(11.5)).text_color(rgb(accent)).font_weight(FontWeight(650.)).child(label))
            .when(controls, |summary| summary.child(div().flex().flex_wrap().items_center().gap(px(4.))
                .children([(action, self.t(if goal.paused { "work.resume" } else { "work.pause" })), ("clear", self.t("work.clear"))]
                    .into_iter().map(|(action, label)| div().id(SharedString::from(format!("goal-{action}")))
                        .debug_selector(move || format!("goal-{action}")).tab_index(0).px(px(7.)).py(px(3.))
                        .flex_shrink_0().rounded_full().border_1().border_color(rgb(p.line)).text_size(px(11.))
                        .cursor_pointer().hover(|s| s.bg(rgb(p.hover))).child(label)
                        .on_click(cx.listener(move |shell, _, _, cx| shell.run_goal_control(action, cx)))))))
            .child(div().debug_selector(move || if controls { "goal-objective".into() } else { "dispatch-goal".into() })
                .min_w_0().text_size(px(13.)).line_height(relative(1.5))
                .child(if goal.objective.is_empty() { self.t("chat.currentGoal") } else { goal.objective.clone() }))
    }

    fn dock_button(
        &self,
        id: &'static str,
        label: String,
        count: usize,
        dock: Dock,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let paint = self.paint();
        let on = self.docks.contains(&dock);
        let tooltip = self.t(match dock {
            Dock::Subagents => "chat.subagentHint",
            Dock::Plan if self.goal.as_ref().is_some_and(|goal| goal.kind == "goal") => "chat.goalHint",
            Dock::Plan => "chat.planHint",
        });
        let badge = if dock == Dock::Subagents { self.subagent_summary().1 } else { paint.text };
        let badge_text = readable_text_color(paint.bg, [badge], self.is_dark());
        let icon = match dock {
            Dock::Subagents => r#"<path d="M3 3.5h4.2v4.2H3zM8.8 3.5H13v4.2H8.8zM3 8.8h4.2V13H3zM8.8 8.8H13V13H8.8z" stroke="currentColor" stroke-width="1.3"/>"#,
            Dock::Plan => r#"<path d="M2.5 3.5h11M2.5 8h11M2.5 12.5h7" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
        };
        let color = if on { paint.text } else { paint.muted };
        let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 16 16" fill="none" color="#{color:06x}">{icon}</svg>"##);
        let image = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes()));
        div()
            .id(id)
            .tab_index(0)
            .flex()
            .flex_shrink_0()
            .items_center()
            .whitespace_nowrap()
            .gap_1()
            .h(px(28.))
            .px(px(11.))
            .rounded_full()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if on { paint.text } else { paint.muted }))
            .cursor_pointer()
            .when(on, |button| {
                button.bg(rgb(paint.hover)).border_1().border_color(rgb(paint.line))
            })
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tooltip.clone())).into())
            .child(img(image).size(px(14.)).flex_shrink_0())
            .child(label)
            .when(count > 0, |button| {
                button.child(
                    div()
                        .min_w(px(16.))
                        .h(px(16.))
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(rgb(badge))
                        .text_color(rgb(badge_text))
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .child(count.to_string()),
                )
            })
            .on_click(cx.listener(move |shell, _, _, cx| {
                if !shell.docks.insert(dock) { shell.docks.remove(&dock); }
                cx.notify();
            }))
    }

    fn loop_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let label = self.active_id.as_ref().and_then(|id| self.runs.get(id))?.loop_label.as_ref()?;
        let paint = self.paint();
        Some(div().debug_selector(|| "loop-card".into()).mx(px(24.)).mb(px(8.)).px(px(14.)).py(px(9.)).rounded(px(14.))
            .border_1().border_color(rgb(paint.line)).bg(rgb(paint.card))
            .child(div().flex().items_center().justify_between()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(self.t("work.loop")))
                .child(self.page_button("work-loop-stop", self.t("work.stop"), false, cx, |shell, cx| shell.stop_loop(cx))))
            .when(label != "loop", |card| {
                let tip = label.clone();
                card.child(div().id("loop-description").min_w_0().line_clamp(2).child(label.clone())
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into()))
            })
            .into_any_element())
    }

    fn plan_steps(&self) -> AnyElement {
        let paint = self.paint();
        let total = self.plan.len();
        let done = work::plan_done(&self.plan);
        let step = self.plan.iter().position(|entry| work::plan_step(&entry.status) == work::PlanStep::Current)
            .map_or((done + 1).min(total), |index| index + 1);
        let status = self.t("work.stepN")
            .replace("{n}", &step.to_string()).replace("{m}", &total.to_string());
        div().flex().flex_col().gap(px(11.)).children(self.plan.iter().map(|entry| {
            let kind = work::plan_step(&entry.status);
            let color = match kind {
                work::PlanStep::Todo => paint.muted,
                work::PlanStep::Current => paint.text,
                work::PlanStep::Done => paint.dim,
            };
            div().flex().items_start().gap(px(10.)).text_size(px(13.5)).text_color(rgb(color))
                .child(div().flex().flex_shrink_0().items_center().justify_center().mt(px(2.)).size(px(16.))
                    .rounded_full().border_1().border_color(rgb(paint.muted)).text_size(px(10.))
                    .child(if kind == work::PlanStep::Done { "✓" } else { "" }))
                .child(div().min_w_0().child(entry.content.clone()))
        })).child(div().flex().items_center().gap(px(8.)).mt(px(2.)).px(px(14.)).py(px(7.))
            .rounded_full().border_1().border_color(rgb(paint.line)).text_size(px(13.))
            .when(self.active_sending(), |pill| pill.child(div().text_color(rgb(paint.muted)).child("◌")))
            .child(status)).into_any_element()
    }

    fn chat_docks(&self, panel_width: f32, cx: &mut Context<Self>) -> (f32, Option<gpui::Div>) {
        if self.docks.is_empty() { return (0., None); }
        let width = (panel_width * 0.42).min(360.).floor();
        let panels = [Dock::Subagents, Dock::Plan].into_iter().filter(|dock| self.docks.contains(dock))
            .map(|dock| self.dock_panel(dock, cx));
        (width + 12., Some(div().debug_selector(|| "chat-docks".into())
            .absolute().top(px(10.)).right(px(12.)).bottom(px(10.)).w(px(width))
            .flex().flex_col().gap(px(10.)).children(panels)))
    }

    fn dock_panel(&self, dock: Dock, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let plan_mode = dock == Dock::Plan;
        let goal = self.goal.as_ref().filter(|goal| plan_mode && goal.kind == "goal");
        let title = self.t(if !plan_mode { "chat.subagentTitle" }
            else if goal.is_some() { "chat.goalTitle" }
            else { "chat.planTitle" });
        let progress = if plan_mode {
            if self.plan.is_empty() {
                String::new()
            } else {
                format!("{}/{}", work::plan_done(&self.plan), self.plan.len())
            }
        } else {
            self.subagent_summary().0
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        if plan_mode {
            if let Some(goal) = goal { rows.push(self.goal_summary(goal, true, cx).into_any_element()); }
            if !self.plan.is_empty() {
                rows.push(self.plan_steps());
            } else if goal.is_none() {
                rows.push(self.plain_owned(self.t("chat.planEmpty")));
            }
        } else if self.subagents.is_empty() {
            rows.push(self.plain_owned(self.t("chat.subagentEmpty")));
        } else {
            for (index, card) in self.subagents.iter().enumerate() {
                let key = (self.active_id.clone().unwrap_or_default(), card.id.clone());
                let open = !self.collapsed_subagents.contains(&key);
                let activity = card.log.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or(&card.name).chars().take(180).collect::<String>();
                let status = self.t(match card.status_label.as_str() {
                    "进行中" => "work.running",
                    "失败" => "chat.subagentFailed",
                    "完成" => "chat.subagentDone",
                    _ => "chat.subagentStopped",
                });
                let label = self.t("chat.subagentIndex").replace("{n}", &(index + 1).to_string())
                    .replace("{total}", &self.subagents.len().to_string());
                let wait = self.t("chat.subagentWaiting");
                rows.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded(px(12.))
                        .bg(rgb(paint.card))
                        .border_1()
                        .border_color(rgb(if card.running { paint.text } else { paint.line }))
                        .child(
                            div()
                                .id(SharedString::from(format!("subagent-head-{}", card.id)))
                                .tab_index(0).flex().flex_col().min_w_0().px(px(9.)).py(px(7.)).cursor_pointer()
                                .gap(px(3.)).text_xs()
                                .child(div().flex().items_center().min_w_0().gap(px(4.))
                                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(label))
                                    .child(div().size(px(18.)).flex_shrink_0().flex().items_center().justify_center()
                                        .text_size(px(17.)).child(if open { "▾" } else { "›" })))
                                .child(div().flex().items_center().flex_wrap().gap(px(5.))
                                    .child(div().flex_shrink_0().text_color(rgb(readable_text_color(match card.status_label.as_str() {
                                        "失败" => paint.err, "完成" => paint.ok, "进行中" => paint.ink, _ => paint.muted,
                                    }, [paint.card], self.is_dark()))).child(status))
                                    .child(div().flex_1().min_w_0().truncate().child(card.name.clone())))
                                .when(!open && activity != card.name, |head| head.child(
                                    div().min_w_0().line_clamp(2).text_color(rgb(paint.muted)).child(activity.clone())))
                                .on_click(cx.listener(move |shell, _, _, cx| { if !shell.collapsed_subagents.insert(key.clone()) { shell.collapsed_subagents.remove(&key); } cx.notify(); })),
                        )
                        .when(open, |card_el| {
                            let rows = pre_lines(if card.log.is_empty() { if activity.is_empty() { &wait } else { &activity } } else { &card.log });
                            card_el.child(
                                div()
                                    .id(SharedString::from(format!("subagent-log-{}", card.id)))
                                    .flex()
                                    .flex_col()
                                    .px(px(10.)).pt(px(8.)).pb(px(10.)).max_h(px(280.)).overflow_y_scroll()
                                    .border_t_1().border_color(rgb(paint.line)).text_size(px(13.)).line_height(relative(1.5))
                                    .text_color(rgb(paint.text))
                                    .children(rows),
                            )
                        })
                        .into_any_element(),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_h_0()
            .when(self.docks.len() > 1, |panel| panel.flex_1())
            .rounded(px(14.))
            .bg(rgb(paint.card))
            .border_1()
            .border_color(rgb(paint.line))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_start().flex_shrink_0().gap(px(6.))
                    .justify_between()
                    .px(px(10.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_end().min_w_0().flex_1().flex_wrap()
                            .gap_2()
                            .child(div().min_w_0().truncate().text_size(px(15.)).font_weight(FontWeight(650.)).child(title.to_string()))
                            .when(!progress.is_empty(), |head| {
                                head.child(div().text_xs().text_color(rgb(paint.muted)).child(progress))
                            }),
                    )
                    .child(
                        div()
                            .id(if plan_mode { "plan-close" } else { "subagent-close" })
                            .debug_selector(move || if plan_mode { "plan-close".into() } else { "subagent-close".into() })
                            .tab_index(0).flex_shrink_0().size(px(28.)).rounded(px(8.)).text_size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(rgb(paint.muted))
                            .child("×")
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.docks.remove(&dock);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id(if plan_mode { "plan-list" } else { "subagent-list" })
                    .debug_selector(move || if plan_mode { "plan-list".into() } else { "subagent-list".into() })
                    .flex()
                    .flex_col()
                    .flex_grow()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pt(px(4.)).pb(px(14.))
                    .gap_2()
                    .children(rows.into_iter().map(|row| div().min_w_0().flex_shrink_0().child(row))),
            )
            .into_any_element()
    }

    fn question_mark(&self, mark: usize, index: usize, text: &str, active: bool, cx: &mut Context<Self>) -> AnyElement {
        self.question_tick(format!("q-{mark}").into(), text.to_string(), active)
            .debug_selector(|| format!("question-tick-{index}"))
            .on_click(cx.listener(move |shell, _, _, cx| shell.jump_question(mark, index, cx)))
            .on_key_down(cx.listener(move |shell, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation(); shell.jump_question(mark, index, cx);
                }
            })).into_any_element()
    }

    fn chat_row(width: f32) -> gpui::Div {
        div().flex().flex_col().flex_shrink_0().w(px(width)).max_w_full().min_w_0().mx_auto()
    }

    fn run_spinner(&self, diameter: f32, stroke: f32, arc_fraction: f32) -> impl IntoElement {
        let color = self.paint().text;
        let angle = self.run_clock_origin.elapsed().as_secs_f32().rem_euclid(0.7) / 0.7 * std::f32::consts::TAU;
        canvas(|_, _, _| (), move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = px((diameter - stroke) / 2.);
            let radii = point(radius, radius);
            let on_circle = |angle: f32| center + point(radius * angle.cos(), radius * angle.sin());
            let start = on_circle(0.);
            let mut track = gpui::PathBuilder::stroke(px(stroke));
            track.move_to(start);
            track.arc_to(radii, px(0.), false, true, on_circle(std::f32::consts::PI));
            track.arc_to(radii, px(0.), false, true, start);
            if let Ok(path) = track.build() { window.paint_path(path, rgba((color << 8) | 0x38)); }
            let mut segment = gpui::PathBuilder::stroke(px(stroke));
            segment.move_to(on_circle(angle));
            segment.arc_to(radii, px(0.), false, true, on_circle(angle + std::f32::consts::TAU * arc_fraction));
            if let Ok(path) = segment.build() { window.paint_path(path, rgb(color)); }
        }).size(px(diameter)).flex_shrink_0()
    }

    fn run_status(&self, width: f32) -> Option<AnyElement> {
        let run = self.runs.get(self.active_id.as_ref()?)?;
        if !run.sending() || run.context_ui.compacting() { return None; }
        let (label, since) = if run.call_waiting {
            (self.t("run.waitThread"), run.run_started?)
        } else {
            let label = match run.progress.as_ref()? {
                RunProgress::Waiting | RunProgress::Thinking => self.t("run.thinking"),
                RunProgress::Compacting => self.t("run.compacting"),
                RunProgress::Tool(id) => {
                    let tool = self.lines.iter().rev().find(|line| &line.tool_id == id)?;
                    if crate::tools::is_terminal_tool_status(&tool.tool_status) { return None; }
                    let input = serde_json::from_str(&tool.tool_input).ok();
                    crate::tools::humanize_tool_activity(&tool.tool_kind, &tool.body, &tool.tool_status,
                        input.as_ref(), None, &self.settings.locale).line
                }
            };
            (label, run.progress_started)
        };
        let clock = time_format::format_elapsed_clock(since.elapsed().as_secs_f64() * 1000.);
        Some(Self::chat_row(width).id("run-status").debug_selector(|| "run-status".into()).flex_row().justify_end().items_center()
            .gap(px(8.)).min_h(px(28.)).mb(px(8.)).px(px(2.)).text_size(px(12.5))
            .child(self.run_spinner(12., 1.5, 0.25))
            .child(div().min_w_0().truncate().child(format!("{label} · {clock}")))
            .into_any_element())
    }

    fn typing_wait(&self, width: f32, start: std::time::Instant) -> AnyElement {
        let elapsed = start.elapsed().as_secs_f32();
        let text = gpui::Hsla::from(rgb(self.paint().text));
        // Paint the bounce inside a fixed row so following the bottom keeps the scroll position steady.
        let dots = canvas(|_, _, _| (), move |bounds, _, window, _| {
            for index in 0..3 {
                let phase = ((elapsed - index as f32 * 0.16).max(0.) % 1.1) / 1.1;
                let lift = (1. - (phase - 0.4).abs() / 0.4).max(0.);
                let origin = point(bounds.left() + px(4. + 12. * index as f32), bounds.top() + px(10. - 3. * lift));
                let dot = gpui::Bounds::new(origin, gpui::size(px(7.), px(7.)));
                window.paint_quad(gpui::fill(dot, text.opacity(0.22 + lift * 0.63)).corner_radii(px(3.5)));
            }
        }).w_full().h(px(23.));
        Self::chat_row(width).id("typing-wait").pt(px(10.)).pb(px(4.))
            .child(self.message_who(self.lines.len(), None))
            .child(dots).into_any_element()
    }

    fn thought_block(&self, range: std::ops::Range<usize>, width: f32, text_system: &gpui::WindowTextSystem, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let theme = self.chat_workspace_theme();
        let classic = theme == WorkspaceTheme::Classic;
        let slot = range.start;
        let open = self.thought_expansion.get(&slot).copied().unwrap_or(!self.settings.general.collapse_thinking);
        let steps = self.lines[range.clone()].iter().filter(|line| line.role == Role::Tool).count();
        let mut flow = div().debug_selector(|| format!("thought-flow-{slot}")).w_full().min_w_0().flex().flex_col()
            .gap(px(if classic { 6. } else { 2. })).py(px(2.)).pl(px(12.))
            .border_l_2().border_color(rgb(if theme == WorkspaceTheme::Cyberpunk { paint.link } else { paint.line }));
        if open {
            let available = if classic { width * 0.92 } else { width };
            let surface = match theme {
                WorkspaceTheme::Classic => None,
                WorkspaceTheme::Cyberpunk => Some(paint.pre),
                _ => Some(paint.card),
            };
            let layout = MarkdownLayout { text_system, width: (available - 14.).max(0.), font_size: 13.,
                line_height: if classic { 25. } else { 22. }, color: paint.muted, surface,
                scope: SelectionScope::Chat, compact: !classic };
            let mut index = slot;
            while index < range.end {
                let start = index;
                if self.lines[index].role == Role::Thought {
                    let mut parts = Vec::new();
                    while index < range.end && self.lines[index].role == Role::Thought {
                        let text = self.lines[index].body.trim();
                        if !text.is_empty() { parts.push(text); }
                        index += 1;
                    }
                    flow = flow.children(self.markdown_blocks(&parts.join("\n\n"), start, layout, Some(cx)));
                } else if let Some(edit) = &self.lines[index].edit {
                    let edit = edit.clone();
                    flow = flow.child(div().id(("thought-edit", index)).flex().items_center().gap(px(8.)).px(px(12.)).py(px(8.))
                        .rounded(px(10.)).border_1().border_color(rgb(paint.line)).bg(rgb(paint.card)).cursor_pointer()
                        .child(div().flex_shrink_0().text_size(px(11.)).text_color(rgb(paint.muted)).child(edit.badge.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).child(edit.name.clone()))
                        .on_click(cx.listener(move |shell, _, _, cx| shell.open_file_sheet(edit.path.clone(), vec![edit.clone()], cx))));
                    index += 1;
                } else {
                    while index < range.end && self.lines[index].role == Role::Tool && self.lines[index].edit.is_none() { index += 1; }
                    let ids: Vec<_> = (start..index).collect();
                    flow = flow.child(self.tool_group(start, &ids, cx));
                }
            }
        }
        let container = div().flex().flex_col().items_start().min_w_0().w(relative(if classic { 0.92 } else { 1. }));
        let row = if classic || self.workspace_view.show_history { Self::chat_row(width) }
            else { div().flex().flex_col().flex_shrink_0().w_full().min_w_0() };
        row.my(px(3.)).child(container
            .child(div().id(("thought", slot)).debug_selector(|| format!("thought-header-{slot}")).flex().items_center().min_h(px(28.)).gap(px(8.)).px(px(2.)).py(px(4.))
                .cursor_pointer().text_color(rgb(paint.muted))
                .when(theme == WorkspaceTheme::Cyberpunk, |header| header.font_family("Consolas").text_color(rgb(paint.link)).child("›_"))
                .when(theme == WorkspaceTheme::Dispatch, |header| header.child(div().size(px(6.)).bg(rgb(paint.ink)).rounded_full()))
                .child(div().text_size(px(13.)).child(self.t("chat.thought")))
                .when(steps > 0, |header| header.child(div().text_size(px(11.5)).text_color(rgb(paint.dim))
                    .child(self.t("chat.thoughtSteps").replace("{n}", &steps.to_string()))))
                .child(div().w(px(16.)).text_center().text_size(px(12.)).child(if open { "▾" } else { "›" }))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.thought_expansion.insert(slot, !open);
                    cx.notify();
                })))
            .when(open, |block| block.child(flow)))
            .into_any_element()
    }

    fn tool_group(&self, slot: usize, ids: &[usize], cx: &mut Context<Self>) -> AnyElement {
        if ids.len() <= 1 {
            let index = ids.first().copied().unwrap_or(slot);
            return self.tool_block(&self.lines[index], index, false, cx);
        }
        let paint = self.paint();
        let count = ids.len();
        let statuses: Vec<_> = ids.iter().map(|id| tools::diff_status_presentation(&self.lines[*id].tool_status, if self.zh() { "zh" } else { "en" })).collect();
        let running = statuses.iter().filter(|status| status.running).count();
        let failed = statuses.iter().filter(|status| status.failed).count();
        let open = self.open_groups.get(&slot).copied().unwrap_or_else(|| tools::default_tool_group_expanded(count, running, failed));
        let label = self.t(if running > 0 { "chat.stepsRunning" } else { "chat.stepsFinished" }).replace("{n}", &count.to_string());
        let meta = if failed > 0 {
            self.t("chat.stepsAttention").replace("{n}", &failed.to_string())
        } else if running > 0 {
            self.t("chat.stepsPending").replace("{n}", &running.to_string())
        } else {
            self.t("chat.stepsDone")
        };
        let mut cards = Vec::new();
        if open {
            for id in ids {
                cards.push(self.tool_block(&self.lines[*id], *id, true, cx));
            }
        }
        let theme = self.chat_workspace_theme();
        div().debug_selector(|| format!("tool-group-{}-{slot}", theme.id()))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .w_full()
            .mt(px(6.))
            .mb(px(6.))
            .bg(rgb(paint.card))
            .map(|group| match theme {
                WorkspaceTheme::Classic => group.rounded(px(12.)).border_1().border_color(rgb(paint.line)),
                WorkspaceTheme::Dispatch => group.border_l_2().border_color(rgb(paint.ink)),
                _ => group.rounded(px(8.)).border_1().border_color(rgb(paint.line)),
            })
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("tool-group-{slot}")))
                    .flex()
                    .items_center()
                    .when(theme == WorkspaceTheme::Cyberpunk || theme == WorkspaceTheme::Review,
                        |header| header.font_family("Consolas"))
                    .w_full()
                    .min_h(px(42.))
                    .px(px(12.))
                    .py(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.open_groups.insert(slot, !open);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(8.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(rgb(if failed > 0 { paint.err } else if running > 0 { paint.warn } else { paint.ok })),
                    )
                    .child(
                        div()
                            .ml(px(8.))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .pl(px(12.))
                            .text_size(px(11.))
                            .text_color(rgb(paint.muted))
                            .child(meta),
                    )
                    .child(
                        div()
                            .ml(px(6.))
                            .flex_shrink_0()
                            .text_size(px(14.))
                            .text_color(rgb(paint.muted))
                            .child(if open { "▾" } else { "›" }),
                    ),
            )
            .when(open, |group| {
                group.child(
                    div()
                        .flex()
                        .flex_col()
                        .px(px(8.))
                        .pb(px(8.))
                        .children(cards),
                )
            })
            .into_any_element()
    }

    fn tool_block(&self, line: &ChatLine, slot: usize, in_group: bool, cx: &mut Context<Self>) -> AnyElement {
        self.tool_card(line, ToolCardKey::Message(slot), in_group, cx)
    }

    fn tool_card(&self, line: &ChatLine, slot: ToolCardKey, in_group: bool, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let locale = if self.zh() { "zh" } else { "en" };
        let recorded = matches!(slot, ToolCardKey::Transcript(..));
        let (title, preview) = if recorded {
            (line.body.clone(), String::new())
        } else {
            let activity = tools::activity_from_stored(&line.tool_kind, &line.tool_input, &line.tool_output, &line.tool_status, locale);
            (if line.tool_kind.is_empty() { line.body.clone() } else { activity.title }, activity.sub)
        };
        let open = self.open_tools.contains(&slot);
        let state = tools::diff_status_presentation(&line.tool_status, locale);
        let recorded_label = recorded.then(|| self.t("chat.transcriptTool"));
        let status = if let Some(label) = &recorded_label { label.as_str() }
            else if state.running { if self.zh() { "进行中" } else { "running" } }
            else if state.failed { state.label.as_str() }
            else if self.zh() { "完成" } else { "done" };
        let dark = self.is_dark();
        let (foreground, background, border) = if recorded { (paint.text, paint.active, paint.line) }
        else if state.failed {
            if dark { (0xfecaca, 0x7f1d1d, 0x991b1b) } else { (0x991b1b, 0xfee2e2, 0xfecaca) }
        } else if state.running {
            if dark { (0xfde68a, 0x713f12, 0x854d0e) } else { (0x92400e, 0xfef3c7, 0xfde68a) }
        } else if dark { (0xdcfce7, 0x14532d, 0x166534) } else { (0x14532d, 0xdcfce7, 0xbbf7d0) };
        let excerpt_lines: Vec<AnyElement> = if open {
            let input = serde_json::from_str(&line.tool_input).unwrap_or_else(|_| serde_json::Value::String(line.tool_input.clone()));
            let output = serde_json::from_str(&line.tool_output).unwrap_or_else(|_| serde_json::Value::String(line.tool_output.clone()));
            tools::build_tool_detail_text(&line.tool_kind, Some(&input), Some(&output), 6000)
                .split('\n')
                .enumerate().map(|(row, piece)| {
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .child(self.linked_text(&[Span::plain(if piece.is_empty() { " ".to_string() } else { piece.to_string() })], format!("tool-text-{slot}-{row}"), Some(cx)))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };
        let theme = self.chat_workspace_theme();
        let badge = div().flex_shrink_0().px(px(6.)).py(px(1.)).rounded_full()
            .text_size(px(10.)).text_color(rgb(foreground)).bg(rgb(background))
            .border_1().border_color(rgb(border)).child(status.to_string());
        let main = div().flex().flex_col().flex_grow().min_w_0().gap(px(3.))
            .child(div().text_size(px(13.)).line_height(px(18.)).truncate()
                .child(sessions::display_session_paths(&title).into_owned()))
            .when(!open && !preview.trim().is_empty(), |main| main.child(
                div().text_size(px(12.)).line_height(px(17.)).text_color(rgb(paint.muted)).truncate()
                    .child(sessions::display_session_paths(&preview).into_owned())));
        let disclosure = div().flex_shrink_0().size(px(26.)).flex().items_center().justify_center()
            .text_size(px(18.)).child(if open { "▾" } else { "›" });
        let header = div().id(SharedString::from(format!("tool-{slot}")))
            .debug_selector(|| format!("tool-{slot}"))
            .flex().w_full().min_w_0().cursor_pointer()
            .on_click(cx.listener(move |shell, _, _, cx| {
                if !shell.open_tools.insert(slot) {
                    shell.open_tools.remove(&slot);
                } else {
                    shell.open_tools.retain(|id| *id == slot);
                }
                cx.notify();
            }));
        let card = div().debug_selector(|| format!("tool-card-{}-{slot}", theme.id()))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .mt(px(if in_group { 4. } else { 6. }))
            .mb(px(if in_group { 0. } else { 6. }))
            .overflow_hidden();
        let card = match theme {
            WorkspaceTheme::Classic => card.rounded(px(if in_group { 9. } else { 12. }))
                .bg(rgb(paint.card)).border_1().border_color(rgb(paint.line))
                .child(header.items_center().gap(px(8.)).px(px(12.)).py(px(10.))
                    .child(badge).child(main).child(disclosure.size(px(32.)).text_size(px(22.)))),
            WorkspaceTheme::Dispatch => card.bg(rgb(paint.card)).border_l_2().border_color(rgb(paint.ink))
                .child(header.items_center().gap(px(8.)).px(px(10.)).py(px(7.))
                    .child(main.font_weight(FontWeight::SEMIBOLD)).child(badge).child(disclosure)),
            WorkspaceTheme::Storyboard => card.bg(rgb(paint.card)).rounded(px(8.)).border_1().border_color(rgb(paint.line))
                .child(header.items_center().gap(px(8.)).px(px(10.)).py(px(8.))
                    .child(badge).child(main.flex_1()).child(disclosure)),
            WorkspaceTheme::Review => card.bg(rgb(paint.card)).rounded(px(7.)).border_1().border_color(rgb(paint.line))
                .child(header.gap(px(8.)).child(div().flex_shrink_0().flex().items_center()
                        .justify_center().px(px(6.)).bg(rgb(paint.side)).border_r_1()
                        .border_color(rgb(paint.line)).child(badge.rounded(px(3.))))
                    .child(main.justify_center().font_family("Consolas").py(px(6.))).child(disclosure)),
            WorkspaceTheme::Cyberpunk => card.bg(rgb(paint.card)).rounded(px(7.)).border_1().border_color(rgb(paint.line))
                .child(header.items_center().gap(px(6.)).px(px(6.)).py(px(5.)).font_family("Consolas")
                    .child(div().flex_shrink_0().text_color(rgb(paint.ink)).child("❯"))
                    .child(main).child(badge.rounded(px(2.))).child(disclosure.text_color(rgb(paint.link)))),
        };
        card
            .when(open && !excerpt_lines.is_empty(), |card| {
                let key = SharedString::from(format!("tool-body-{slot}"));
                let scroll = self.thread_layout.borrow_mut().inner_scroll(&key);
                card.child(
                    div()
                        .px(px(12.))
                        .pb(px(12.))
                        .border_t_1()
                        .border_color(rgb(paint.line))
                        .child(
                            div()
                                .id(key)
                                .mt(px(10.))
                                .px(px(10.))
                                .py(px(10.))
                                .rounded(px(8.))
                                .bg(rgb(paint.pre))
                                .flex().flex_col().min_w_0()
                                .max_h(px(280.)).overflow_y_scroll()
                                .overflow_x_scroll()
                                .track_scroll(&scroll)
                                .font_family("Consolas")
                                .text_size(px(12.))
                                .line_height(px(19.))
                                .text_color(rgb(paint.text))
                                .children(excerpt_lines),
                        ),
                )
            })
            .into_any_element()
    }

    fn message_files(&self, line: &ChatLine, mark: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let paint = self.paint();
        line.files.iter().enumerate().map(|(index, path)| {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            let target = path.clone();
            let tip = path.clone();
            div().id(SharedString::from(format!("user-file-{mark}-{index}")))
                .debug_selector(|| format!("user-file-{mark}-{index}"))
                .cursor_pointer().max_w_full().min_w_0().px(px(8.)).py(px(4.)).rounded(px(6.))
                .bg(rgb(paint.card)).border_1().border_color(rgb(paint.line))
                .text_color(rgb(paint.text)).text_size(px(12.)).truncate().child(format!("📎 {name}"))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                .on_click(cx.listener(move |shell, _, _, cx| shell.open_file_sheet(target.clone(), Vec::new(), cx)))
                .into_any_element()
        }).collect()
    }

    fn user_block(&self, line: &ChatLine, mark: usize, width: f32, text_system: &gpui::WindowTextSystem, after_reply: bool, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let body = &line.body;
        let bubble_width = (width * 0.86).min(640.);
        let layout = MarkdownLayout { text_system, width: (bubble_width - 32.).max(0.), font_size: 15.,
            line_height: 24., color: paint.text, surface: Some(paint.bubble), scope: SelectionScope::Chat, compact: true };
        let document = self.pasted_document(body, mark, layout, cx);
        let (content, fill) = if let Some(document) = document {
            (vec![document], true)
        } else {
            let parsed = self.cached_parse(body, SelectionScope::Chat, mark);
            match parsed.first().map(|block| block.as_ref()).filter(|_| parsed.len() == 1) {
                Some(Block::Paragraph(spans)) => {
                    (vec![self.scoped_text_on(spans, format!("user-{mark}"), layout.scope, layout.surface, Some(cx))], false)
                }
                _ => (self.render_blocks(&parsed, mark, layout, &mut 0, Some(cx), None), true),
            }
        };
        let clamped = self.can_fold_message(mark)
            && !self.expanded_messages.contains(&(self.active_id.clone().unwrap_or_default(), mark));
        Self::chat_row(width)
            .group("message")
            .items_end()
            .when(after_reply, |row| row.mt(px(8.)))
            .pt(px(10.))
            .pb(px(4.))
            .min_w_0()
            .child(self.message_who(mark, None))
            .children(self.message_files(line, mark, cx))
            .children(self.media_row(mark, &line.images, &line.inline_images, width, true, cx))
            .when(!content.is_empty(), |outer| outer.child(
                div().w(px(bubble_width)).flex_shrink_0().min_w_0().flex().flex_col().items_end().child(
                div()
                    .debug_selector(|| format!("user-bubble-{mark}"))
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .max_w_full()
                    .when(fill, |bubble| bubble.w_full())
                    .whitespace_normal()
                    .px(px(15.))
                    .py(px(10.))
                    .rounded(px(14.))
                    .bg(rgb(paint.bubble))
                    .border_1()
                    .border_color(rgb(paint.bubble_line))
                    .text_color(rgb(layout.color))
                    .text_size(px(layout.font_size))
                    .line_height(px(layout.line_height))
                    .children(content)
                    .when(clamped, |bubble| {
                        let bg = gpui::Hsla::from(rgb(paint.bubble));
                        bubble.relative().max_h(px(240.)).overflow_hidden()
                            .child(div().absolute().bottom_0().left_0().right_0().h(px(36.))
                                .bg(gpui::linear_gradient(180., gpui::linear_color_stop(bg.opacity(0.), 0.),
                                    gpui::linear_color_stop(bg, 0.9))))
                    })),
            ))
            .children(self.message_actions(mark, None, None, cx))
            .into_any_element()
    }

    fn assistant_block(&self, body: &str, images: &[String], inline_images: &[std::sync::Arc<gpui::Image>], mark: usize, kind: AssistantKind, layout: MarkdownLayout<'_>,
        visible: Option<std::ops::Range<gpui::Pixels>>, after_user: bool, cx: &mut Context<Self>) -> AnyElement {
        let body = if let Some(document) = self.pasted_document(body, mark, layout, cx) {
            vec![document]
        } else {
            let parsed = self.cached_parse(body, layout.scope, mark);
            if parsed.len() >= 48 {
                let previous = self.thread_layout.borrow_mut().markdown_row(mark);
                let mut frame = MarkdownFrame::new(parsed.clone(), (layout.width, layout.font_size, layout.line_height),
                    visible.unwrap_or(px(f32::NEG_INFINITY)..px(f32::INFINITY)), previous);
                let elements = self.render_blocks(&parsed, mark, layout, &mut 0, Some(cx), Some(&mut frame));
                self.thread_layout.borrow_mut().retain_markdown_row(mark, frame.finish());
                elements
            } else {
                self.render_blocks(&parsed, mark, layout, &mut 0, Some(cx), None)
            }
        };
        let media = self.media_row(mark, images, inline_images, layout.width, false, cx);
        let progress = kind == AssistantKind::Progress;
        Self::chat_row(layout.width)
            .group("message")
            .when(after_user || kind == AssistantKind::Final, |row| row.mt(px(8.)))
            .pt(px(if progress { 4. } else { 10. }))
            .pb(px(4.))
            .min_w_0()
            .child(self.message_who(mark, Some(kind)))
            .when(!body.is_empty(), |row| row.child(div().flex().flex_col().flex_shrink_0().min_w_0().w_full().py(px(4.)).children(body)))
            .children(media)
            .children(self.message_actions(mark, Some(kind), None, cx))
            .into_any_element()
    }

    fn cached_parse(&self, body: &str, scope: SelectionScope, mark: usize) -> Rc<[Rc<Block>]> {
        let key = (scope, mark);
        let hash = fnv64(body);
        let mut cache = self.parsed.borrow_mut();
        let previous = cache.get(&key);
        if let Some(entry) = previous.filter(|entry| entry.hash == hash) { return entry.blocks.clone(); }
        let prompt;
        let body = if scope == SelectionScope::Chat && self.lines.get(mark).is_some_and(|line| line.role == Role::User) {
            prompt = pasted_transcript::display_prompt(body);
            prompt.as_ref()
        } else { body };
        let mut blocks = Vec::new();
        let mut at = 0;
        if let Some(entry) = previous.filter(|entry| entry.closed_bytes > 0
            && body.get(..entry.closed_bytes).is_some_and(|prefix| fnv64(prefix) == entry.closed_hash)) {
            at = entry.closed_bytes;
            blocks.extend(entry.blocks[..entry.closed].iter().cloned());
        }
        let closed_bytes = at + markdown::closed_prefix_end(&body[at..]);
        blocks.extend(markdown::parse(&body[at..closed_bytes]).into_iter().map(Rc::new));
        let closed = blocks.len();
        blocks.extend(markdown::parse(&body[closed_bytes..]).into_iter().map(Rc::new));
        let blocks: Rc<[Rc<Block>]> = blocks.into();
        if cache.len() >= 96 {
            cache.retain(|&(other_scope, other_mark), _| other_scope == scope && other_mark.abs_diff(mark) < 48);
        }
        cache.insert(key, ParsedMarkdown { hash, blocks: blocks.clone(), closed, closed_bytes,
            closed_hash: fnv64(&body[..closed_bytes]) });
        blocks
    }

    fn markdown_blocks(&self, body: &str, mark: usize, layout: MarkdownLayout<'_>, cx: Option<&mut Context<Self>>) -> Vec<AnyElement> {
        self.render_blocks(&self.cached_parse(body, layout.scope, mark), mark, layout, &mut 0, cx, None)
    }

    fn render_blocks<T: std::borrow::Borrow<Block>>(&self, parsed: &[T], mark: impl Copy + std::fmt::Display, layout: MarkdownLayout<'_>, serial: &mut usize,
        mut cx: Option<&mut Context<Self>>, mut frame: Option<&mut MarkdownFrame>) -> Vec<AnyElement> {
        let paint = self.paint();
        let MarkdownLayout { color: text, font_size: size, line_height, .. } = layout;
        let mut blocks = Vec::new();
        let count = parsed.len();
        let mut bottom: f32 = 0.;
        let mut skipped = px(0.);
        for (position, block) in parsed.iter().enumerate() {
            let block = block.borrow();
            let index = *serial;
            let (top_margin, bottom_margin) = match block {
                _ if layout.compact => {
                    let gap = if position == 0 { 0. } else if matches!(block, Block::Heading { .. }) { 10. } else { 6. };
                    (gap, 0.)
                }
                Block::Paragraph(_) => (0., if position + 1 < count {
                    if layout.scope == SelectionScope::Preview { size } else { size * 0.85 }
                } else { 0. }),
                Block::Heading { level, .. } => {
                    let heading = layout.heading_size(*level);
                    (if position == 0 { 0. } else { heading }, heading * 0.4)
                }
                Block::List(_) => (size * 0.35, size * 0.75),
                Block::Quote(_) => (size * 0.5, size * 0.5),
                Block::Rule => (size * 0.8, size * 0.8),
                Block::Fence(_) => (size * 0.65, size * 0.65),
                Block::Table { .. } => (size * 0.75, size * 0.75),
            };
            let margin = bottom.max(top_margin);
            bottom = bottom_margin;
            let selection = self.selection(layout.scope);
            let checkpoint = if let Some(frame) = frame.as_deref_mut() {
                if let Some(height) = frame.reuse(position, serial, px(margin), selection) {
                    skipped += px(margin) + height;
                    continue;
                }
                selection.borrow().checkpoint()
            } else { 0 };
            let gap = std::mem::replace(&mut skipped, px(0.)) + px(margin);
            if gap > px(0.) { blocks.push(div().flex_shrink_0().h(gap).into_any_element()); }
            *serial += 1;
            let element = match block {
                Block::Paragraph(spans) => div()
                    .flex_shrink_0()
                    .w_full()
                    .min_w_0()
                    .text_size(px(size))
                    .line_height(px(line_height))
                    .whitespace_normal()
                    .text_color(rgb(text))
                    .child(self.scoped_text_on(spans, format!("rich-{mark}-{index}"), layout.scope, layout.surface, cx.as_deref_mut()))
                    .into_any_element(),
                Block::Heading { level, spans } => {
                    let heading = layout.heading_size(*level);
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .text_size(px(heading))
                        .line_height(px(heading * 1.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_normal()
                        .text_color(rgb(text))
                        .child(self.scoped_text_on(spans, format!("rich-{mark}-{index}"), layout.scope, layout.surface, cx.as_deref_mut()))
                        .into_any_element()
                }
                Block::List(items) => self.list_block(items, layout, mark, index, cx.as_deref_mut()),
                Block::Quote(children) => {
                    let inset = if layout.compact { 10. } else { size * 0.85 };
                    let color = layout.surface.map_or(paint.muted, |surface| {
                        readable_text_color(paint.muted, [surface], luminance(surface) < 0.179)
                    });
                    let rail = mix_color(layout.surface.unwrap_or(paint.bg), color, 72);
                    let quote = MarkdownLayout { color, width: (layout.width - inset - 3.).max(0.),
                        font_size: if layout.compact { size.min(14.) } else { size }, ..layout };
                    div().flex_shrink_0().flex().flex_col().w_full().min_w_0().border_l(px(3.)).border_color(rgb(rail))
                        .pl(px(inset)).py(px(if layout.compact { 0. } else { size * 0.15 }))
                        .children(self.render_blocks(children, mark, quote, serial, cx.as_deref_mut(), None)).into_any_element()
                }
                Block::Rule => div()
                    .flex_shrink_0()
                    .w_full()
                    .h(px(1.))
                    .bg(rgb(paint.line))
                    .into_any_element(),
                Block::Fence(fence) => self.fence_block(mark, index, fence, layout.scope, cx.as_deref_mut()),
                Block::Table { header, rows } => self.table_block(mark, index, header, rows, layout, cx.as_deref_mut()),
            };
            blocks.push(if let Some(frame) = frame.as_deref_mut() {
                frame.measure(index..*serial, selection.borrow().blocks_since(checkpoint), element)
            } else { element });
        }
        let rest = skipped + px(bottom);
        if rest > px(0.) { blocks.push(div().flex_shrink_0().h(rest).into_any_element()); }
        blocks
    }

    fn list_block(&self, items: &[markdown::ListRow], layout: MarkdownLayout<'_>, mark: impl std::fmt::Display, block: usize, mut cx: Option<&mut Context<Self>>) -> AnyElement {
        let MarkdownLayout { color: text, font_size: size, line_height, .. } = layout;
        let mut rows = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let indent = 16. * item.depth.min(24) as f32;
            let indent = indent.min((layout.width * 0.4).max(0.));
            let marker = item.number.map(|n| format!("{n}. ")).unwrap_or_else(|| "• ".into());
            let mut spans = vec![Span::plain(marker)];
            spans.extend(item.spans.iter().cloned());
            rows.push(
                div().pl(px(indent))
                    .w_full().min_w_0().flex_shrink_0()
                    .text_size(px(size))
                    .line_height(px(line_height))
                    .whitespace_normal()
                    .text_color(rgb(text))
                    .child(self.scoped_text_on(&spans, format!("rich-{mark}-{block}-{index}"), layout.scope, layout.surface, cx.as_deref_mut()))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .gap(px(size * 0.27))
            .pl(px(if layout.compact { 6. } else { size * 1.25 }))
            .children(rows)
            .into_any_element()
    }

    fn fence_block(&self, mark: impl std::fmt::Display, index: usize, fence: &markdown::Fence, scope: SelectionScope, mut cx: Option<&mut Context<Self>>) -> AnyElement {
        let paint = self.paint();
        let mut column = Vec::new();
        let head = if !fence.path.is_empty() {
            let range = if fence.start.is_empty() {
                String::new()
            } else {
                format!(" L{}–{}", fence.start, fence.end)
            };
            Some(format!("{}{range}", fence.path))
        } else if !fence.lang.is_empty() {
            Some(fence.lang.clone())
        } else {
            None
        };
        if let Some(head) = head {
            let spans = if !fence.path.is_empty() { vec![Span::file(fence.path.clone()), Span::plain(head[fence.path.len()..].into())] }
                else { vec![Span::plain(head)] };
            column.push(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .bg(rgb(paint.hover))
                    .text_color(rgb(paint.text))
                    .child(self.scoped_text(&spans, format!("fence-link-{mark}-{index}"), scope, cx.as_deref_mut()))
                    .into_any_element(),
            );
        }
        let code_lines: Vec<AnyElement> = fence
            .code
            .lines()
            .enumerate().map(|(row, line)| {
                div()
                    .when(scope == SelectionScope::Preview, |line| line.w_full().min_w_0().whitespace_normal())
                    .when(scope == SelectionScope::Chat, |line| line.whitespace_nowrap())
                    .child(self.scoped_text(&[Span::plain(if line.is_empty() { " ".to_string() } else { line.to_string() })],
                        format!("code-{mark}-{index}-{row}"), scope, cx.as_deref_mut()))
                    .into_any_element()
            })
            .collect();
        let key = SharedString::from(format!("fence-{mark}-{index}"));
        column.push(
            div()
                .id(key.clone())
                .when(scope == SelectionScope::Chat, |code| {
                    let scroll = self.thread_layout.borrow_mut().inner_scroll(&key);
                    code.overflow_x_scroll().track_scroll(&scroll)
                })
                .when(scope == SelectionScope::Preview, |code| code.w_full().min_w_0())
                .px_3()
                .py_2()
                .text_size(px(12.5))
                .line_height(px(20.))
                .font_family("Consolas")
                .text_color(rgb(paint.text))
                .children(code_lines)
                .into_any_element(),
        );
        div()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(rgb(paint.line))
            .bg(rgb(paint.pre))
            .overflow_hidden()
            .children(column)
            .into_any_element()
    }

    fn table_block(&self, mark: impl std::fmt::Display, index: usize, header: &[Vec<Span>], rows: &[Vec<Vec<Span>>], layout: MarkdownLayout<'_>, mut cx: Option<&mut Context<Self>>) -> AnyElement {
        let paint = self.paint();
        let font = ui_font(&self.settings.locale);
        let column_limit = if header.len() == 1 { layout.width.max(100.) } else { (layout.width * 0.55).clamp(110., 420.) };
        let widths = markdown::column_widths(header, rows, layout.width * 0.6, |cell, heading| {
            let text: String = cell.iter().map(|span| span.text.as_str()).collect();
            if text.is_empty() { return 0.; }
            let runs: Vec<_> = cell.iter().map(|span| {
                let mut font = font.clone();
                font.weight = if span.bold { FontWeight::BOLD } else if heading { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
                if span.italic { font.style = FontStyle::Italic; }
                gpui::TextRun { len: span.text.len(), font, color: rgb(paint.text).into(), background_color: None, underline: None, strikethrough: None }
            }).collect();
            f32::from(layout.text_system.layout_line(&text, px(13.), &runs, None).width).ceil() + 1.
        });
        let widths: Vec<_> = widths.into_iter().map(|width| width.min(column_limit)).collect();
        let table_w = widths.iter().sum::<f32>();
        let mut body = Vec::new();
        body.push(self.table_row(header, &widths, true, rows.is_empty(), format!("table-head-{mark}-{index}"), layout, cx.as_deref_mut()));
        for (row_index, row) in rows.iter().enumerate() {
            body.push(self.table_row(row, &widths, false, row_index + 1 == rows.len(), format!("table-row-{mark}-{index}-{row_index}"), layout, cx.as_deref_mut()));
        }
        let key = SharedString::from(format!("table-{mark}-{index}"));
        div()
            .flex_shrink_0()
            .w(px(table_w + 2.))
            .max_w_full()
            .min_w_0()
            .id(key.clone())
            .overflow_x_scroll()
            .map(restrict_scroll_to_axis)
            .when(layout.scope == SelectionScope::Chat, |table| {
                let scroll = self.thread_layout.borrow_mut().inner_scroll(&key);
                table.track_scroll(&scroll)
            })
            .border_1()
            .border_color(rgb(paint.line))
            .line_height(px(21.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .w(px(table_w))
                    .children(body),
            )
            .into_any_element()
    }

    fn table_row(&self, cells: &[Vec<Span>], widths: &[f32], header: bool, last: bool, key: String, layout: MarkdownLayout<'_>, mut cx: Option<&mut Context<Self>>) -> AnyElement {
        let paint = self.paint();
        let drawn: Vec<AnyElement> = cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let width = widths[index];
                div()
                    .flex_shrink_0()
                    .w(px(width))
                    .overflow_hidden()
                    .px(px(10.))
                    .py(px(6.))
                    .when(index + 1 < widths.len(), |cell| cell.border_r_1())
                    .border_color(rgb(paint.line))
                    .text_size(px(13.))
                    .whitespace_normal()
                    .text_color(rgb(if layout.surface.is_some() { layout.color } else { paint.text }))
                    .when(header, |cell| cell.bg(rgba(0x7f7f7f14)).font_weight(FontWeight::SEMIBOLD))
                    .child(self.scoped_text_on(cell, format!("{key}-{index}"), layout.scope, layout.surface, cx.as_deref_mut()))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_shrink_0()
            .when(!last, |row| row.border_b_1())
            .border_color(rgb(paint.line))
            .children(drawn)
            .into_any_element()
    }

    fn scoped_text(&self, spans: &[Span], key: String, scope: SelectionScope, cx: Option<&mut Context<Self>>) -> AnyElement {
        self.scoped_text_on(spans, key, scope, None, cx)
    }

    fn scoped_text_on(&self, spans: &[Span], key: String, scope: SelectionScope, surface: Option<u32>, cx: Option<&mut Context<Self>>) -> AnyElement {
        let dark = surface.map_or_else(|| self.is_dark(), |surface| luminance(surface) < 0.179);
        let readable = |color| surface.map_or(color, |surface| readable_text_color(color, [surface], dark));
        let link = rgb(readable(self.paint().link)).into();
        let inline_code = rgb(readable(if dark { 0xff9dc7 } else { 0xa21955 })).into();
        let mut text = String::with_capacity(spans.iter().map(|span| span.text.len()).sum());
        let mut ranges = Vec::new();
        let mut hits: Vec<(std::ops::Range<usize>, markdown::LinkTarget)> = Vec::new();
        for span in spans {
            let start = text.len();
            let target = match span.target.as_ref().filter(|_| scope == SelectionScope::Chat) {
                Some(markdown::LinkTarget::File(path)) => self.linked_file_path(path).map(markdown::LinkTarget::File),
                target => target.cloned(),
            };
            let style = HighlightStyle {
                color: target.as_ref().map(|_| link).or_else(|| span.code.then_some(inline_code)),
                font_weight: span.bold.then_some(FontWeight::BOLD),
                font_style: span.italic.then_some(FontStyle::Italic),
                background_color: (span.code && target.is_none())
                    .then(|| rgba(if scope == SelectionScope::Chat { 0x7f7f7f14 } else { 0x7f7f7f20 }).into()),
                underline: target.as_ref().map(|_| UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
                ..Default::default()
            };
            text.push_str(&sessions::display_session_paths(&span.text));
            if style != HighlightStyle::default() {
                ranges.push((start..text.len(), style));
            }
            if let Some(target) = target.filter(|_| cx.is_some()) {
                if let Some((range, _)) = hits.last_mut().filter(|(range, previous)| range.end == start && previous == &target) {
                    range.end = text.len();
                } else {
                    hits.push((start..text.len(), target));
                }
            }
        }
        if let Some(selected) = self.selection(scope).borrow().range(&key, &text) {
            let mut boundaries = vec![0, text.len(), selected.start, selected.end];
            for (range, _) in &ranges { boundaries.extend([range.start, range.end]); }
            boundaries.sort_unstable(); boundaries.dedup();
            ranges = boundaries.windows(2).map(|pair| {
                let range = pair[0]..pair[1];
                let mut style = ranges.iter().find(|(span, _)| span.contains(&range.start)).map(|(_, style)| *style).unwrap_or_default();
                if selected.contains(&range.start) { style.background_color = Some(hsla(0.6, 0.8, 0.55, 0.35)); }
                (range, style)
            }).collect();
        }
        let text = SharedString::from(text);
        let styled = StyledText::new(text.clone());
        let styled = if ranges.is_empty() { styled } else { styled.with_highlights(ranges) };
        let Some(cx) = cx else { return styled.into_any_element(); };
        self.selectable_text(styled, key, text, hits, scope, cx)
    }

    fn linked_text(&self, spans: &[Span], key: String, cx: Option<&mut Context<Self>>) -> AnyElement {
        self.scoped_text(spans, key, SelectionScope::Chat, cx)
    }

    fn preview_image(&self, source: PreviewSource, cache: &Entity<PreviewImages>, bounds: Option<(f32, f32)>) -> gpui::Img {
        let retry = source.clone();
        let loading = self.t("preview.imageLoading");
        let label = self.t("preview.retry");
        let retry_cache = cache.clone();
        img(PreviewImages::image_source(cache, source, bounds))
            .with_loading(move || div().p(px(8.)).text_size(px(12.)).child(loading.clone()).into_any_element())
            .with_fallback(move || {
                let retry = retry.clone();
                let retry_cache = retry_cache.clone();
                div().id("preview-retry").p(px(8.)).cursor_pointer().text_size(px(12.)).child(label.clone())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        retry_cache.update(cx, |cache, cx| cache.remove(&retry, window, cx));
                        window.refresh();
                    }).into_any_element()
            })
    }

    fn media_row(&self, mark: usize, paths: &[String], embedded: &[std::sync::Arc<gpui::Image>], available: f32, user: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if paths.is_empty() && embedded.is_empty() { return None; }
        let p = self.paint();
        let sources = paths.iter().map(|path| PreviewSource::Path(PathBuf::from(path)))
            .chain(embedded.iter().cloned().map(PreviewSource::Inline));
        let width = match (self.chat_width as u32, user) { (0..=880,true) => 620., (0..=880,false) => 680.,
            (881..=1080,true) => 900., (881..=1080,false) => 960., (_,true) => 1100., (_,false) => 1180. };
        let overview = self.chat_workspace_theme() != WorkspaceTheme::Classic && !self.workspace_view.show_history;
        let fraction = if overview { 1. } else if user { 0.88 } else { 0.92 };
        let image_width = (available * fraction).min(340.);
        let mut row = div().flex().flex_wrap().gap(px(10.)).items_start().w(relative(fraction)).max_w(px(width));
        row = if overview { row.pt(px(8.)) } else if user { row.justify_end().pb(px(8.)) } else { row.pt(px(6.)).pb(px(2.)) };
        for (index, source) in sources.enumerate() {
            row = row.child(self.preview_image(source.clone(), &self.chat_images, Some((image_width, 260.)))
                .id(SharedString::from(format!("message-image-{mark}-{index}")))
                .max_w(px(image_width)).max_h(px(260.)).object_fit(ObjectFit::Contain).rounded(px(12.)).border_1().border_color(rgb(p.line))
                .cursor_pointer().on_click(cx.listener(move |shell, _, _, cx| { shell.lightbox = Some(source.clone()); cx.notify(); })));
        }
        Some(row.into_any_element())
    }

    fn modal_open(&self) -> bool { self.dialog.is_some() || self.file_sheet.is_some() || self.lightbox.is_some() }

    fn lightbox_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let source = self.lightbox.clone()?;
        let cache = if self.file_sheet.is_some() { &self.file_preview_images } else { &self.lightbox_images };
        Some(div().id("lightbox").absolute().top_0().left_0().size_full().p(px(24.)).bg(rgba(0x000000d6)).occlude().flex().items_center().justify_center()
            .track_focus(&self.lightbox_focus).key_context("Lightbox")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|shell, _, _, cx| { shell.lightbox = None; cx.notify(); }))
            .child(self.preview_image(source, cache, None).w_full().max_w(px(1200.)).h(relative(0.9)).rounded(px(12.)).object_fit(ObjectFit::Contain)).into_any_element())
    }

    fn file_card(&self, slot: usize, files: &[usize], width: f32, cx: &mut Context<Self>) -> AnyElement {
        let paint = self.paint();
        let mut by_path = HashMap::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for &index in files {
            let Some(edit) = self.lines[index].edit.as_ref() else { continue; };
            let group = *by_path.entry(&edit.key).or_insert_with(|| { groups.push(Vec::new()); groups.len() - 1 });
            groups[group].push(index);
        }
        const ROW_HEIGHT: f32 = 32.;
        const ROW_GAP: f32 = 4.;
        const LIST_LIMIT: f32 = 264.;
        let head = self.t("preview.changedFiles").replace("{n}", &groups.len().to_string());
        let scrollable = groups.len() as f32 * (ROW_HEIGHT + ROW_GAP) - ROW_GAP > LIST_LIMIT;
        let mut rows = Vec::new();
        for (index, group) in groups.into_iter().enumerate() {
            let file = self.lines[group[0]].edit.as_ref().unwrap();
            let path = file.path.clone();
            let tip = path.clone();
            let menu_path = path.clone();
            let menu_group = group.clone();
            let edits = group.iter().filter_map(|&i| self.lines[i].edit.as_ref());
            let stats = if edits.clone().all(|edit| edit.known) {
                let (add, del) = edits.fold((0u64, 0u64), |(add, del), e| (add + u64::from(e.add), del + u64::from(e.del)));
                div().flex().gap(px(8.)).flex_shrink_0().text_size(px(12.))
                    .child(div().text_color(rgb(paint.ok)).child(format!("+{add}")))
                    .child(div().text_color(rgb(paint.err)).child(format!("−{del}")))
            } else {
                div().flex_shrink_0().text_size(px(12.)).text_color(rgb(paint.muted)).child(self.t("preview.written"))
            };
            let badge = if group.len() == 1 { file.badge.clone() } else { self.t("preview.editCount").replace("{n}", &group.len().to_string()) };
            rows.push(div().id(SharedString::from(format!("file-{slot}-{index}")))
                .debug_selector(|| format!("turn-file-{slot}-{index}"))
                .flex().w_full().min_w_0().flex_shrink_0().h(px(ROW_HEIGHT)).items_center().gap(px(10.)).px(px(8.))
                .line_height(relative(1.35)).rounded(px(9.)).cursor_pointer().hover(|row| row.bg(rgba(0x7f7f7f1a)))
                .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                .child(div().flex_shrink_0().min_w(px(42.)).px(px(7.)).py(px(1.)).rounded_full().bg(rgba(0x7f7f7f1f))
                    .text_color(rgb(paint.muted)).text_center().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).child(badge))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).child(file.name.clone()))
                .child(stats)
                .on_mouse_down(MouseButton::Right, cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                    let edits = menu_group.iter().filter_map(|&i| shell.lines.get(i)?.edit.clone()).collect();
                    shell.menu = Some(OpenMenu { kind: MenuKind::File(menu_path.clone(), edits), at: event.position });
                    cx.stop_propagation(); cx.notify();
                }))
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let edits = group.iter().filter_map(|&i| shell.lines.get(i)?.edit.clone()).collect();
                    shell.open_file_sheet(path.clone(), edits, cx);
                })));
        }
        let key = SharedString::from(format!("turn-files-{}-{slot}", self.active_id.as_deref().unwrap_or_default()));
        let list = div().id(key.clone()).debug_selector(|| format!("turn-file-list-{slot}"))
            .flex().flex_col().flex_shrink_0().w_full().min_h_0().gap(px(ROW_GAP)).children(rows);
        let list = if scrollable {
            let scroll = self.thread_layout.borrow_mut().inner_scroll(&key);
            div().relative().flex().flex_col().flex_shrink_0().w_full()
                .child(list.max_h(px(LIST_LIMIT)).overflow_y_scroll().scrollbar_width(px(10.)).track_scroll(&scroll).occlude())
                .child(self.vertical_scrollbar(ScrollArea::TurnFiles(key), &scroll, cx)).into_any_element()
        } else {
            list.into_any_element()
        };
        let card = div().flex().flex_col().w(relative(0.88)).max_w(px(744.)).min_w_0()
            .px(px(14.)).pt(px(12.)).pb(px(10.)).rounded(px(14.))
            .bg(self.wallpaper_surface(paint.card, 0xf2)).border_1().border_color(rgb(paint.line))
            .child(div().mx(px(2.)).mb(px(8.)).text_size(px(12.)).font_weight(FontWeight(650.)).text_color(rgb(paint.muted)).child(head))
            .child(list);
        Self::chat_row(width).mt(px(10.)).mb(px(14.)).child(card).into_any_element()
    }

    fn slash_hits(&self, token: &str) -> Vec<SlashHit> {
        let mut extra = self.active_id.as_ref().and_then(|id| self.runs.get(id)).map(|run| run.commands.clone()).unwrap_or_default();
        for skill in &self.skills {
            if !extra.iter().any(|hit| hit.name == skill.name) {
                extra.push(SlashHit {
                    name: skill.name.clone(),
                    title: skill.name.clone(),
                    desc: "已安装的 Skill".into(),
                    hint: String::new(),
                    desktop: false,
                    skill: true,
                    group: "skill".into(),
                });
            }
        }
        slash::filter_with(token, &extra)
    }

    fn slash_open(&self, cx: &Context<Self>) -> bool {
        let text = self.composer.read(cx).text();
        slash::bare_token(text).is_some()
    }

    fn confirm_slash(&mut self, draft: &str, modes_only: bool, cx: &mut Context<Self>) -> bool {
        let Some(token) = slash::bare_token(draft.trim()) else { return false; };
        let hits = self.slash_hits(&token);
        let Some(hit) = hits.get(self.slash_index).or_else(|| hits.first())
            .filter(|hit| !modes_only || hit.opens_work_mode()) else { return false; };
        self.apply_slash(hit.clone(), cx);
        true
    }

    fn slash_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let text = self.composer.read(cx).text().to_string();
        let token = slash::bare_token(&text).unwrap_or_default();
        let hits = self.slash_hits(&token);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut last_group = String::new();
        for (index, hit) in hits.iter().enumerate() {
            if hit.group != last_group {
                last_group = hit.group.clone();
                rows.push(
                    div()
                        .px(px(10.))
                        .pt(px(6.))
                        .text_size(px(10.5))
                        .text_color(rgb(paint.dim))
                        .child(slash::group_label(&hit.group, self.zh()))
                        .into_any_element(),
                );
            }
            let picked = index == self.slash_index;
            let name = hit.name.clone();
            let shown = format!("/{name}");
            let hint = hit.hint.clone();
            let desktop = hit.desktop;
            let skill = hit.skill;
            let title = hit.title.clone();
            let desc = if hit.hint.is_empty() {
                hit.desc.clone()
            } else {
                format!("{} · {}", hit.desc, hit.hint)
            };
            rows.push(
                div()
                    .id(SharedString::from(format!("slash-{index}")))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(picked, |row| row.bg(rgb(paint.hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |shell, _, _, cx| {
                            shell.keep_pop = true;
                            shell.apply_slash(
                                SlashHit {
                                    name: name.clone(),
                                    title: String::new(),
                                    desc: String::new(),
                                    hint: hint.clone(),
                                    desktop,
                                    skill,
                                    group: String::new(),
                                },
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(120.))
                                    .font_family("Consolas")
                                    .text_size(px(12.))
                                    .text_color(rgb(readable_text_color(paint.link, [paint.card, paint.hover], self.is_dark())))
                                    .child(shown),
                            )
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::BOLD).child(title)),
                    )
                    .child(div().text_size(px(11.5)).text_color(rgb(paint.muted)).child(desc))
                    .into_any_element(),
            );
        }
        div()
            .flex_shrink_0()
            .w_full()
            .max_w(px(self.chat_width))
            .mx_auto()
            .max_h(px(240.))
            .id("slash-menu")
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(14.))
            .bg(rgb(paint.card))
            .border_1()
            .border_color(rgb(paint.line))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
    }

    fn put_composer(&mut self, text: String, cx: &mut Context<Self>) {
        let text = SharedString::from(text);
        if let Some(id) = self.active_id.clone() {
            self.drafts.insert(id.clone(), text.clone());
            self.dirty_drafts.insert(id, std::time::Instant::now());
        }
        self.composer.update(cx, |input, cx| input.set_text(text, cx));
    }

    fn apply_slash(&mut self, hit: SlashHit, cx: &mut Context<Self>) {
        self.pop = None;
        self.slash_index = 0;
        if hit.opens_work_mode() || hit.skill || !hit.hint.is_empty() {
            self.put_composer(format!("/{} ", hit.name), cx);
            self.composer_focus_pending = true;
            self.status = Notice::default();
            cx.notify();
            return;
        }
        match hit.name.as_str() {
            "settings" | "desktop" | "privacy" => {
                self.put_composer(String::new(), cx);
                if hit.name == "privacy" { self.settings_panel = SettingsPanel::Privacy; }
                self.show_page(Page::Settings, cx);
            }
            "skills" => {
                self.put_composer(String::new(), cx);
                self.show_page(Page::Skills, cx);
            }
            "plugins" | "marketplace" => {
                self.put_composer(String::new(), cx);
                self.show_page(Page::Plugins, cx);
            }
            "mcps" => {
                self.put_composer(String::new(), cx);
                self.settings_panel = SettingsPanel::Mcp;
                self.show_page(Page::Settings, cx);
            }
            "memory" => {
                self.put_composer(String::new(), cx);
                self.show_page(Page::Memory, cx);
            }
            "view-plan" => {
                self.put_composer(String::new(), cx);
                self.docks.insert(Dock::Plan);
                self.page = Page::Chat;
                cx.notify();
            }
            "new" | "clear" => {
                self.put_composer(String::new(), cx);
                self.start_new_session(None, cx);
            }
            "call" | "send-to" | "invoke" => {
                self.put_composer(format!("/{} ", hit.name), cx);
                cx.notify();
            }
            _ => {
                self.put_composer(String::new(), cx);
                self.dispatch_prompt(format!("/{}", hit.name), cx);
            }
        }
    }

    fn access_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let current = self.settings.access_mode.clone();
        let choices = [("safe", "审批模式", "每次操作都要确认"), ("balanced", "智能模式", "安全操作自动通过"), ("full", "完全访问", "跳过权限确认")];
        let mut rows = Vec::new();
        for (mode, title, desc) in choices {
            let on = current == mode;
            let mode_owned = mode.to_string();
            rows.push(
                div()
                    .id(SharedString::from(format!("access-{mode}")))
                    .w_full()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(on, |row| {
                        row.bg(rgb(paint.hover)).border_1().border_color(rgb(paint.text))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |shell, _, _, cx| {
                            shell.keep_pop = true;
                            shell.write_access(&mode_owned, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .items_center()
                            .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child(title.to_string()))
                            .child(
                                div()
                                    .ml_auto()
                                    .w(px(14.))
                                    .text_size(px(12.))
                                    .child(if on { "✓" } else { "" }),
                            ),
                    )
                    .child(div().text_size(px(11.5)).text_color(rgb(paint.muted)).child(desc.to_string()))
                    .into_any_element(),
            );
        }
        self.pop_card(px(280.))
            .id("access-menu")
            .children(rows)
    }

    fn write_access(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.pop = None;
        match desktop::save_access_mode(mode, self.cli_config.yolo) {
            Ok(()) => {
                self.settings.access_mode = mode.to_string();
                self.cli_config.yolo &= mode == "full";
                self.settings_form.mode = mode.to_string();
                self.settings_form.yolo = self.cli_config.yolo;
                self.status = Notice::Key(match mode { "safe" => "run.accessSafe", "balanced" => "run.accessBalanced", _ => "run.accessFull" });
            }
            Err(err) => {
                self.status = Notice::Fields("run.accessError", vec![("error", err.to_string())]);
            }
        }
        cx.notify();
    }

    fn pop_card(&self, width: gpui::Pixels) -> gpui::Div {
        let paint = self.paint();
        div()
            .w(width)
            .flex()
            .flex_col()
            .p(px(6.))
            .rounded(px(12.))
            .bg(rgb(paint.card))
            .border_1()
            .border_color(rgb(paint.line))
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.12),
                offset: point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(0.),
            }])
    }

    fn composer_status_chip(&self, command: Option<&SlashHit>, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let plan = command.is_none();
        let paint = self.paint();
        let accent = if plan { paint.ink } else { paint.link };
        let surface = mix_color(paint.card, accent, 10);
        let foreground = readable_text_color(accent, [surface], self.is_dark());
        let label = match command {
            Some(hit) if hit.title.is_empty() => format!("/{}", hit.name),
            Some(hit) => format!("/{} · {}", hit.name, hit.title),
            None => self.t("mode.planShort"),
        };
        let tip = command.map(|hit| hit.desc.clone()).unwrap_or_else(|| self.t("picker.planTip"));
        let remove = self.t(if plan { "picker.exit" } else { "picker.remove" });
        div()
            .id(if plan { "composer-plan-status" } else { "composer-command-status" })
            .debug_selector(move || if plan { "composer-plan-status".into() } else { "composer-command-status".into() })
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
            .flex_shrink_0()
            .h(px(28.))
            .max_w(px((width - 48.).clamp(86., 256.)))
            .px(px(9.))
            .gap(px(5.))
            .flex()
            .items_center()
            .rounded_full()
            .border_1()
            .border_color(rgb(mix_color(surface, accent, 26)))
            .bg(rgb(surface))
            .text_size(px(11.5))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(foreground))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(
                div()
                    .id(if plan { "composer-plan-exit" } else { "composer-cmd-clear" }).tab_index(0)
                    .debug_selector(move || if plan { "composer-plan-exit".into() } else { "composer-cmd-clear".into() })
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(remove.clone())).into())
                    .flex_shrink_0()
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(foreground))
                    .child("×")
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if plan {
                            if let Some(run) = shell.active_id.as_ref().and_then(|id| shell.runs.get_mut(id)) { run.plan_mode = false; }
                        } else {
                            let next = slash::strip_command(shell.composer.read(cx).text());
                            shell.put_composer(next, cx);
                            shell.composer_focus_pending = true;
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn queue_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(id) = self.active_id.clone() else { return div().into_any_element(); };
        let Some(run) = self.runs.get(&id) else { return div().into_any_element(); };
        let paint = self.paint();
        let mut rows = Vec::new();
        if let Some(item) = &run.steer_pending {
            let shown = item.text.replace(['\r', '\n'], " ");
            rows.push(div().flex().gap(px(8.)).py(px(5.)).text_size(px(12.))
                .text_color(rgb(paint.muted)).child("…")
                .child(div().flex_grow().min_w_0().truncate().child(shown)).into_any_element());
        }
        for item in &run.queue {
            let session_id = id.clone();
            let edit_id = id.clone();
            let interrupt_id = id.clone();
            let queue_id = item.id;
            let message = if let Some(editor) = self.queue_editor.as_ref().filter(|editor| editor.session_id == id && editor.queue_id == queue_id) {
                div().flex_1().min_w_0().rounded(px(7.)).border_1().border_color(rgb(paint.line)).child(editor.input.clone()).into_any_element()
            } else {
                let shown = if item.text.trim().is_empty() {
                    self.t(if item.images.is_empty() { "preview.fileOnly" } else { "preview.imageOnly" })
                } else { item.text.clone() };
                let label = shown.split_whitespace().collect::<Vec<_>>().join(" ");
                let tip = format!("{shown} · {}", self.t("queue.clickEdit"));
                let target = id.clone();
                div().id(("queue-message", queue_id)).tab_index(0).flex_1().min_w_0().truncate().cursor_pointer().text_size(px(12.))
                    .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                    .child(label).on_click(cx.listener(move |shell, _, _, cx| shell.edit_queued_turn(&target, queue_id, cx))).into_any_element()
            };
            let uncertain = run.uncertain_steer.contains(&queue_id);
            let delivery_status = if run.rejected_403.contains(&queue_id) { Some("queue.rejected403") }
                else if uncertain { Some("queue.unknown") } else { None };
            rows.push(div().flex().items_center().gap(px(8.)).py(px(5.))
                .child(div().text_color(rgb(paint.muted)).child("↵"))
                .child(message)
                .children(delivery_status.map(|key| div().text_size(px(11.)).text_color(rgb(paint.warn))
                    .child(self.t(key))))
                .child(div().id(SharedString::from(format!("queue-edit-{queue_id}")))
                    .tab_index(0).flex_shrink_0().cursor_pointer().text_size(px(12.)).text_color(rgb(paint.muted))
                    .child(self.t("queue.edit"))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.edit_queued_turn(&edit_id, queue_id, cx))))
                .when(run.sending(), |row| row.child(div().id(SharedString::from(format!("queue-interrupt-{queue_id}")))
                    .tab_index(0).flex_shrink_0().cursor_pointer().text_size(px(12.)).text_color(rgb(paint.muted))
                    .child(self.t("queue.interrupt"))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.interrupt_for_queued_turn(&interrupt_id, queue_id, cx)))))
                .child(div().id(SharedString::from(format!("queue-remove-{queue_id}")))
                    .tab_index(0).flex_shrink_0().cursor_pointer().text_size(px(12.)).text_color(rgb(paint.muted))
                    .child(self.t("queue.remove"))
                    .on_click(cx.listener(move |shell, _, _, cx| shell.remove_queued_turn(&session_id, queue_id, cx))))
                .into_any_element());
        }
        let resume_id = id;
        div().w_full().px(px(24.)).pb(px(8.))
            .child(div().max_w(px(self.chat_width)).mx_auto().px(px(12.)).py(px(6.))
                .rounded(px(10.)).border_1().border_color(rgb(paint.line)).bg(rgb(paint.card))
                .when(!run.sending() && (run.queue_paused || !run.uncertain_steer.is_empty()), |panel| panel.child(
                    div().id("queue-resume").cursor_pointer().text_size(px(12.))
                        .text_color(rgb(paint.muted)).child(if !run.uncertain_steer.is_empty() {
                            self.t("run.sendAnyway")
                        } else { self.t("run.resume") })
                        .on_click(cx.listener(move |shell, _, _, cx| shell.resume_session_queue(&resume_id, cx)))
                ))
                .children(rows))
            .into_any_element()
    }

    fn permission_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(session_id) = self.active_id.clone() else { return div().into_any_element(); };
        let Some(prompt) = self.runs.get(&session_id).and_then(|run| run.permissions.first()).cloned() else {
            return div().into_any_element();
        };
        let paint = self.paint();
        let desktop_request = acp::host_permission_token(&prompt.request_id).is_some();
        let title = if desktop_request {
            let (operation, details) = prompt.title.split_once('\n').unwrap_or((&prompt.title, ""));
            let heading = self.t(if operation == "Write file" { "perm.desktopWrite" } else { "perm.desktopCommand" });
            div().flex().flex_col().gap(px(4.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
                .child(div().id("desktop-approval-details").w_full().min_w_0().max_h(px(128.)).overflow_y_scroll()
                    .text_size(px(12.)).child(details.to_string())).into_any_element()
        } else {
            div().font_weight(FontWeight::SEMIBOLD).child(prompt.title).into_any_element()
        };
        let mut buttons = Vec::new();
        for (index, choice) in prompt.choices.iter().enumerate() {
            let session_id = session_id.clone();
            let request_id = prompt.request_id.clone();
            let option_id = choice.id.clone();
            let label = if desktop_request {
                self.t(if choice.id == "allow_once" { "perm.allowOnce" } else { "perm.reject" })
            } else { choice.label.clone() };
            buttons.push(div()
                .id(SharedString::from(format!("permission-choice-{index}")))
                .px(px(12.)).py(px(6.)).rounded(px(8.))
                .border_1().border_color(rgb(paint.line)).cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.answer_permission(&session_id, &request_id, &option_id, cx);
                })).into_any_element());
        }
        div().w_full().px(px(24.)).pb(px(10.))
            .child(div().max_w(px(self.chat_width)).mx_auto().p(px(12.))
                .rounded(px(12.)).bg(rgb(paint.card)).border_1().border_color(rgb(paint.line))
                .child(title)
                .child(div().flex().flex_wrap().gap(px(8.)).mt(px(8.)).children(buttons)))
            .into_any_element()
    }

    fn answer_permission(&mut self, session_id: &str, request_id: &serde_json::Value, option_id: &str, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(session_id) else { return; };
        let Some(prompt) = run.permissions.first() else { return; };
        if &prompt.request_id != request_id || !prompt.choices.iter().any(|choice| choice.id == option_id) { return; }
        let result = run.agent.as_ref().ok_or_else(|| "会话已断开".to_string())
            .and_then(|agent| agent.respond_permission(request_id, option_id));
        match result {
            Ok(()) => {
                run.permissions.remove(0);
                run.status = Notice::Key("run.choice");
                self.status = run.status.clone();
            }
            Err(err) => { self.status = Notice::Fields("run.choiceError", vec![("error", err.to_string())]); }
        }
        cx.notify();
    }

    fn composer_box(&self, width: f32, window: &gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let access = access_label(&self.settings.access_mode, self.zh());
        let plan = self.active_id.as_ref().and_then(|id| self.runs.get(id)).is_some_and(|run| run.plan_mode);
        let access_color = paint.access_color(&self.settings.access_mode);
        let access_weight = if self.settings.access_mode == "full" || self.settings.access_mode == "safe" {
            FontWeight(650.)
        } else {
            FontWeight::MEDIUM
        };
        let slash_hit = slash::command_in_draft(self.composer.read(cx).text()).or_else(|| {
            let name = self.composer.read(cx).text().strip_prefix('/')?.split_whitespace().next()?;
            self.slash_hits(name).into_iter().find(|hit| hit.name == name && hit.title != "发送到 CLI")
        });
        let plan = plan && slash_hit.is_none();
        let goal = self.goal.as_ref().filter(|goal| goal.kind == "goal" && !plan && slash_hit.is_none());
        let stop = self.active_sending() && self.composer.read(cx).text().trim().is_empty()
            && self.pending_images.is_empty() && self.pending_files.is_empty();
        let can_send = self.active_id.as_ref().is_some_and(|id| !self.rewinding_sessions.contains(id))
            && !self.environment.installing && (!self.history_opening() || self.active_sending()) && (stop
            || !self.composer.read(cx).text().trim().is_empty() || !self.pending_images.is_empty() || !self.pending_files.is_empty());
        // Use the original renderer's paths so system-font fallback cannot
        // reduce the send arrow to a vertical stroke.
        let icon_body = if stop {
            r#"<rect x="2.2" y="2.2" width="7.6" height="7.6" rx="1.6" fill="currentColor"/>"#
        } else {
            r#"<path d="M7 11.5V2.5M7 2.5 3.2 6.3M7 2.5l3.8 3.8" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
        };
        let icon_size = if stop { 12 } else { 14 };
        let icon_key = if stop { "composer-stop" } else { "composer-send" };
        let send_icon = self.message_icons.borrow_mut().entry((icon_key, paint.on_ink)).or_insert_with(|| {
            let icon_svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {icon_size} {icon_size}" fill="none" color="#{:06x}">{icon_body}</svg>"##, paint.on_ink);
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, icon_svg.into_bytes()))
        }).clone();
        let file_drop = cx.entity();
        div()
            .w_full()
            .flex_shrink_0()
            .px(px(24.))
            .pb(px(18.))
            .child(
                div()
                    .debug_selector(|| "composer-card".into())
                    .capture_action(cx.listener(|shell, _: &crate::input::Submit, _, cx| {
                        // Accept a mode choice even when Enter normally inserts a newline.
                        let input = shell.composer.read(cx);
                        if shell.settings.general.enter_to_send || !input.accepts_submit() { return; }
                        let draft = input.shared_text();
                        if shell.confirm_slash(&draft, true, cx) { cx.stop_propagation(); }
                    }))
                    .flex()
                    .flex_col()
                    .w(px(width))
                    .mx_auto()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .rounded(px(18.))
                    .bg(self.wallpaper_surface(paint.card, 0xf2))
                    .border_1()
                    .border_color(rgb(paint.line))
                    .when(plan, |card| card.bg(rgb(mix_color(paint.card, paint.ink, 3)))
                        .border_color(rgb(mix_color(paint.card, paint.ink, 55)))
                        .shadow(vec![
                            BoxShadow { color: rgba((paint.ink << 8) | 0x20).into(), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.) },
                            BoxShadow { color: rgba((paint.ink << 8) | 0x14).into(), offset: point(px(0.), px(0.)), blur_radius: px(18.), spread_radius: px(0.) },
                        ]))
                    .relative()
                    .on_drop(move |paths: &ExternalPaths, _, cx| {
                        let files = paths.paths().to_vec();
                        file_drop.update(cx, |shell, cx| shell.attach_paths(files, cx));
                    })
                    .when(!self.pending_images.is_empty() || !self.pending_files.is_empty(), |card| card.child(self.pending_preview(cx)))
                    .child(self.composer.clone())
                    .child(
                        div()
                            .debug_selector(|| "composer-toolbar".into())
                            .flex()
                            .flex_wrap()
                            .flex_shrink_0()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .mt(px(2.))
                            .pt(px(6.))
                            .pb(px(2.))
                            .px(px(2.))
                            .border_t_1()
                            .border_color(rgb(paint.hover))
                            .child(
                        div()
                            .id("composer-add")
                            .flex_shrink_0()
                            .w(px(28.))
                            .h(px(28.))
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(paint.line))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(18.))
                            .child("+")
                            .on_click(cx.listener(|shell, _, _, cx| shell.pick_attachments(cx))),
                    )
                    .child(
                        div()
                            .id("composer-access")
                            .flex_shrink_0()
                            .h(px(28.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .text_size(px(12.5))
                            .font_weight(access_weight)
                            .text_color(rgb(access_color))
                            .cursor_pointer()
                            .child(format!("{access} ▾"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|shell, _, _, cx| {
                                    shell.keep_pop = true;
                                    shell.pop = if shell.pop == Some(ComposerPop::Access) {
                                        None
                                    } else {
                                        Some(ComposerPop::Access)
                                    };
                                    cx.notify();
                                }),
                            ),
                    )
                    .when(plan, |row| row.child(self.composer_status_chip(None, width, cx)))
                    .when_some(slash_hit.as_ref(), |row, hit| row.child(self.composer_status_chip(Some(hit), width, cx)))
                    .when_some(goal, |row, goal| {
                        let tip = goal.objective.clone();
                        let accent = if goal.paused { paint.warn } else { paint.ok };
                        let surface = mix_color(paint.card, accent, 10);
                        row.child(div().id("composer-goal").debug_selector(|| "composer-goal".into()).tab_index(0)
                            .flex().items_center().flex_shrink_0().max_w(px((width - 48.).clamp(86., 180.)))
                            .h(px(26.)).px(px(8.)).rounded_full().bg(rgb(surface)).cursor_pointer().text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM).text_color(rgb(readable_text_color(accent, [surface], self.is_dark())))
                            .child(div().min_w_0().truncate().child(self.t(if goal.paused { "chat.goalPaused" } else { "chat.goalInProgress" })))
                            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                            .on_click(cx.listener(|shell, _, _, cx| {
                                if !shell.docks.insert(Dock::Plan) { shell.docks.remove(&Dock::Plan); }
                                cx.notify();
                            })))
                    })
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .min_w_0()
                            .max_w_full()
                            .items_center()
                            .gap(px(8.))
                            .children(self.model_picker(width, window, cx))
                    .children(self.context_chip(cx))
                    .child(
                        div()
                            .id("composer-send")
                            .debug_selector(|| icon_key.into())
                            .when(!can_send, |button| button.opacity(0.35))
                            .when(can_send, |button| button.tab_index(0).cursor_pointer())
                            .flex_shrink_0()
                            .w(px(28.))
                            .h(px(28.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(paint.ink))
                            .text_color(rgb(paint.on_ink))
                            .text_sm()
                            .child(img(send_icon).size(px(icon_size as f32)))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                if !can_send { return; }
                                if shell.active_sending() && shell.composer.read(cx).text().trim().is_empty()
                                    && shell.pending_images.is_empty() && shell.pending_files.is_empty() {
                                    shell.stop_active_run(cx);
                                } else {
                                    shell.send_draft(cx);
                                }
                            })),
                    ),
                        ),
                    )
            .when(self.pop == Some(ComposerPop::Access), |card| {
                card.child(
                    div()
                        .absolute()
                        .bottom(relative(1.))
                        .left(px(8.))
                        .mb(px(8.))
                        .child(self.access_menu(cx)),
                )
            })
            )
    }

    fn pending_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let mut thumbs: Vec<AnyElement> = Vec::new();
        for (index, path) in self.pending_images.iter().enumerate() {
            let source = PreviewSource::Path(path.clone());
            thumbs.push(
                div()
                    .id(SharedString::from(format!("pending-img-{index}")))
                    .relative()
                    .flex_shrink_0()
                    .child(
                        img(PreviewImages::image_source(&self.chat_images, source.clone(), Some((420., 220.))))
                            .id(SharedString::from(format!("pending-preview-{index}"))).cursor_pointer()
                            .max_w(px(420.))
                            .max_h(px(220.))
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(paint.line))
                            .on_click(cx.listener(move |shell, _, _, cx| { shell.lightbox = Some(source.clone()); cx.notify(); })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pending-x-{index}")))
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .w(px(20.))
                            .h(px(20.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(rgba(0x000000b8))
                            .text_color(rgb(0xffffff))
                            .text_size(px(12.))
                            .child("×")
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.drop_pending(index, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        for (index, path) in self.pending_files.iter().enumerate() {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("附件").to_string();
            thumbs.push(div().id(SharedString::from(format!("pending-file-{index}")))
                .flex().items_center().gap(px(8.)).px(px(9.)).py(px(6.))
                .rounded(px(8.)).border_1().border_color(rgb(paint.line)).bg(rgb(paint.elev))
                .text_size(px(12.)).child(format!("📎 {name}"))
                .child(div().id(SharedString::from(format!("pending-file-x-{index}")))
                    .cursor_pointer().child("×")
                    .on_click(cx.listener(move |shell, _, _, cx| shell.drop_pending_file(index, cx))))
                .into_any_element());
        }
        div()
            .id("attach-preview")
            .flex()
            .flex_wrap()
            .w_full()
            .gap(px(10.))
            .pb(px(10.))
            .max_h(px(280.))
            .overflow_y_scroll()
            .children(thumbs)
    }

    fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_id.clone() else {
            self.status = Notice::Key("run.openFirst");
            cx.notify();
            return;
        };
        let tx = self.event_tx.clone();
        std::thread::spawn(move || {
            let paths = desktop::pick_attachment_files();
            if !paths.is_empty() {
                let _ = tx.send(LiveEvent::FilesPicked { session_id, paths });
            }
        });
    }

    fn send_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().to_string();
        let id = self.active_id.clone();
        self.composer.update(cx, |input, cx| input.set_text("", cx));
        if let Some(id) = id {
            self.drafts.insert(id.clone(), SharedString::default());
            self.dirty_drafts.insert(id, std::time::Instant::now());
        }
        self.on_submit(text, cx);
    }

    fn stop_active_run(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_id.clone() else { return; };
        self.stop_session_run(&id, cx);
    }

    fn stop_session_run(&mut self, id: &str, cx: &mut Context<Self>) {
        let active = self.active_id.as_deref() == Some(id);
        // A queued completion must not launch another turn while the user is stopping.
        self.cancel_session_calls(id, cx);
        if let Some(run) = self.runs.get_mut(id) { run.queue_paused = true; }
        let saved = self.sessions.iter().find(|session| session.id == id)
            .map(|session| desktop::save_session_stopped(&session.dir, true)).transpose();
        let queued: Vec<_> = self.runs.get(id).map(|run| run.events.try_iter().collect()).unwrap_or_default();
        for event in queued { self.apply_session_live(id, event, cx); }
        if active { Self::settle_tool_lines(&mut self.lines, "cancelled"); }
        let status = saved.err().map(Notice::from).unwrap_or(Notice::Key("run.stopped"));
        if let Some(run) = self.runs.get_mut(id) {
            run.mark_history_touched();
            if let Some(lines) = run.lines.as_mut() { Self::settle_tool_lines(lines, "cancelled"); }
            run.cancel_runtime();
            run.pending_turn = None;
            if let Some(item) = run.steer_pending.take() {
                run.uncertain_steer.insert(item.id);
                run.queue.push_front(item);
            }
            run.prompt_in_flight = false;
            run.background_busy = false;
            run.call_waiting = false;
            run.pending_file_summary_from = None;
            run.completed = false;
            run.set_progress(None);
            run.sync_run_clock();
            run.last_error = "已停止".into();
            run.permissions.clear();
            run.status = status.clone();
            run.queue_paused = true;
        }
        if active {
            self.status = status;
        }
        self.sync_desktop_busy();
        cx.notify();
    }

    fn live_strip(&self) -> impl IntoElement {
        let paint = self.paint();
        let mode = self.settings.access_mode.as_str();
        let access_color = paint.access_color(mode);
        let access_border = (access_color << 8) | 0x66;
        let description = self.t(&format!("access.{mode}Desc"));
        let mut row = vec![div().id("strip-access").flex_shrink_0().px(px(8.)).py(px(1.)).rounded_full()
            .border_1().border_color(rgba(access_border)).bg(rgb(paint.card)).text_color(rgb(access_color)).text_size(px(11.5))
            .child(self.t(&format!("access.badge.{mode}")))
            .tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(description.clone())).into()).into_any_element()];
        let mut items = Vec::new();
        let fallback = |text: String| if text.is_empty() { "—".to_string() } else { text };
        if let Some(session) = self.active() {
            let locale = &self.settings.locale;
            items.push(("strip-model", fallback(pretty_model(&session.model)), paint.dim, None));
            let effort = self.effort_id(session);
            items.push(("strip-effort", fallback(self.picker_effort(effort, "")), self.effort_color(effort), None));
            items.push(("strip-time", fallback(time_format::format_absolute_time(&session.updated_at, locale)),
                paint.muted, Some(time_format::format_full_date_time(&session.updated_at, locale))));
            if let Some(run) = self.runs.get(&session.id) {
                if let Some(clock) = run.running_clock() {
                    items.push(("strip-duration", format!("⏱ {clock}"), paint.warn, Some(self.t("chat.processingTime"))));
                } else if let Some(ms) = run.last_run_ms {
                    let duration = time_format::format_duration(ms, locale, None);
                    if !duration.is_empty() {
                        items.push(("strip-duration", self.t("chat.elapsed").replace("{duration}", &duration),
                            paint.muted, Some(self.t("chat.lastRunDuration"))));
                    }
                }
                let speed = usage::format_speed(run.session_speed.rate);
                if run.session_speed.calls > 0 && !speed.is_empty() {
                    let label = self.t("chat.approxSpeed").replace("{speed}", &speed);
                    let tip = self.t("chat.averageSpeed").replace("{speed}", &speed)
                        .replace("{tokens}", &usage::format_tokens(run.session_speed.generated))
                        .replace("{duration}", &time_format::format_duration(run.session_speed.ms, locale, None))
                        .replace("{n}", &run.session_speed.calls.to_string());
                    items.push(("strip-speed", label, paint.text, Some(tip)));
                }
            }
            let cwd = if session.cwd.is_empty() { self.t("chat.noCwd") } else if let Some(home) = session.cwd.strip_prefix("/home/") {
                home.split_once('/').map_or_else(|| "~".to_string(), |(_, relative)| format!("~/{relative}"))
            } else if session.cwd.chars().count() > 42 {
                format!("…{}", session.cwd.chars().skip(session.cwd.chars().count() - 40).collect::<String>())
            } else { session.cwd.clone() };
            items.push(("strip-cwd", cwd, paint.dim, Some(session.cwd.clone())));
            if let Some(change) = self.runs.get(&session.id).and_then(|run| run.codebase.as_ref()) {
                items.push(("strip-codebase", change.label(self.zh()), paint.dim, None));
            }
            if let Some(run) = self.runs.get(&session.id).filter(|run| !run.queue.is_empty()) {
                let label = self.t("chat.queueCount").replace("{n}", &run.queue.len().to_string());
                items.push(("strip-queue", label, paint.warn, None));
            }
        }
        for (id, text, color, tip) in items {
            row.push(div().flex_shrink_0().text_color(rgb(paint.dim)).child("·").into_any_element());
            row.push(div().id(id).text_color(rgb(color)).whitespace_nowrap().overflow_hidden()
                .when(id == "strip-cwd", |chip| chip.min_w_0().flex_shrink().text_ellipsis())
                .when(id != "strip-cwd", |chip| chip.flex_shrink_0())
                .when(id == "strip-duration", |chip| chip.font_weight(FontWeight::SEMIBOLD))
                .when_some(tip.filter(|tip| !tip.is_empty()), |chip, tip| {
                    chip.tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(tip.clone())).into())
                }).child(text).into_any_element());
        }
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .px(px(28.))
            .pt(px(4.))
            .pb(px(8.))
            .w_full()
            .when(self.has_wallpaper(), |bar| bar.bg(self.wallpaper_surface(paint.side, 0xa6)))
            .overflow_hidden()
            .text_size(px(11.5))
            .font_family("Consolas")
            .children(row)
    }

    fn dynamic_button(&self, id: String, label: String, cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> AnyElement {
        let paint = self.paint();
        div().id(SharedString::from(id)).tab_index(0).px(px(9.)).py(px(5.)).rounded(px(7.))
            .border_1().border_color(rgb(paint.line)).cursor_pointer().text_size(px(12.))
            .child(label).on_click(cx.listener(move |shell, _, _, cx| action(shell, cx))).into_any_element()
    }

    fn plain(&self, text: &'static str) -> AnyElement {
        let paint = self.paint();
        div()
            .text_sm()
            .text_color(rgb(paint.text))
            .whitespace_normal()
            .child(text.to_string())
            .into_any_element()
    }

    fn plain_owned(&self, text: String) -> AnyElement {
        div()
            .text_sm()
            .whitespace_normal()
            .child(text)
            .into_any_element()
    }

    fn settings_page(&mut self, viewport: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let viewport_width = f32::from(viewport.width);
        let compact = viewport_width < 560.;
        let rail_width = if compact { 0. } else { (viewport_width * 0.235).clamp(136., 240.) };
        let page_padding = ((viewport_width - rail_width) * 0.025).clamp(8., 36.);
        self.settings_content_width = (viewport_width - rail_width - 2. * page_padding - 8.).max(0.);
        let nav_height = (f32::from(viewport.height) * 0.24).clamp(36., 136.);
        let nav = [
            (SettingsPanel::Profile, "personal", "profile"),
            (SettingsPanel::General, "personal", "general"),
            (SettingsPanel::Appearance, "personal", "appearance"),
            (SettingsPanel::Model, "personal", "model"),
            (SettingsPanel::Memory, "personal", "memory"),
            (SettingsPanel::Permissions, "security", "permissions"),
            (SettingsPanel::Privacy, "security", "privacy"),
            (SettingsPanel::Skills, "integrations", "skills"),
            (SettingsPanel::Plugins, "integrations", "plugins"),
            (SettingsPanel::Mcp, "integrations", "mcp"),
            (SettingsPanel::Automation, "integrations", "automation"),
            (SettingsPanel::About, "about", "about"),
        ];
        let query = self.settings_query.trim().to_lowercase();
        let mut items: Vec<AnyElement> = Vec::new();
        let mut visible_panels = Vec::new();
        let mut last_group = "";
        for (panel, group_key, label_key) in nav {
            let group = self.t(&format!("settings.group.{group_key}"));
            let label = self.t(&format!("settings.{label_key}"));
            if group_key != last_group {
                last_group = group_key;
                items.push(
                    div()
                        .flex_shrink_0()
                        .px(px(10.))
                        .pt(px(14.))
                        .pb(px(6.))
                        .min_h(px(28.))
                        .line_height(px(16.))
                        .text_size(px(11.))
                        .text_color(rgb(paint.dim))
                        .font_weight(FontWeight::BOLD)
                        .child(group.to_string())
                        .into_any_element(),
                );
            }
            if !query.is_empty() && !label.to_lowercase().contains(&query) { continue; }
            let on = self.settings_panel == panel;
            visible_panels.push((panel, items.len()));
            items.push(
                div()
                    .id(SharedString::from(format!("set-{label_key}")))
                    .flex_shrink_0()
                    .w_full()
                    .min_h(px(36.))
                    .px(px(12.))
                    .py(px(8.))
                    .line_height(px(20.))
                    .rounded(px(7.))
                    .text_size(px(13.))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .text_color(rgb(paint.muted))
                    .hover(|item| item.bg(rgb(paint.hover)).text_color(rgb(paint.text)))
                    .when(on, |item| item.bg(rgb(paint.hover)).text_color(rgb(paint.text)).font_weight(FontWeight(550.)))
                    .child(label.to_string())
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        window.focus(&shell.settings_nav_focus);
                        shell.select_settings_panel(panel, cx);
                    }))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_grow()
            .min_w_0()
            .min_h_0()
            .when(compact, |page| page.flex_col())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .min_w_0()
                    .min_h_0()
                    .when(compact, |nav| nav.w_full().border_b_1())
                    .when(!compact, |nav| nav.w(px(rail_width)).h_full().border_r_1())
                    .bg(self.wallpaper_surface(paint.bg, 0xaf))
                    .border_color(rgb(paint.line))
                    .child(div().flex().min_w_0().flex_shrink_0()
                        .when(compact, |header| header.items_center().gap(px(8.)).px(px(10.)).py(px(4.)))
                        .when(!compact, |header| header.flex_col().px(px(12.)).py(px(12.)).gap(px(8.)))
                    .child(
                        div()
                            .id("settings-back").tab_index(0)
                            .flex_shrink_0()
                            .px(px(if compact { 0. } else { 10. }))
                            .py(px(8.))
                            .rounded(px(8.))
                            .text_size(px(13.))
                            .text_color(rgb(paint.muted))
                            .cursor_pointer()
                            .child(self.t("settings.back"))
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.page = Page::Chat;
                                cx.notify();
                            })),
                    )
                    .child(div().min_w_0().when(compact, |search| search.flex_1())
                        .px(px(8.)).py(px(4.)).rounded(px(10.))
                        .border_1().border_color(rgb(paint.line)).bg(rgb(paint.card)).child(self.settings_search.clone())))
                    .child(
                        div().relative().min_h_0().min_w_0().w_full()
                            .when(compact, |nav| nav.h(px(nav_height)))
                            .when(!compact, |nav| nav.flex_1())
                            .child(div()
                            .id("settings-nav")
                            .size_full()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .overflow_y_scroll()
                            .scrollbar_width(px(8.))
                            .track_scroll(&self.settings_nav_scroll)
                            .track_focus(&self.settings_nav_focus)
                            .tab_stop(true)
                            .focus(|col| col.border_1().border_color(rgb(paint.line)))
                            .on_key_down(cx.listener(move |shell, event: &gpui::KeyDownEvent, _, cx| {
                                if visible_panels.is_empty() { return; }
                                let now = visible_panels.iter().position(|(panel, _)| *panel == shell.settings_panel);
                                let last = visible_panels.len() - 1;
                                let next = match event.keystroke.key.as_str() {
                                    "up" => now.map_or(last, |index| index.checked_sub(1).unwrap_or(last)),
                                    "down" => now.map_or(0, |index| (index + 1) % visible_panels.len()),
                                    "home" => 0,
                                    "end" => last,
                                    _ => return,
                                };
                                let (panel, row) = visible_panels[next];
                                shell.select_settings_panel(panel, cx);
                                shell.settings_nav_scroll.scroll_to_item(row);
                                cx.stop_propagation();
                            }))
                            .px_2()
                            .pb_3()
                            .children(items))
                            .child(self.vertical_scrollbar(ScrollArea::SettingsNav, &self.settings_nav_scroll, cx)),
                    ),
            )
            .child(self.settings_body(page_padding, cx))
    }

    fn select_settings_panel(&mut self, panel: SettingsPanel, cx: &mut Context<Self>) {
        self.choice_open = None;
        if self.settings_panel != panel { self.settings_body_scroll.set_offset(point(px(0.), px(0.))); }
        self.settings_panel = panel;
        match panel {
            SettingsPanel::Memory => { self.refresh_memory(); }
            SettingsPanel::Skills => self.refresh_skills(),
            SettingsPanel::Mcp if !self.cli_loading => self.load_mcp(),
            SettingsPanel::Plugins if !self.cli_loading => self.load_plugins(false),
            SettingsPanel::Automation if !self.hooks_loading => self.load_hooks(),
            SettingsPanel::Profile | SettingsPanel::Privacy => self.account = cli::read_profile(),
            _ => {}
        }
        cx.notify();
    }

    fn settings_body(&self, page_padding: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.paint();
        let mut rows: Vec<AnyElement> = Vec::new();
        match self.settings_panel {
            SettingsPanel::Profile => self.profile_rows(&mut rows, self.settings_content_width, cx),
            SettingsPanel::General => self.general_rows(&mut rows, cx),
            SettingsPanel::Appearance => self.appearance_rows(&mut rows, cx),
            SettingsPanel::Model => self.model_settings_rows(&mut rows, cx),
            SettingsPanel::Memory => self.memory_settings_rows(&mut rows, cx),
            SettingsPanel::Privacy => {
                rows.push(self.setting_title(&self.t("settings.privacy")));
                rows.push(self.setting_lead(&self.t("settings.privacyLead")));
                let status = match self.account.coding_retention_opt_out {
                    _ if self.cli_loading => self.t("update.checking"),
                    Some(true) => self.t("settings.privacyOn"),
                    Some(false) => self.t("settings.privacyOff"),
                    None => self.t("settings.privacyUnknown"),
                };
                rows.push(self.settings_card(Some(self.t("settings.privacyMode")), vec![
                    self.settings_row(self.t("settings.privacyStatus"), status, div().into_any_element()),
                    div().px(px(22.)).pt(px(12.)).pb(px(20.)).text_size(px(12.5)).line_height(relative(1.4))
                        .text_color(rgb(paint.muted)).child(self.t("settings.privacyBody")).into_any_element(),
                ]));
            }
            SettingsPanel::Permissions => self.permission_settings_rows(&mut rows, cx),
            SettingsPanel::Skills => self.skills_settings_rows(&mut rows, cx),
            SettingsPanel::Plugins => self.plugins_settings_rows(&mut rows, cx),
            SettingsPanel::Mcp => self.mcp_rows(&mut rows, cx),
            SettingsPanel::Automation => self.automation_rows(&mut rows, cx),
            SettingsPanel::About => self.about_rows(&mut rows, cx),
        }
        div().relative().flex_1().min_w_0().min_h_0().child(div()
            .id("settings-main")
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.settings_body_scroll)
            .scrollbar_width(px(8.))
            .px(px(page_padding))
            .pt(px(28.)).pb(px(40.))
            .bg(self.wallpaper_surface(paint.bg, 0x40))
            .child(div().debug_selector(|| "settings-content".into()).flex().flex_col()
                .flex_shrink_0().min_w_0().w_full().gap(px(12.))
                .children(rows).child(self.settings_footer(cx))))
            .child(self.vertical_scrollbar(ScrollArea::Settings, &self.settings_body_scroll, cx))
    }

    fn profile_stack(&self, title: &str, value: &str) -> AnyElement {
        let paint = self.paint();
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(px(3.))
            .px(px(18.))
            .py(px(12.))
            .child(
                div()
                    .min_w_0()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .debug_selector(|| format!("profile-value-{title}"))
                    .min_w_0()
                    .text_size(px(12.5))
                    .line_height(px(20.))
                    .text_color(rgb(paint.muted))
                    .whitespace_normal()
                    .child(value.to_string()),
            )
            .into_any_element()
    }

    fn usage_kpis(&self) -> AnyElement {
        let paint = self.paint();
        let today_key = usage::shanghai_today();
        let (sum, peak, today) = if let Some(usage) = &self.settings.usage {
            let (sum, peak) = if usage.history.is_empty() {
                (None, None)
            } else {
                let (sum, peak) = usage::history_totals(&usage.history);
                (Some(sum), Some(peak))
            };
            let today = usage
                .history
                .get(&today_key)
                .copied()
                .filter(|value| value.is_finite())
                .or(usage.daily_tokens);
            (sum, peak, today)
        } else {
            (None, None, None)
        };
        let kpi = |value: Option<f64>, key: &'static str| {
            div()
                .flex()
                .flex_1()
                .flex_col()
                .flex_basis(px(118.))
                .gap(px(2.))
                .min_w(px(88.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(rgb(paint.pre))
                .child(
                    div()
                        .id(key)
                        .text_size(px(18.))
                        .line_height(px(26.))
                        .font_weight(FontWeight(650.))
                        .text_color(rgb(paint.text))
                        .child(value.map(usage::format_tokens).unwrap_or_else(|| "—".into()))
                        .when_some(value.and_then(usage::token_hover), |number, detail| {
                            number.tooltip(move |_, cx| cx.new(|_| library_pages::PathTooltip(detail.clone())).into())
                        }),
                )
                .child(div().text_size(px(12.)).text_color(rgb(paint.muted)).child(self.t(key)))
        };
        div()
            .flex()
            .flex_wrap()
            .w_full()
            .gap(px(12.))
            .child(kpi(sum, "usage.sum"))
            .child(kpi(peak, "usage.peak"))
            .child(kpi(today, "usage.today"))
            .into_any_element()
    }

    fn persist_nickname(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let name = self.nickname_input.read(cx).text().trim().to_owned();
        if name != self.settings.nickname {
            desktop::save_nickname(&name)?;
            self.settings.nickname = name;
        }
        Ok(())
    }

    fn nickname_row(&self) -> AnyElement {
        let paint = self.paint();
        let input = div().debug_selector(|| "profile-nickname".into())
            .w(px(self.settings_control_width(240.))).min_w_0().min_h(px(32.)).px(px(8.))
            .flex().items_center().rounded(px(8.))
            .border_1().border_color(rgb(paint.line)).bg(rgb(paint.card))
            .child(self.nickname_input.clone()).into_any_element();
        self.settings_row(self.t("settings.profileNick"), self.t("settings.profileNickDesc"), input)
    }

    fn avatar_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let path = self.settings.profile_avatar.clone();
        let has_file = !path.is_empty() && Path::new(&path).is_file();
        let actions = div().flex().flex_wrap().items_center().gap(px(8.))
            .when(has_file, |row| row.child(img(PathBuf::from(&path)).size(px(32.)).rounded_full().object_fit(ObjectFit::Cover)))
            .child(self.page_button("set-avatar-pick", self.t("settings.profileAvatarPick"), false, cx, |shell, cx| {
                let Some(src) = desktop::pick_avatar_file() else { return; };
                match desktop::install_avatar(&src) {
                    Ok(saved) => shell.settings.profile_avatar = saved,
                    Err(err) => shell.settings_message = Err(err),
                }
                cx.notify();
            }))
            .child(self.page_button("set-avatar-clear", self.t("settings.profileAvatarClear"), false, cx, |shell, cx| {
                let current = shell.settings.profile_avatar.clone();
                match desktop::clear_avatar(&current) {
                    Ok(()) => shell.settings.profile_avatar.clear(),
                    Err(err) => shell.settings_message = Err(err),
                }
                cx.notify();
            })).into_any_element();
        self.settings_row(self.t("settings.profileAvatar"), self.t("settings.profileAvatarDesc"), actions)
    }

    fn insert_composer_prefix(&mut self, prefix: &str, cx: &mut Context<Self>) {
        self.page = Page::Chat;
        if self.active_id.is_none() {
            self.status = Notice::Key("run.goalFirst");
            cx.notify(); return;
        }
        self.put_composer(prefix.to_string(), cx);
        self.composer_focus_pending = true;
        cx.notify();
    }

    fn setting_title(&self, text: &str) -> AnyElement {
        div()
            .debug_selector(|| text.to_owned())
            .text_size(px(24.))
            .line_height(px(33.))
            .font_weight(FontWeight::BOLD)
            .child(text.to_string())
            .into_any_element()
    }

    fn setting_lead(&self, text: &str) -> AnyElement {
        let paint = self.paint();
        div()
            .mb(px(16.))
            .text_size(px(13.5))
            .line_height(px(21.))
            .text_color(rgb(paint.muted))
            .whitespace_normal()
            .child(text.to_string())
            .into_any_element()
    }

    fn setting_line(&self, title: &str, desc: &str, value: &str) -> AnyElement {
        let paint = self.paint();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .py_2()
            .border_b_1()
            .border_color(rgb(paint.line))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_grow()
                    .child(div().text_size(px(13.5)).child(title.to_string()))
                    .when(!desc.is_empty(), |col| {
                        let desc = desc.to_string();
                        col.child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(paint.muted))
                                .whitespace_normal()
                                .child(desc),
                        )
                    }),
            )
            .when(!value.is_empty(), |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.))
                        .text_color(rgb(paint.text))
                        .child(value.to_string()),
                )
            })
            .into_any_element()
    }

    fn change_display_setting(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        if let Err(error) = desktop::save_display_setting_to(&self.display_settings_path, key, value.into()) {
            self.settings_message = Err(format!("设置保存失败：{error}"));
            cx.notify();
            return;
        }
        match key {
            "locale" => {
                self.settings.locale = value.to_string();
                if let Some(menu) = &self.window_menu { menu.set_locale(value); }
                for (input, key) in [(self.search.clone(), "nav.searchPh"), (self.settings_search.clone(), "settings.searchPh"),
                    (self.plugin_spec.clone(), "page.plugins.installPh"),
                    (self.settings_plugin_spec.clone(), "settings.pluginInstallPh"),
                    (self.mcp_name.clone(), "settings.mcpNamePh"), (self.mcp_command.clone(), "settings.mcpCmdPh")] {
                    let placeholder = self.t(key);
                    input.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
                }
            }
            "theme" => self.settings.theme = value.to_string(),
            "nativeWorkspaceTheme" => {
                self.settings.workspace_theme = WorkspaceTheme::from_id(value);
                self.workspace_view = Default::default();
                self.thread_layout.get_mut().reset();
                self.refresh_workspace_color_inputs(cx);
                self.settings_message = Ok(Notice::Key("settings.saved"));
            }
            "palette" => self.settings.palette = value.to_string(),
            "density" => self.settings.density = value.to_string(),
            "wallpaper" => self.settings.wallpaper = value.to_string(),
            "appIcon" => self.settings.app_icon = value.to_string(),
            _ => {}
        }
        if let Some(tray) = &self.tray { tray.set_options(self.settings.general.close_to_tray, self.settings.general.minimize_to_tray, self.zh()); }
        cx.notify();
    }

    fn change_proxy(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let url = self.proxy_input.read(cx).text().trim().to_string();
        match desktop::save_proxy(enabled, &url) {
            Ok(()) => { self.settings.proxy_enabled = enabled; self.settings.proxy_url = url; }
            Err(error) => self.settings_message = Err(format!("代理设置保存失败：{error}")),
        }
        cx.notify();
    }

    fn menu_layer(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(menu) = &self.menu else {
            return Vec::new();
        };
        let paint = self.paint();
        let at = menu.at;
        let mut items: Vec<(String, String, bool)> = Vec::new();
        match &menu.kind {
            MenuKind::Tab(_) => {
                for (action, key) in [
                    ("tab-close-current", "nav.closeTab"),
                    ("tab-close-others", "nav.closeOtherTabs"),
                    ("tab-close-left", "nav.closeLeftTabs"),
                    ("tab-close-right", "nav.closeRightTabs"),
                    ("tab-close-project", "nav.closeProjectTabs"),
                    ("tab-close-all", "nav.closeAllTabs"),
                ] {
                    items.push((action.into(), self.t(key), false));
                }
            }
            MenuKind::Input(_) => {
                for (action, zh, en) in [("undo", "撤销", "Undo"), ("redo", "重做", "Redo"), ("cut", "剪切", "Cut"),
                    ("copy", "复制", "Copy"), ("paste", "粘贴", "Paste"), ("select-all", "全选", "Select All")] {
                    items.push((action.into(), if self.zh() { zh } else { en }.into(), false));
                }
            }
            MenuKind::Text(text) => {
                if !text.trim().is_empty() {
                    items.push(("copy-selection".into(), if self.zh() { "复制" } else { "Copy" }.into(), false));
                    items.push(("insert-selection".into(), if self.zh() { "复制并粘贴到输入框" } else { "Copy & paste into composer" }.into(), false));
                } else {
                    items.push(("paste-composer".into(), if self.zh() { "粘贴到输入框" } else { "Paste into composer" }.into(), false));
                }
            }
            MenuKind::PreviewText(_) => {
                items.push(("copy-selection".into(), self.t("preview.copySelection"), false));
            }
            MenuKind::File(..) => {
                for (action, zh, en) in [
                    ("view", "查看文件内容", "View file contents"),
                    ("open", "打开（默认程序）", "Open (default app)"),
                    ("reveal", "在文件夹中显示", "Show in folder"),
                    ("copy-path", "复制完整路径", "Copy full path"),
                ] {
                    items.push((action.into(), if self.zh() { zh } else { en }.into(), false));
                }
            }
            MenuKind::WebLink(_, text) => {
                items.push(("open-link".into(), self.t("chat.openLink"), false));
                #[cfg(windows)]
                items.push(("choose-browser".into(), self.t("chat.chooseBrowser"), false));
                items.push(("copy-link".into(), self.t("chat.copyLink"), false));
                if !text.is_empty() {
                    items.push(("copy-selection".into(), self.t("preview.copySelection"), false));
                }
            }
            MenuKind::Session(id) => {
                let pinned = self.settings.pinned.iter().any(|item| item == id);
                let archived = self.settings.archived.contains(id);
                items.push(("pin".into(), if pinned { "取消置顶" } else { "置顶" }.into(), false));
                items.push(("rename".into(), "重命名".into(), false));
                items.push(("copy-md".into(), "复制 Markdown".into(), false));
                items.push(("export".into(), "导出到文件…".into(), false));
                items.push(("call".into(), "调用此会话".into(), false));
                items.push(("copy-id".into(), "复制会话 ID".into(), false));
                items.push(("copy-title".into(), "复制标题".into(), false));
                items.push(("copy-cwd".into(), "复制工作目录".into(), false));
                items.push(("reveal".into(), "在文件夹中显示".into(), false));
                items.push(("archive".into(), if archived { "取消归档" } else { "归档" }.into(), false));
                items.push(("delete".into(), "删除".into(), true));
                items.push(("add-dir".into(), "新增工作目录".into(), false));
            }
            MenuKind::Project(key) => {
                items.push(("rename".into(), "重命名".into(), false));
                items.push(("add-dir".into(), "新增目录".into(), false));
                let dirs = self.project_dirs(key);
                if dirs.is_empty() {
                    items.push(("open-0".into(), "打开目录".into(), false));
                } else if dirs.len() == 1 {
                    items.push(("open-0".into(), "打开目录".into(), false));
                } else {
                    for (index, dir) in dirs.iter().enumerate() {
                        let base = Path::new(dir)
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| dir.clone());
                        items.push((format!("open-{index}"), format!("打开目录 · {base}"), false));
                    }
                }
            }
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for (act, label, danger) in items {
            if act == "delete" || act.starts_with("open-") && rows.iter().count() > 0 && act == "open-0" {
                // separator is drawn before the first open item and before delete
            }
            if act == "delete" || act == "open-0" {
                rows.push(div().h(px(1.)).bg(rgb(paint.line)).into_any_element());
            }
            let enabled = match &menu.kind {
                MenuKind::Tab(id) => !self.tab_close_targets(id, &act).is_empty(),
                _ => true,
            };
            rows.push(
                div()
                    .id(SharedString::from(format!("menu-{act}")))
                    .debug_selector(|| format!("menu-{act}"))
                    .px(px(12.))
                    .py(px(7.))
                    .text_size(px(13.))
                    .text_color(rgb(if !enabled { paint.dim } else if danger { paint.err } else { paint.text }))
                    .when(enabled, |row| row.cursor_pointer().hover(|row| row.bg(rgb(paint.hover))))
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |shell, _, window, cx| {
                            if enabled { shell.run_menu(&act, window, cx); }
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element(),
            );
        }
        let card = div()
            .flex()
            .flex_col()
            .min_w(px(196.))
            .py_1()
            .rounded(px(10.))
            .bg(rgb(paint.card))
            .border_1()
            .border_color(rgb(paint.line))
            .children(rows);
        vec![anchored().position(at).snap_to_window().child(card).into_any_element()]
    }

    fn project_dirs(&self, key: &str) -> Vec<String> {
        if let Some(project) = self.settings.projects.iter().find(|project| project.id == key) {
            return project.dirs.clone();
        }
        if Path::new(key).is_dir() {
            vec![key.to_string()]
        } else {
            Vec::new()
        }
    }

    fn run_menu(&mut self, act: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        match menu.kind {
            MenuKind::Tab(id) => self.close_tabs(&self.tab_close_targets(&id, act), cx),
            MenuKind::Input(input) => input.update(cx, |input, cx| input.context_action(act, window, cx)),
            MenuKind::Text(text) => match act {
                "copy-selection" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)),
                "insert-selection" => {
                    if self.active_id.is_some() && self.page == Page::Chat {
                        self.composer.update(cx, |input, cx| { input.insert_text(&text, cx); window.focus(&input.focus_handle); });
                    }
                }
                "paste-composer" if self.active_id.is_some() && self.page == Page::Chat => {
                    self.composer.update(cx, |input, cx| input.context_action("paste", window, cx));
                }
                _ => {},
            },
            MenuKind::PreviewText(text) => if act == "copy-selection" {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            },
            MenuKind::File(path, edits) => self.open_file_with_action(path, edits, file_sheet::FileAction::from_menu(act), cx),
            MenuKind::WebLink(url, text) => match act {
                "open-link" if markdown::is_http_url(&url) => cx.open_url(&url),
                #[cfg(windows)]
                "choose-browser" if markdown::is_http_url(&url) => {
                    if !text_selection::choose_browser(&url, window) {
                        self.status = Notice::Key("chat.chooseBrowserFailed");
                    }
                }
                "copy-link" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.to_string())),
                "copy-selection" => cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)),
                _ => {}
            },
            MenuKind::Session(id) => self.run_session_menu(&id, act, cx),
            MenuKind::Project(key) => self.run_project_menu(&key, act, cx),
        }
        cx.notify();
    }

    fn run_session_menu(&mut self, id: &str, act: &str, cx: &mut Context<Self>) {
        let session = self.sessions.iter().find(|session| session.id == id).cloned();
        let Some(session) = session else {
            self.status = Notice::Key("run.missing");
            return;
        };
        match act {
            "copy-id" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(id.into())); self.status = Notice::Key("run.copiedId");
            }
            "copy-title" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(session.title)); self.status = Notice::Key("run.copiedTitle");
            }
            "copy-cwd" => {
                self.status = if session.cwd.is_empty() {
                    Notice::Key("run.noCwd")
                } else {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(session.cwd)); Notice::Key("run.copiedCwd")
                };
            }
            "copy-md" => self.copy_session_markdown(&session, cx),
            "reveal" => {
                self.status = if reveal_path(&session.dir) {
                    Notice::Key("run.revealed")
                } else {
                    Notice::Key("run.missingDir")
                };
            }
            "call" => {
                if self.active_id.as_deref() == Some(id) {
                    self.status = Notice::Key("run.noSelfCall");
                } else if self.active_id.is_none() {
                    self.status = Notice::Key("run.openFirst");
                } else {
                    let prefix = format!("/call {id} ");
                    self.composer.update(cx, |input, cx| input.set_text(&prefix, cx));
                    self.status = Notice::Key("run.callPrompt");
                }
            }
            "pin" => self.toggle_pin(id),
            "archive" => self.toggle_archive(id),
            "rename" => {
                self.open_dialog(DialogAction::RenameSession(id.into(), session.title.clone()), cx);
            }
            "delete" => self.open_dialog(DialogAction::DeleteSession(id.into(), session.title.clone()), cx),
            "export" => self.export_session(id, cx),
            "add-dir" => self.pick_dir_for_session(&session),
            _ => {}
        }
    }

    fn run_project_menu(&mut self, key: &str, act: &str, _cx: &mut Context<Self>) {
        if act.starts_with("open-") {
            let index: usize = act.trim_start_matches("open-").parse().unwrap_or(0);
            let dirs = self.project_dirs(key);
            if let Some(dir) = dirs.get(index) {
                self.status = if open_dir(Path::new(dir)) {
                    Notice::Key("run.dirOpened")
                } else {
                    Notice::Key("run.openDirFail")
                };
            }
            return;
        }
        if act == "rename" {
            let name = self
                .settings
                .projects
                .iter()
                .find(|project| project.id == key)
                .map(|project| project.name.clone())
                .unwrap_or_else(|| {
                    Path::new(key)
                        .file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_else(|| key.to_string())
                });
            self.open_dialog(DialogAction::RenameProject(key.to_string(), name), _cx);
            return;
        }
        if act == "add-dir" {
            let name = self
                .settings
                .projects
                .iter()
                .find(|project| project.id == key)
                .map(|project| project.name.clone())
                .unwrap_or_default();
            self.dir_target = Some(DirTarget {
                key: key.to_string(),
                name,
                session_ids: self.sessions_for_key(key),
            });
            let tx = self.event_tx.clone();
            self.status = Notice::Key("run.chooseDir");
            std::thread::spawn(move || {
                let path = acp::pick_directory().unwrap_or_default();
                let _ = tx.send(LiveEvent::DirPicked(path));
            });
            return;
        }
        self.status = Notice::Key("run.unavailableAction");
    }

    fn toggle_pin(&mut self, id: &str) {
        let mut pinned = self.settings.pinned.clone();
        let mut archived: Vec<String> = self.settings.archived.iter().cloned().collect();
        archived.sort();
        let now_pinned = if let Some(index) = pinned.iter().position(|item| item == id) {
            pinned.remove(index);
            false
        } else {
            pinned.push(id.to_string());
            archived.retain(|item| item != id);
            true
        };
        self.write_flags(pinned, archived, if now_pinned { "run.pinned" } else { "run.unpinned" });
    }

    fn toggle_archive(&mut self, id: &str) {
        let mut pinned = self.settings.pinned.clone();
        let mut archived: Vec<String> = self.settings.archived.iter().cloned().collect();
        archived.sort();
        let now_archived = if let Some(index) = archived.iter().position(|item| item == id) {
            archived.remove(index);
            false
        } else {
            archived.push(id.to_string());
            pinned.retain(|item| item != id);
            true
        };
        self.write_flags(pinned, archived, if now_archived { "run.archived" } else { "run.unarchived" });
    }

    fn write_flags(&mut self, pinned: Vec<String>, archived: Vec<String>, done: &'static str) {
        match desktop::save_session_flags(&pinned, &archived) {
            Ok(()) => {
                self.settings.pinned = pinned;
                self.settings.archived = archived.into_iter().collect();
                self.status = Notice::Key(done);
            }
            Err(err) => self.status = Notice::Fields("run.writeError", vec![("error", err.to_string())]),
        }
    }

    fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        self.cancel_session_calls(id, cx);
        if self.rewinding_sessions.contains(id) { return Err("正在撤回，请稍后再删除".into()); }
        let active = self.active_id.as_deref() == Some(id);
        if active { self.stop_active_run(cx); }
        if let Some(mut run) = self.runs.remove(id) {
            if !active { run.cancel_runtime(); }
            if let Some(worker) = run.worker { let _ = worker.join(); }
        }
        self.pending_delete = None;
        match sessions::delete_session(id) {
            Ok(()) => {
                self.settings.pinned.retain(|item| item != id);
                self.settings.archived.remove(id);
                self.settings.session_projects.remove(id);
                let pinned = self.settings.pinned.clone();
                let archived: Vec<String> = self.settings.archived.iter().cloned().collect();
                let _ = desktop::save_session_flags(&pinned, &archived);
                self.open_tabs.retain(|tab| tab != id);
                if self.active_id.as_deref() == Some(id) {
                    self.active_id = None;
                    self.lines.clear();
                }
                self.sessions.retain(|session| session.id != id);
                self.drafts.remove(id); self.dirty_drafts.remove(id); self.draft_images.remove(id); self.draft_files.remove(id);
                self.expanded_messages.retain(|(session, _)| session != id);
                if self.active_id.is_none() {
                    self.pending_images.clear(); self.pending_files.clear();
                    if let Some(next) = self.open_tabs.first().cloned() { self.open_session(&next, cx); }
                    else { self.put_composer(String::new(), cx); }
                }
                self.persist_navigation();
                self.status = Notice::Key("run.deleted");
                Ok(())
            }
            Err(err) => Err(format!("没有删掉：{err}")),
        }
    }

    fn copy_session_markdown(&mut self, session: &SessionRow, cx: &mut Context<Self>) {
        if self.rewinding_sessions.contains(&session.id) {
            self.status = Notice::Key("run.rewinding");
        } else {
            let markdown = session_markdown(session);
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
            self.status = Notice::Key("run.copiedMd");
        }
        cx.notify();
    }

    fn export_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.rewinding_sessions.contains(id) {
            self.status = Notice::Key("run.rewinding");
            cx.notify();
            return;
        }
        if self.cli.path.is_empty() {
            self.status = Notice::Key("run.missingCli");
            cx.notify();
            return;
        }
        let dir = self.sessions.iter().find(|session| session.id == id)
            .map(|session| PathBuf::from(&session.cwd)).filter(|dir| dir.is_dir())
            .unwrap_or_else(crate::paths::home_dir);
        let short: String = id.chars().take(8).collect();
        let picker = cx.prompt_for_new_path(&dir, Some(&format!("grok-session-{short}.md")));
        let cli = PathBuf::from(&self.cli.path);
        let session = id.to_string();
        let tx = self.event_tx.clone();
        cx.spawn(async move |shell, cx| {
            let dest = match picker.await {
                Ok(Ok(Some(dest))) => dest,
                Ok(Err(error)) => {
                    let _ = shell.update(cx, |shell, cx| {
                        shell.status = Notice::Fields("run.exportError", vec![("error", error.to_string())]);
                        cx.notify();
                    });
                    return;
                }
                _ => return,
            };
            let ready = shell.update(cx, |shell, cx| {
                let ready = !shell.rewinding_sessions.contains(&session);
                shell.status = Notice::Key(if ready { "run.exporting" } else { "run.rewinding" });
                cx.notify();
                ready
            }).unwrap_or(false);
            if !ready { return; }
            std::thread::spawn(move || {
                let note = match acp::export_markdown(&cli, &session, &dest) {
                    Ok(()) => Notice::Fields("run.exported", vec![("path", dest.display().to_string())]),
                    Err(error) => Notice::Fields("run.exportError", vec![("error", error)]),
                };
                let _ = tx.send(LiveEvent::Note(note));
            });
        }).detach();
    }

    fn pick_dir_for_session(&mut self, session: &SessionRow) {
        let key = sidebar_project_key(session, &self.settings.projects, &self.settings.session_projects);
        let name = sidebar_project_name(session, &self.settings.projects, &self.settings.session_projects);
        self.dir_target = Some(DirTarget {
            key,
            name,
            session_ids: vec![session.id.clone()],
        });
        let tx = self.event_tx.clone();
        self.status = Notice::Key("run.chooseDir");
        std::thread::spawn(move || {
            let path = acp::pick_directory().unwrap_or_default();
            let _ = tx.send(LiveEvent::DirPicked(path));
        });
    }
}

fn loaded_work(dir: Option<&Path>) -> (Vec<PlanEntry>, Option<GoalInfo>, Vec<SubagentCard>) {
    let Some(dir) = dir else {
        return (Vec::new(), None, Vec::new());
    };
    (work::load_plan(dir), work::load_goal(dir), work::load_subagents(dir))
}

fn session_markdown(session: &SessionRow) -> String {
    let history = history::load_all_history(&session.dir);
    // An automatic title can still reflect the only message just withdrawn.
    if history.lines.iter().all(|line| line.role == Role::MediaGallery) { return String::new(); }
    let mut out = format!("# {}", session.title);
    for line in history.lines {
        let role = match line.role {
            Role::User => "你",
            Role::Assistant => "Grok",
            Role::Thought => "思考",
            Role::Tool => "工具",
            Role::System => "系统",
            Role::MediaGallery => continue,
        };
        out.push_str(&format!("\n\n## {role}"));
        let body = markdown::compact_blank_lines(&line.body);
        if !body.is_empty() {
            out.push('\n');
            out.push_str(&body);
        }
    }
    out.push('\n');
    out
}

fn reveal_path(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .is_ok()
}

fn open_dir(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    std::process::Command::new("explorer.exe").arg(path).spawn().is_ok()
}

fn luminance(rgb: u32) -> f32 {
    static CHANNEL_LUMINANCE: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let table = CHANNEL_LUMINANCE.get_or_init(|| std::array::from_fn(|index| {
        let channel = index as f32 / 255.;
        if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
    }));
    0.2126 * table[(rgb >> 16) as usize] + 0.7152 * table[((rgb >> 8) & 255) as usize] + 0.0722 * table[(rgb & 255) as usize]
}

fn contrast_ratio(first: f32, second: f32) -> f32 {
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

fn readable_text_color<const N: usize>(color: u32, surfaces: [u32; N], dark: bool) -> u32 {
    let backgrounds = surfaces.map(luminance);
    let shade = if dark { 255 } else { 0 };
    for step in 0..=16 {
        let channel = |shift: u32| (((color >> shift) & 255) * (16 - step) + shade * step) / 16;
        let candidate = (channel(16) << 16) | (channel(8) << 8) | channel(0);
        let light = luminance(candidate);
        if backgrounds.iter().all(|&bg| contrast_ratio(light, bg) >= 4.5) { return candidate; }
    }
    if dark { 0xffffff } else { 0 }
}

fn paint_palette(theme: &str, palette: &str) -> Paint {
    let dark = theme == "dark";
    let (bg, side, text, muted, dim, line, card, active, hover, ink, on_ink, pre) = match (palette, dark) {
        ("stone", false) => (0xf4f4f5, 0xececee, 0x18181b, 0x52525b, 0x71717a, 0xd4d4d8, 0xffffff, 0xd4d4d8, 0xe4e4e7, 0x18181b, 0xfafafa, 0xf4f4f5),
        ("stone", true) => (0x09090b, 0x0c0c0f, 0xfafafa, 0xa1a1aa, 0x71717a, 0x27272f, 0x141418, 0x24242c, 0x1c1c22, 0xe4e4e7, 0x09090b, 0x0a0a0c),
        ("ink", false) => (0xfafafa, 0xf3f3f3, 0x111111, 0x555555, 0x777777, 0xdcdcdc, 0xffffff, 0xe4e4e4, 0xececec, 0x111111, 0xffffff, 0xf5f5f5),
        ("ink", true) => (0x0a0a0a, 0x0d0d0d, 0xf5f5f5, 0xa8a8a8, 0x7a7a7a, 0x2a2a2a, 0x161616, 0x242424, 0x1c1c1c, 0xf5f5f5, 0x0a0a0a, 0x080808),
        ("sage", false) => (0xf3f4ee, 0xe8eadf, 0x2c3326, 0x5c6454, 0x7a8270, 0xc8ceba, 0xfafaf6, 0xd0d6c2, 0xdde1d2, 0x3d4a36, 0xfafaf6, 0xeef0e6),
        ("sage", true) => (0x141611, 0x171910, 0xe8eedc, 0xb0b8a0, 0x848c74, 0x3a4032, 0x1e221a, 0x33392b, 0x2a2f24, 0xc4d0a8, 0x141611, 0x10120e),
        ("dusk", false) => (0xf0f3f7, 0xe4eaf1, 0x1e293b, 0x4b5b70, 0x6b7a8d, 0xc5d0dc, 0xf7f9fc, 0xc8d4e2, 0xd7e0ea, 0x334155, 0xf7f9fc, 0xe8eef5),
        ("dusk", true) => (0x0c1220, 0x0e1624, 0xe8eef6, 0x9aacc4, 0x6e829c, 0x2a3c56, 0x162033, 0x24344c, 0x1c2a40, 0xb8cce4, 0x0c1220, 0x0a101c),
        ("clay", false) => (0xf7f1ea, 0xefe4d8, 0x3b2f27, 0x6e5c4e, 0x8a7464, 0xd4c2ae, 0xfdf8f2, 0xdccab6, 0xe6d8c8, 0x7c4a2d, 0xfdf8f2, 0xf3e9dc),
        ("clay", true) => (0x1a1410, 0x1c1612, 0xf0e4d4, 0xc4a890, 0x8e7460, 0x46382c, 0x261e18, 0x3c3026, 0x322820, 0xd4b090, 0x1a1410, 0x140f0c),
        (_, true) => (0x14110e, 0x181410, 0xf3ece4, 0xb8aea2, 0x8a8074, 0x3a322a, 0x1f1a16, 0x322b24, 0x2a241e, 0xe8d9c8, 0x14110e, 0x100e0b),
        _ => (0xf6f4ef, 0xefeae2, 0x1c1915, 0x5c574e, 0x7a7468, 0xd4cdc0, 0xfffcf7, 0xddd6c8, 0xe8e2d6, 0x1c1915, 0xfffcf7, 0xf3efe6),
    };
    Paint {
        bg,
        side,
        text,
        muted: readable_text_color(muted, [active, hover], dark),
        dim: readable_text_color(dim, [bg, side, card], dark),
        line,
        link: match (palette, dark) {
            ("stone", true) => 0xc4c4cc,
            ("ink", false) => 0x111111,
            ("ink", true) => 0xe8e8e8,
            ("sage", false) => 0x3d5a3a,
            ("sage", true) => 0xc4d0a8,
            ("dusk", true) => 0xb8cce4,
            ("clay", false) => 0x7c4a2d,
            ("clay", true) => 0xd4b090,
            (_, true) => 0xd6c4a8,
            (_, false) => 0x1d4ed8,
        },
        card,
        active,
        hover,
        ink,
        on_ink,
        ok: if dark { 0x7dcea0 } else { 0x3d6b4f },
        bubble: mix_color(bg, active, if dark { 75 } else { 42 }),
        bubble_line: mix_color(bg, line, if dark { 95 } else { 65 }),
        elev: card,
        warn: if dark { 0xfbbf24 } else { 0x8a5a20 },
        err: if dark { 0xfb7185 } else { 0xa33b32 },
        pre,
    }
}

fn pending_image_file(path: &Path) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let image = matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff"
    );
    image && path.is_file()
}

fn access_label(mode: &str, zh: bool) -> &'static str {
    match mode {
        "safe" => {
            if zh {
                "审批"
            } else {
                "Approval"
            }
        }
        "balanced" => {
            if zh {
                "智能"
            } else {
                "Balanced"
            }
        }
        _ => {
            if zh {
                "完全访问"
            } else {
                "Full access"
            }
        }
    }
}

fn fnv64(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^ (text.len() as u64)
}

fn pretty_model(id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    let mapped = match id {
        "grok-4.7-build-fast" | "grok-4.7-fast" => Some("Grok 4.7 Fast"),
        "grok-4.7" | "grok-4-7" => Some("Grok 4.7"),
        "grok-4.6" | "grok-4-6" => Some("Grok 4.6"),
        "grok-4.5" | "grok-4-5" => Some("Grok 4.5"),
        "grok-4" => Some("Grok 4"),
        "grok-3" => Some("Grok 3"),
        _ => None,
    };
    if let Some(name) = mapped {
        return name.to_string();
    }
    let mut name = if let Some(rest) = id.strip_prefix("grok-") {
        format!("Grok {rest}")
    } else if let Some(rest) = id.strip_prefix("grok") {
        format!("Grok {rest}")
    } else {
        id.to_string()
    };
    name = name.replace(['-', '_'], " ");
    let parts: Vec<&str> = name.split_whitespace().collect();
    let mut out = parts.join(" ");
    if parts.len() >= 3
        && parts[0].eq_ignore_ascii_case("Grok")
        && parts[1].chars().all(|ch| ch.is_ascii_digit())
        && parts[2].chars().all(|ch| ch.is_ascii_digit())
    {
        out = format!("Grok {}.{}", parts[1], parts[2]);
        if parts.len() > 3 {
            out.push(' ');
            out.push_str(&parts[3..].join(" "));
        }
    }
    out
}

fn effort_rank(id: &str) -> usize {
    match id {
        "none" => 0,
        "minimal" => 1,
        "low" => 2,
        "medium" => 3,
        "high" => 4,
        "xhigh" => 5,
        "max" => 6,
        _ => 7,
    }
}

fn pretty_effort(id: &str) -> String {
    let key = id.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    let key = if key == "extra_high" || key == "extrahigh" {
        "xhigh".to_string()
    } else {
        key
    };
    match key.as_str() {
        "" => String::new(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "Extra High".into(),
        other => other.to_string(),
    }
}

fn when_label(iso: &str, zh: bool) -> String {
    time_format::format_absolute_time(iso, if zh { "zh" } else { "en" })
}

#[cfg(test)]
#[path = "perf_bench.rs"]
mod perf_bench;

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn work_panels_and_composer_modes_fit_each_theme(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("modes".into());
            shell.sessions.push(SessionRow { id: "modes".into(), title: "Work".into(), cwd: String::new(), summary: String::new(),
                created_at: String::new(), updated_at: String::new(), model: "grok-4.7".into(), effort: "high".into(),
                context_cap: 0, messages: 2, dir: PathBuf::new() });
            shell.runs.insert("modes".into(), SessionRun::new());
            shell.append_stream(Role::User, "Question".into());
            shell.append_stream(Role::Assistant, "Answer".into());
            shell.plan.push(PlanEntry { content: "Review".into(), status: "in_progress".into() });
            shell.goal = Some(GoalInfo { objective: "Review changes".into(), paused: true, kind: "goal".into(), goal_id: "g".into() });
            shell.subagents.push(SubagentCard { id: "child".into(), name: "Worker".repeat(30), status_label: "失败".into(),
                running: false, log: "Log line\n".repeat(20) });
            shell.docks.extend([Dock::Plan, Dock::Subagents]);
            shell
        });
        cx.simulate_resize(gpui::size(px(960.), px(820.)));
        for theme in WorkspaceTheme::ALL {
            for mode in ["goal", "plan", "command", "loop"] {
                cx.update(|window, app| {
                    shell.update(app, |shell, cx| {
                        shell.settings.workspace_theme = theme;
                        shell.settings.locale = if theme == WorkspaceTheme::Classic { "zh" } else { "en" }.into();
                        let run = shell.runs.get_mut("modes").unwrap();
                        run.plan_mode = matches!(mode, "plan" | "command");
                        run.loop_label = (mode == "loop").then(|| "Long running task ".repeat(45));
                        shell.composer.update(cx, |input, cx| input.set_text(if mode == "command" { "/goal review" } else { "" }, cx));
                        assert_eq!(shell.subagent_summary().1, shell.paint().err);
                        cx.notify();
                    });
                    window.draw(app).clear();
                });
                let bounds = |cx: &mut gpui::VisualTestContext, id: &'static str| cx.debug_bounds(id).unwrap_or_else(|| panic!("{theme:?} {mode}: missing {id}"));
                let card = bounds(cx, "composer-card");
                let send = bounds(cx, "composer-send");
                let docks = bounds(cx, "chat-docks");
                assert!(bounds(cx, "subagent-list").size.height > px(30.) && bounds(cx, "plan-list").size.height > px(30.));
                assert!(bounds(cx, "subagent-list").bottom() < bounds(cx, "plan-close").top());
                for id in ["goal-resume", "goal-clear", "goal-objective", "plan-close", "subagent-close"] {
                    let item = bounds(cx, id);
                    assert!(item.left() >= docks.left() && item.right() <= docks.right(), "{theme:?} {id}: {item:?} {docks:?}");
                }
                for (id, visible) in [("composer-goal", matches!(mode, "goal" | "loop")),
                    ("composer-plan-status", mode == "plan"), ("composer-command-status", mode == "command")] {
                    assert_eq!(cx.debug_bounds(id).is_some(), visible, "{theme:?} {mode}: {id}");
                    if !visible { continue; }
                    let chip = bounds(cx, id);
                    assert!(chip.left() >= card.left() && chip.right() <= card.right());
                    assert!(chip.right() <= send.left() || chip.bottom() <= send.top());
                }
                if mode == "loop" { assert!(bounds(cx, "loop-card").size.height < px(130.)); }
            }
        }
    }

    #[gpui::test]
    fn enter_selects_work_modes_without_sending_bare_commands(cx: &mut gpui::TestAppContext) {
        let id = "work-mode-fixture";
        cx.update(crate::input::bind_keys);
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some(id.into());
            shell.cli.path = "fixture-cli".into();
            let mut run = SessionRun::new();
            run.prompt_in_flight = true;
            run.commands = slash::runtime_commands(&serde_json::json!([
                {"name":"goal", "input":{"hint":""}},
                {"name":"plan", "input":{"hint":""}},
                {"name":"loop", "input":{"hint":""}}
            ]));
            shell.runs.insert(id.into(), run);
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| {
            window.draw(app).clear();
            window.focus(&shell.read(app).composer.read(app).focus_handle);
        });

        for enter_to_send in [true, false] {
            cx.update(|_, app| shell.update(app, |shell, cx| {
                shell.settings.general.enter_to_send = enter_to_send;
                shell.composer.update(cx, |input, _| input.set_enter_to_send(enter_to_send));
            }));
            for mode in ["goal", "plan", "loop"] {
                cx.update(|_, app| shell.update(app, |shell, cx| shell.put_composer(format!("/{mode}"), cx)));
                for _ in 0..2 {
                    cx.simulate_keystrokes("enter");
                    cx.update(|_, app| {
                        let shell = shell.read(app);
                        assert_eq!(shell.composer.read(app).text(), format!("/{mode} "));
                        assert!(shell.runs[id].queue.is_empty());
                    });
                }
            }
        }

        cx.update(|_, app| shell.update(app, |shell, cx| shell.put_composer("/goal status".into(), cx)));
        cx.simulate_keystrokes("enter");
        cx.update(|_, app| shell.update(app, |shell, cx| {
            assert_eq!(shell.composer.read(cx).text(), "/goal status\n");
            assert!(shell.runs[id].queue.is_empty());
            shell.send_draft(cx);
            assert_eq!(shell.runs[id].queue.front().unwrap().text, "/goal status");
        }));
    }

    #[gpui::test]
    fn rewind_edit_prefills_before_shutdown_and_keeps_the_edited_draft(cx: &mut gpui::TestAppContext) {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-edit-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let chat = dir.join("chat_history.jsonl");
        std::fs::write(&chat, "{\"type\":\"user\",\"content\":\"要修改的内容\"}\n").unwrap();
        let id = "edit-fixture";
        let (release, wait) = std::sync::mpsc::channel();
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some(id.into());
            shell.sessions.push(SessionRow { id: id.into(), title: "要修改的内容".into(), dir: dir.clone(), messages: 1,
                cwd: String::new(), summary: String::new(), created_at: String::new(), updated_at: String::new(),
                model: String::new(), effort: String::new(), context_cap: 0 });
            shell.lines = history::load_history(&dir).lines;
            let mut run = SessionRun::new();
            run.worker = Some(std::thread::spawn(move || { let _ = wait.recv(); }));
            shell.runs.insert(id.into(), run);
            shell
        });
        cx.update(|_, app| shell.update(app, |shell, cx| {
            shell.perform_message_action(0, "edit", cx);
            assert_eq!(shell.composer.read(cx).text(), "要修改的内容");
            assert!(shell.rewinding_sessions.contains(id));
            shell.on_submit("输入框中的新内容".into(), cx);
            assert_eq!(shell.composer.read(cx).text(), "输入框中的新内容");
            shell.run_session_menu(id, "copy-md", cx);
            assert_eq!(shell.status, Notice::Key("run.rewinding"));

            release.send(()).unwrap();
            let event = shell.startup_events.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
            let StartupEvent::Rewound { session_id, draft, result } = event else { panic!("expected rewind completion"); };
            assert!(result.is_ok());
            shell.finish_rewind(&session_id, draft, result, cx);
            assert!(shell.lines.is_empty());
            assert!(shell.rewinding_sessions.is_empty());
            assert_eq!(shell.composer.read(cx).text(), "输入框中的新内容");
            assert!(session_markdown(shell.active().unwrap()).is_empty());
        }));
        std::fs::remove_file(chat).unwrap();
        std::fs::remove_file(dir.join("desktop-ui.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn failed_turn_keeps_queued_messages_paused_after_background_finishes() {
        let mut run = SessionRun::new();
        run.prompt_in_flight = true;
        run.queue.push_back(QueuedTurn { id: 1, text: "queued sample".into(), images: Vec::new(), files: Vec::new() });
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: true });
        run.apply_offscreen_event(LiveEvent::Failed("HTTP 403 Forbidden".into()));
        assert!(run.sending());
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: false });
        assert!(!run.sending());
        assert!(!run.completed);
        assert_eq!(run.status.render("zh"), "HTTP 403 Forbidden");
        assert!(run.take_next_queued().is_none());
        assert_eq!(run.queue.len(), 1);

        let mut run = SessionRun::new();
        run.prompt_in_flight = true;
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: true });
        run.apply_offscreen_event(LiveEvent::BackgroundFailed("sample background failure".into()));
        assert!(run.sending());
        run.apply_offscreen_event(LiveEvent::TurnFinished);
        assert!(run.completed);
    }

    #[gpui::test]
    fn running_sidebar_promotes_the_project_and_session_at_turn_start(cx: &mut gpui::TestAppContext) {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-sidebar-run-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let project = dir.display().to_string();
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings {
                pinned: vec!["pinned".into()], archived: HashSet::from(["archived".into()]),
                project_order: vec![r"D:\other".into(), project.clone(), r"D:\unrelated".into()],
                session_order: ["sibling", "task", "other"].map(String::from).to_vec(),
                ..Default::default()
            };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.active_id = Some("task".into());
            shell.sessions = [("other", r"D:\other"), ("fresh", project.as_str()), ("sibling", project.as_str()),
                ("task", project.as_str()), ("pinned", r"D:\pinned"), ("archived", r"D:\archived")].into_iter()
                .map(|(id, cwd)| SessionRow { id: id.into(), cwd: cwd.into(), title: format!("Chat {id}"), summary: String::new(),
                    created_at: String::new(), updated_at: String::new(), model: String::new(), effort: String::new(), context_cap: 0,
                    messages: 1, dir: dir.clone() }).collect();
            shell.sessions_loading = false;
            shell.cli.path = dir.join("missing-fixture-cli.exe").display().to_string();
            shell.collapsed.insert(project.clone());
            shell.runtime_path = dir.join("native-runtime.json");
            shell.restore_runtime();
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("session-task-idle").is_none());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.dispatch_prompt("检查示例".into(), cx));
            window.draw(app).clear();
        });
        let pinned = cx.debug_bounds("session-pinned-idle").unwrap();
        let promoted = cx.debug_bounds("session-task-running").unwrap();
        let fresh = cx.debug_bounds("session-fresh-idle").unwrap();
        let other = cx.debug_bounds("session-other-idle").unwrap();
        assert!(pinned.top() < promoted.top() && promoted.top() < fresh.top() && fresh.top() < other.top());
        let worker = cx.update(|window, app| {
            let worker = shell.update(app, |shell, cx| {
                shell.apply_session_live("task", LiveEvent::TurnFinished, cx);
                shell.persist_runtime().unwrap();
                assert_eq!(shell.settings.project_order, [project.as_str(), r"D:\other", r"D:\unrelated"]);
                assert_eq!(shell.settings.session_order, ["task", "fresh", "sibling", "other"]);
                assert_eq!(shell.settings.archived, HashSet::from(["archived".into()]));
                shell.runs.get_mut("task").unwrap().worker.take().unwrap()
            });
            window.draw(app).clear();
            worker
        });
        assert!(cx.debug_bounds("session-task-running").is_none());
        assert_eq!(cx.debug_bounds("session-task-idle").unwrap().top(), promoted.top());
        worker.join().unwrap();
        std::fs::remove_file(dir.join("native-runtime.json")).unwrap();
        std::fs::remove_file(dir.join("desktop-ui.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[gpui::test]
    fn session_title_updates_from_the_first_send_and_reaches_the_summary(cx: &mut gpui::TestAppContext) {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-title-send-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let summary = dir.join("summary.json");
        let id = "title-fixture";
        std::fs::write(&summary, serde_json::json!({
            "info": {"id": id},
            "generated_title": "新对话",
            "session_summary": "新对话",
            "fixture_field": "preserved",
        }).to_string()).unwrap();
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some(id.into());
            shell.open_tabs.push(id.into());
            shell.sessions.push(SessionRow {
                id: id.into(), cwd: dir.display().to_string(), title: "新对话".into(), summary: "新对话".into(),
                created_at: String::new(), updated_at: String::new(), model: String::new(), effort: String::new(), context_cap: 0,
                messages: 0, dir: dir.clone(),
            });
            shell.cli.path = dir.join("missing-fixture-cli.exe").display().to_string();
            shell.runtime_path = dir.join("native-runtime.json");
            shell.restore_runtime();
            shell
        });
        let worker = cx.update(|_, app| shell.update(app, |shell, cx| {
            shell.dispatch_prompt("检查项目目录。继续核对".into(), cx);
            assert_eq!(shell.active().unwrap().title, "检查项目目录");
            assert_eq!(shell.active().unwrap().summary, "检查项目目录");
            shell.runs.get_mut(id).unwrap().worker.take().unwrap()
        }));
        worker.join().unwrap();
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&summary).unwrap()).unwrap();
        assert_eq!(stored["generated_title"], "检查项目目录");
        assert_eq!(stored["session_summary"], "检查项目目录");
        assert_eq!(stored["fixture_field"], "preserved");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui::test]
    fn window_zoom_renders_each_app_page(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { locale: "zh".into(), ..Default::default() };
            Shell::new_view(settings, Default::default(), Vec::new(), cx)
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));

        let pages = [
            (Page::Chat, None, "view-chat"),
            (Page::Memory, None, "view-memory"),
            (Page::Skills, None, "view-skills"),
            (Page::Plugins, None, "view-plugins"),
            (Page::Settings, Some(SettingsPanel::Profile), "个人信息"),
            (Page::Settings, Some(SettingsPanel::General), "常规"),
            (Page::Settings, Some(SettingsPanel::Appearance), "外观"),
            (Page::Settings, Some(SettingsPanel::Model), "模型"),
            (Page::Settings, Some(SettingsPanel::Memory), "记忆"),
            (Page::Settings, Some(SettingsPanel::Permissions), "权限"),
            (Page::Settings, Some(SettingsPanel::Privacy), "隐私"),
            (Page::Settings, Some(SettingsPanel::Skills), "Skills"),
            (Page::Settings, Some(SettingsPanel::Plugins), "插件"),
            (Page::Settings, Some(SettingsPanel::Mcp), "MCP 服务器"),
            (Page::Settings, Some(SettingsPanel::Automation), "自动化"),
            (Page::Settings, Some(SettingsPanel::About), "环境"),
        ];

        for zoom in [1.0, 1.2] {
            for (page, panel, selector) in pages {
                let viewport = cx.update(|window, app| {
                    window.set_content_zoom(zoom);
                    shell.update(app, |shell, cx| {
                        shell.page = page;
                        if let Some(panel) = panel { shell.settings_panel = panel; }
                        cx.notify();
                    });
                    window.draw(app).clear();
                    window.root_viewport_size()
                });
                let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} at {zoom}"));
                assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.), "{selector} at {zoom}");
                assert!(bounds.right() <= viewport.width + px(1.), "{selector} exceeds viewport at {zoom}");
            }
        }
        cx.dispatch_action(ToggleDeveloperTools);
        cx.update(|window, app| {
            assert!(window.root_viewport_size().width < window.viewport_size().width);
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("window-inspector").is_some());
        cx.dispatch_action(ToggleDeveloperTools);
        cx.update(|window, app| {
            assert_eq!(window.root_viewport_size(), window.viewport_size());
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("window-inspector").is_none());
    }

    #[gpui::test]
    fn window_zoom_keeps_profile_and_environment_content_aligned(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { locale: "zh".into(), ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.page = Page::Settings;
            shell.cli_loading = false;
            shell.account.email = format!("{}@example.test", "long-account-".repeat(18));
            shell.cli = CliHealth {
                exists: true,
                logged_in: true,
                version: "grok 1.0".into(),
                path: format!(r"D:\{}grok.exe", r"long-project-folder\".repeat(14)),
                ..Default::default()
            };
            shell
        });
        cx.simulate_resize(gpui::size(px(900.), px(850.)));
        cx.update(|window, app| {
            window.set_content_zoom(1.2);
            window.draw(app).clear();
        });
        let content = cx.debug_bounds("settings-content").unwrap();
        let email = cx.debug_bounds("profile-value-邮箱").unwrap();
        let usage = cx.debug_bounds("profile-usage").unwrap();
        let activity = cx.debug_bounds("usage-activity").unwrap();
        let empty = cx.debug_bounds("usage-empty").unwrap();
        let nickname = cx.debug_bounds("profile-nickname").unwrap();
        assert!(email.right() <= content.right());
        assert!(email.size.height > px(18.));
        assert_eq!(activity.size.width, empty.size.width);
        assert_eq!(activity.left(), empty.left());
        assert!(activity.bottom() <= usage.bottom() && usage.bottom() <= nickname.top());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.settings_panel = SettingsPanel::About; cx.notify(); });
            window.draw(app).clear();
        });
        let developer = cx.debug_bounds("environment-developer").unwrap();
        let health = cx.debug_bounds("environment-health").unwrap();
        let cli = cx.debug_bounds("environment-path-CLI").unwrap();
        assert_eq!(developer.left(), health.left());
        assert_eq!(developer.right(), health.right());
        assert!(developer.bottom() <= health.top() && health.bottom() <= cli.top());
        assert!(cli.right() <= content.right() && cli.size.height > px(34.));
    }

    #[gpui::test]
    fn responsive_settings_controls_and_activity_modes(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let today = usage::shanghai_today();
            let usage = usage::usage_from_desktop(&serde_json::json!({
                "dailyUsage": {"tokens": 1200000000},
                "dailyHistory": { (&today): {"tokens": 1200000000} },
            }), &today);
            let settings = DesktopSettings { locale: "zh".into(), proxy_enabled: true, proxy_url: "http://127.0.0.1:7897".into(), usage, ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.page = Page::Settings;
            shell.settings_form.model = "grok-4.7-build-fast".into();
            shell
        });
        for (width, zoom) in [(1920., 1.), (900., 1.2), (800., 1.6)] {
            cx.simulate_resize(gpui::size(px(width), px(900.)));
            let viewport = cx.update(|window, app| {
                window.set_content_zoom(zoom);
                shell.update(app, |shell, cx| { shell.settings_panel = SettingsPanel::General; cx.notify(); });
                window.draw(app).clear();
                window.root_viewport_size()
            });
            let content = cx.debug_bounds("settings-content").unwrap();
            let locale = cx.debug_bounds("settings-control-locale").unwrap();
            let proxy = cx.debug_bounds("settings-proxy-control").unwrap();
            let input = cx.debug_bounds("settings-proxy-address").unwrap();
            let proxy_row = cx.debug_bounds("settings-row-网络代理").unwrap();
            let next_row = cx.debug_bounds("settings-row-Enter 发送消息").unwrap();
            assert!(viewport.width - content.right() <= px(45.), "width {width} zoom {zoom}: {content:?} in {viewport:?}");
            assert!(locale.size.width >= px(150.) && locale.size.height <= px(35.), "{locale:?}");
            assert!(input.size.width >= px(170.) && input.right() <= proxy.right() + px(1.), "{input:?} vs {proxy:?}");
            assert!(proxy.bottom() <= proxy_row.bottom() && proxy_row.bottom() <= next_row.top(), "{proxy:?} / {proxy_row:?} / {next_row:?}");
            cx.update(|window, app| {
                shell.update(app, |shell, cx| { shell.settings_panel = SettingsPanel::Model; cx.notify(); });
                window.draw(app).clear();
            });
            let model = cx.debug_bounds("settings-control-model").unwrap();
            assert!(model.size.width >= px(245.) && model.size.height <= px(35.) && model.right() <= content.right(), "{model:?}");
        }
        cx.update(|window, app| {
            window.set_content_zoom(1.);
            shell.update(app, |shell, cx| { shell.settings_panel = SettingsPanel::Profile; cx.notify(); });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("usage-plot-day").is_some());
        for (tab, plot) in [("usage-tab-week", "usage-plot-week"), ("usage-tab-total", "usage-plot-total")] {
            let target = cx.debug_bounds(tab).unwrap();
            cx.simulate_click(target.center(), Default::default());
            cx.update(|window, app| window.draw(app).clear());
            let chart = cx.debug_bounds(plot).unwrap();
            assert_eq!(chart.size.width, cx.debug_bounds("usage-activity").unwrap().size.width);
            assert!(cx.debug_bounds("usage-plot-day").is_none());
        }
    }

    #[gpui::test]
    fn chat_jump_buttons_reach_both_ends_of_paginated_history(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("grok-jump-history-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("chat_history.jsonl");
        let rows = (1..=12).map(|turn| format!(
            "{}\n{}\n",
            serde_json::json!({"type":"user","content":format!("Question {turn}")}),
            serde_json::json!({"type":"assistant","content":format!("Answer {turn}\n\n{}", "Example paragraph.\n\n".repeat(6))}),
        )).collect::<String>();
        std::fs::write(&path, rows).unwrap();
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            let id = "jump-history".to_string();
            let history = history::load_history(&dir);
            assert!(history.truncated);
            assert_eq!(history.lines[0].body, "Question 5");
            shell.lines = history.lines;
            shell.history_truncated = true;
            shell.active_id = Some(id.clone());
            shell.sessions.push(SessionRow { id, title: "History".into(), dir: dir.clone(), messages: 24,
                cwd: String::new(), summary: String::new(), created_at: String::new(), updated_at: String::new(),
                model: String::new(), effort: String::new(), context_cap: 0 });
            shell
        });
        cx.simulate_resize(gpui::size(px(1100.), px(760.)));
        let move_mouse = |cx: &mut gpui::VisualTestContext, position| {
            cx.simulate_event(gpui::MouseMoveEvent { position, pressed_button: None, modifiers: Default::default() });
            cx.update(|window, app| window.draw(app).clear());
        };
        let outside = point(px(3.), px(3.));
        for theme in WorkspaceTheme::ALL {
            move_mouse(cx, outside);
            cx.update(|window, app| {
                shell.update(app, |shell, cx| {
                    shell.settings.workspace_theme = theme;
                    shell.workspace_view.show_history = false;
                    let history = history::load_history(&dir);
                    shell.lines = history.lines;
                    shell.history_truncated = history.truncated;
                    shell.thread_follow_bottom = true;
                    shell.thread_scroll = ScrollHandle::new();
                    shell.thread_scroll.scroll_to_bottom();
                    shell.thread_layout.get_mut().reset();
                    cx.notify();
                });
                window.draw(app).clear();
                window.draw(app).clear();
            });
            let view_id = if theme == WorkspaceTheme::Classic { "view-chat" } else { "view-overview" };
            let view = cx.debug_bounds(view_id).unwrap();
            assert!(cx.debug_bounds("jump-start").is_none() && cx.debug_bounds("jump-latest").is_none());
            move_mouse(cx, view.center());
            let start = cx.debug_bounds("jump-start").unwrap();
            let latest = cx.debug_bounds("jump-latest").unwrap();
            assert!(start.left() > view.right() - px(65.) && start.right() < view.right() - px(8.));
            assert_eq!(start.right(), latest.right());
            assert!(start.bottom() < latest.top());
            cx.simulate_click(start.center(), Default::default());
            cx.update(|window, app| {
                shell.update(app, |shell, cx| {
                    let event = shell.startup_events.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
                    assert!(matches!(event, StartupEvent::HistoryPage { destination: history_navigation::HistoryDestination::Start, .. }));
                    shell.startup_tx.send(event).unwrap();
                    shell.drain_events(cx);
                    assert_eq!(shell.lines[0].body, "Question 1");
                    assert!(!shell.history_truncated && !shell.thread_follow_bottom);
                    if theme != WorkspaceTheme::Classic { assert!(shell.workspace_view.show_history); }
                });
                window.draw(app).clear();
                window.draw(app).clear();
                assert_eq!(shell.read(app).thread_scroll.offset().y, px(0.));
            });
            let at_start = cx.debug_bounds("jump-start").unwrap();
            let at_latest = cx.debug_bounds("jump-latest").unwrap();
            assert_eq!(at_start, start);
            assert_eq!(at_latest, latest);
            cx.simulate_click(at_latest.center(), Default::default());
            cx.update(|window, app| {
                window.draw(app).clear();
                let shell = shell.read(app);
                assert!(shell.thread_follow_bottom);
                assert!((shell.thread_scroll.offset().y + shell.thread_scroll.max_offset().height).abs() <= px(1.));
            });
            move_mouse(cx, outside);
            assert!(cx.debug_bounds("jump-start").is_none() && cx.debug_bounds("jump-latest").is_none());
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[gpui::test]
    fn streaming_through_long_history_keeps_scroll_anchor_and_copy_order(cx: &mut gpui::TestAppContext) {
        let (sender, receiver) = std::sync::mpsc::channel();
        let run_sender = sender.clone();
        let (shell, cx) = cx.add_window_view(move |_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            let id = "scroll-fixture";
            shell.active_id = Some(id.into());
            let mut run = SessionRun::with_events((run_sender, receiver));
            run.prompt_in_flight = true;
            shell.runs.insert(id.into(), run);
            for turn in 0..42 {
                shell.append_stream(Role::User, format!("Question {turn}"));
                shell.append_stream(Role::Assistant, format!("Answer {turn}\n\n{}", "Detailed example paragraph.\n\n".repeat(4)));
            }
            shell.append_stream(Role::User, "Latest prompt".into());
            shell.append_stream(Role::Assistant, "Streaming answer".into());
            shell
        });
        cx.simulate_resize(gpui::size(px(1100.), px(760.)));
        cx.update(|window, app| { window.draw(app).clear(); window.draw(app).clear(); });
        assert!(cx.debug_bounds("select-rich-1-0").is_none());
        assert!(cx.debug_bounds("select-rich-85-0").is_some());
        cx.update(|_, app| {
            let shell = shell.read(app);
            let first = shell.thread_scroll.bounds_for_item(1).unwrap();
            let mut selection = shell.text_selection.borrow_mut();
            selection.select_all();
            let text = selection.text();
            assert!(text.starts_with("Question 0\nAnswer 0"));
            assert!(text.ends_with("Latest prompt\nStreaming answer"));
            selection.clear();
            assert!(first.size.height > px(90.));
        });

        let center = cx.debug_bounds("view-chat").unwrap().center();
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: center, delta: gpui::ScrollDelta::Pixels(point(px(0.), px(400.))),
            modifiers: Default::default(), touch_phase: Default::default(),
        });
        cx.update(|window, app| {
            window.draw(app).clear();
            let shell = shell.read(app);
            assert!(!shell.thread_follow_bottom);
            assert!(shell.thread_scroll.offset().y + shell.thread_scroll.max_offset().height > px(0.));
        });
        let distance = cx.update(|_, app| {
            let scroll = &shell.read(app).thread_scroll;
            scroll.max_offset().height + scroll.offset().y
        });
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: center, delta: gpui::ScrollDelta::Pixels(point(px(0.), distance * -0.6)),
            modifiers: Default::default(), touch_phase: Default::default(),
        });
        cx.update(|window, app| {
            window.draw(app).clear();
            assert!(!shell.read(app).thread_follow_bottom);
        });

        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.jump_question(0, 0, cx));
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("select-rich-1-0").is_some());
        assert!(cx.debug_bounds("select-rich-21-0").is_none());
        let anchor = cx.update(|_, app| shell.read(app).thread_scroll.offset().y);
        for _ in 0..6 {
            sender.send(LiveEvent::Assistant("\n\nMore ".into())).unwrap();
            sender.send(LiveEvent::Assistant("streaming output here.".into())).unwrap();
            cx.update(|window, app| {
                shell.update(app, |shell, cx| shell.drain_events(cx));
                window.draw(app).clear();
                let shell = shell.read(app);
                assert_eq!(shell.thread_scroll.offset().y, anchor);
                assert!(!shell.thread_follow_bottom);
            });
        }
        let middle = 40;
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.jump_question(middle, middle, cx));
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("select-user-40").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.thread_follow_bottom = true; cx.notify(); });
            window.draw(app).clear();
            let shell = shell.read(app);
            assert!((shell.thread_scroll.offset().y + shell.thread_scroll.max_offset().height).abs() <= px(1.));
            assert_eq!(shell.lines.last().unwrap().body.matches("More streaming output here.").count(), 6);
        });
        assert!(cx.debug_bounds("select-rich-85-0").is_some());
    }

    #[gpui::test]
    fn typing_animation_keeps_the_waiting_row_and_scroll_position_stable(cx: &mut gpui::TestAppContext) {
        let id = "typing-fixture";
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some(id.into());
            for _ in 0..12 {
                shell.append_stream(Role::User, "Question".into());
                shell.append_stream(Role::Assistant, "Reply".into());
            }
            shell.append_stream(Role::User, "Waiting for the next reply".into());
            let mut run = SessionRun::new();
            run.prompt_in_flight = true;
            run.set_progress(Some(RunProgress::Waiting));
            shell.runs.insert(id.into(), run);
            shell
        });
        cx.simulate_resize(gpui::size(px(1100.), px(760.)));
        let mut frame = |elapsed_ms| cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.runs.get_mut(id).unwrap().progress_started =
                    std::time::Instant::now() - std::time::Duration::from_millis(elapsed_ms);
                cx.notify();
            });
            window.draw(app).clear();
            let shell = shell.read(app);
            let scroll = &shell.thread_scroll;
            (scroll.bounds_for_item(shell.lines.len()).unwrap().size.height, scroll.offset().y)
        });
        let resting = frame(20);
        assert!(resting.1 < px(0.));
        assert_eq!(frame(600), resting);
    }

    #[gpui::test]
    fn chat_typography_keeps_two_lines_and_wraps_long_table_cells(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { locale: "zh".into(), ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.active_id = Some("typography-fixture".into());
            shell.append_stream(Role::User, "演示项目".into());
            shell.append_stream(Role::Assistant, "进度第一行\n进度第二行".into());
            shell.append_stream(Role::Thought, "思考第一行\n思考第二行".into());
            shell.append_stream(Role::Assistant, format!(
                "第一行 `load_catalog`\n第二行 `product_links`\n\n| 状态 | 详情 |\n| --- | --- |\n| 已完成 | {} |",
                "这里是适合分行展示的详细说明。".repeat(6),
            ));
            shell
        });
        cx.simulate_resize(gpui::size(px(820.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        let progress = cx.debug_bounds("select-rich-1-0").unwrap();
        let thought = cx.debug_bounds("select-rich-2-0").unwrap();
        let paragraph = cx.debug_bounds("select-rich-3-0").unwrap();
        let status = cx.debug_bounds("select-table-head-3-1-0").unwrap();
        let detail = cx.debug_bounds("select-table-row-3-1-0-1").unwrap();
        assert_eq!(progress.size.height, px(50.));
        assert_eq!(thought.size.height, px(50.));
        assert_eq!(paragraph.size.height, px(70.));
        assert!(status.size.width > px(20.) && status.right() < detail.left());
        assert!(detail.size.height > px(42.) && detail.right() <= paragraph.right());
    }

    #[gpui::test]
    fn chat_typography_keeps_closing_punctuation_with_the_preceding_text(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| gpui::EmptyView);
        cx.update(|window, _| {
            let text_system = window.text_system();
            let font = ui_font("zh");
            let font_size = px(15.);
            for (prefix, punctuation) in [
                ("产品规则更新", "，"),
                ("保持原来的显示", "。）"),
                ("identifier_with_no_spaces", "；"),
                ("text_without_spaces", ")"),
                ("追加操作", "」"),
            ] {
                let text = format!("{prefix}{punctuation}接下来继续核对显示。");
                let runs = [gpui::TextRun {
                    len: text.len(), font: font.clone(), color: rgb(0).into(),
                    background_color: None, underline: None, strikethrough: None,
                }];
                let unwrapped = text_system.layout_line(&text, font_size, &runs, None);
                let width = unwrapped.x_for_index(prefix.len()) + px(0.1);
                let lines = text_system.shape_text(text.clone().into(), font_size, &runs, Some(width), None).unwrap();
                let line = &lines[0];
                assert_eq!(line.text.as_ref(), text);
                assert!(!line.wrap_boundaries().is_empty(), "{text}");
                for boundary in line.wrap_boundaries() {
                    let at = line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index;
                    let next = line.text[at..].trim_start().chars().next().unwrap();
                    assert!(!"，。；）」)".contains(next), "{text} wraps before {next}");
                }
            }
        });
    }

    #[gpui::test]
    fn wallpaper_spans_the_sidebar_and_settings_and_text_color_stays_readable(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings {
                locale: "zh".into(), wallpaper: "grok-eclipse".into(), theme: "light".into(),
                text_color: Some(0x345e80), wallpaper_auto_theme: false, ..Default::default()
            };
            Shell::new_view(settings, Default::default(), Vec::new(), cx)
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        let background = cx.debug_bounds("workspace-wallpaper").unwrap();
        let sidebar = cx.debug_bounds("workspace-sidebar").unwrap();
        let chat = cx.debug_bounds("view-chat").unwrap();
        assert_eq!(background.left(), sidebar.left());
        assert_eq!(background.right(), chat.right());
        assert_eq!(background.bottom(), sidebar.bottom());
        cx.update(|window, app| {
            assert_eq!(background.size, window.root_viewport_size());
            assert_eq!(shell.read(app).paint().text, 0x345e80);
            assert!(shell.read(app).wallpaper_surface(0xffffff, 0x91).a < 1.);
            shell.update(app, |shell, cx| {
                shell.page = Page::Settings;
                shell.settings_panel = SettingsPanel::Appearance;
                shell.settings.text_color = Some(0xffffff);
                cx.notify();
            });
            window.draw(app).clear();
            assert!(shell.read(app).paint().text < 0x808080);
        });
        assert_eq!(cx.debug_bounds("workspace-wallpaper"), Some(background));
        assert!(cx.debug_bounds("settings-text-color").unwrap().size.width >= px(100.));
        cx.run_until_parked();
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.settings.wallpaper_auto_theme = true;
                shell.page = Page::Chat;
                cx.notify();
            });
            window.draw(app).clear();
            let paint = shell.read(app).paint();
            assert!(shell.read(app).is_dark());
            assert_eq!(paint.text, 0xffffff);
            shell.update(app, |shell, cx| {
                shell.settings.text_color = None;
                cx.notify();
            });
            let paint = shell.read(app).paint();
            let base = paint_palette("dark", &shell.read(app).settings.palette);
            assert!(paint.bg > base.bg && paint.card > base.card && paint.card < 0x505050);
            assert!(paint.dim < paint.muted && paint.muted < paint.text && paint.text < base.text);
            shell.update(app, |shell, cx| {
                shell.settings.wallpaper = "none".into();
                cx.notify();
            });
            window.draw(app).clear();
            assert!(!shell.read(app).is_dark());
            assert_eq!(shell.read(app).wallpaper_surface(0xffffff, 0x91).a, 1.);
        });
        assert!(cx.debug_bounds("workspace-wallpaper").is_none());
    }

    #[gpui::test]
    fn thumbnails_scale_with_the_window_and_originals_are_released_after_preview(cx: &mut gpui::TestAppContext) {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("grok-preview-{}-{unique}.png", std::process::id()));
        image::RgbaImage::from_pixel(1200, 800, image::Rgba([20, 40, 80, 255])).save(&path).unwrap();
        let resource = PreviewSource::Path(path.clone());
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("image-chat".into());
            shell.append_stream(Role::User, "Example image".into());
            shell.lines[0].images.push(path.to_string_lossy().into_owned());
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| {
            window.set_content_zoom(1.5);
            window.draw(app).clear();
        });
        cx.run_until_parked();
        let decoded = cx.update(|window, app| {
            window.draw(app).clear();
            let decoded = shell.read(app).chat_images.read(app).decoded(&resource).unwrap();
            let scale = window.scale_factor();
            let width = (340. * scale).ceil() as i32;
            assert!(width < 1200);
            assert_eq!(decoded.size(0).width.0, width);
            assert_eq!(decoded.size(0).height.0, (width as f32 * 800. / 1200.).round() as i32);
            std::sync::Arc::downgrade(decoded)
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.lightbox = Some(resource.clone()); cx.notify(); });
            window.draw(app).clear();
        });
        cx.run_until_parked();
        let original = cx.update(|window, app| {
            window.draw(app).clear();
            let original = shell.read(app).lightbox_images.read(app).decoded(&resource).unwrap();
            assert_eq!(original.as_bytes(0).unwrap().len(), 1200 * 800 * 4);
            std::sync::Arc::downgrade(original)
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.lightbox = None; cx.notify(); });
            window.draw(app).clear();
        });
        assert!(original.upgrade().is_none());
        assert!(decoded.upgrade().is_some());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.active_id = Some("another-chat".into());
                shell.lines.clear();
                shell.open_file_sheet(path.to_string_lossy().into_owned(), Vec::new(), cx);
            });
            window.draw(app).clear();
            assert!(shell.read(app).chat_images.read(app).decoded(&resource).is_none());
        });
        cx.run_until_parked();
        assert!(decoded.upgrade().is_none());

        cx.update(|window, app| window.draw(app).clear());
        cx.run_until_parked();
        let decoded = cx.update(|window, app| {
            window.draw(app).clear();
            let original = shell.read(app).file_preview_images.read(app).decoded(&resource).unwrap();
            assert_eq!(original.as_bytes(0).unwrap().len(), 1200 * 800 * 4);
            std::sync::Arc::downgrade(original)
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.file_sheet = None; cx.notify(); });
            window.draw(app).clear();
            assert!(shell.read(app).file_preview_images.read(app).decoded(&resource).is_none());
        });
        cx.run_until_parked();
        assert!(decoded.upgrade().is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[gpui::test]
    fn history_snapshot_restores_local_rows_before_new_background_output(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            let id = "parked-fixture";
            let dir = std::env::temp_dir().join(format!("grok-snapshot-no-log-{}", std::process::id()));
            shell.sessions.push(SessionRow {
                id: id.into(), title: id.into(), dir, messages: 2, cwd: String::new(),
                summary: String::new(), created_at: String::new(), updated_at: String::new(),
                model: String::new(), effort: String::new(), context_cap: 0,
            });
            let mut run = SessionRun::new();
            let mut lines = Vec::new();
            Shell::append_stream_line(&mut lines, Role::User, "Local-only question".into());
            Shell::append_stream_line(&mut lines, Role::Assistant, "Previous answer\n".repeat(180_000));
            run.lines = Some(lines);
            run.mark_history_touched();
            shell.runs.insert(id.into(), run);
            shell.evict_background_history(BACKGROUND_HISTORY_BUDGET);
            assert!(shell.runs[id].parked_history.is_some());
            shell.apply_session_live(id, LiveEvent::BackgroundActivity { busy: true }, cx);
            shell.apply_session_live(id, LiveEvent::Assistant("New background output".into()), cx);
            shell
        });
        cx.run_until_parked();
        cx.update(|_, app| {
            let run = &shell.read(app).runs["parked-fixture"];
            let lines = run.lines.as_ref().unwrap();
            assert_eq!(lines[0].body, "Local-only question");
            assert_eq!(lines[1].body, "Previous answer\n".repeat(180_000) + "New background output");
            assert!(run.background_busy && run.parked_history.is_none());
        });
    }

    #[gpui::test]
    fn long_user_prompt_keeps_a_compact_preview_and_the_original_text(cx: &mut gpui::TestAppContext) {
        let history = "<details><summary>1 previous message</summary>\n\n> Prior message\n\n</details>";
        let source = format!("Question\n\n# Title\n\n> Quote\n\n{history}\n\n{}", "More text\n".repeat(45));
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { theme: "light".into(), palette: "stone".into(), ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.active_id = Some("long-prompt".into());
            shell.append_stream(Role::User, source.clone());
            shell
        });
        cx.simulate_resize(gpui::size(px(1300.), px(950.)));
        cx.update(|window, app| window.draw(app).clear());
        let preview = cx.debug_bounds("user-bubble-0").unwrap();
        assert_eq!(preview.size.height, px(240.));
        let heading = cx.debug_bounds("select-rich-0-1").unwrap();
        assert!(heading.size.height <= px(25.));
        let expand = cx.debug_bounds("expand-0").unwrap().center();
        cx.simulate_click(expand, Default::default());
        cx.update(|window, app| {
            window.draw(app).clear();
            let mut selection = shell.read(app).text_selection.borrow_mut();
            selection.select_all();
            let visible = selection.text();
            assert!(visible.contains("Prior message") && !visible.contains("<details>"));
            assert_eq!(shell.read(app).lines[0].body, source);
        });
        assert!(cx.debug_bounds("user-bubble-0").unwrap().size.height > preview.size.height);
        let fenced = format!("\x60\x60\x60html\n{history}\n\x60\x60\x60");
        assert_eq!(pasted_transcript::display_prompt(&fenced), fenced);
    }

    #[gpui::test]
    fn user_markdown_renders_and_the_composer_continues_lists(cx: &mut gpui::TestAppContext) {
        const SOURCE: &str = "## 标题\n\n \n  1. **第一项**\n  2. `code`";
        cx.update(crate::input::bind_keys);
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("composer-markdown".into());
            shell.append_stream(Role::User, SOURCE.into());
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| {
            window.draw(app).clear();
            shell.update(app, |shell, cx| shell.perform_message_action(0, "copy", cx));
            let copied = app.read_from_clipboard().and_then(|item| item.text()).unwrap();
            assert_eq!(copied, "## 标题\n\n  1. **第一项**\n  2. `code`");
            window.focus(&shell.read(app).composer.read(app).focus_handle);
        });
        assert!(cx.debug_bounds("select-rich-0-0").is_some());
        assert!(cx.debug_bounds("select-rich-0-1-1").is_some());
        cx.simulate_keystrokes("1 . space");
        let text = |cx: &mut gpui::VisualTestContext| cx.update(|_, app| shell.read(app).composer.read(app).text().to_string());
        assert_eq!(text(cx), "  1. ");
        cx.simulate_keystrokes("a shift-enter");
        assert_eq!(text(cx), "  1. a\n  2. ");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(text(cx), "  1. a\n");
        let set_draft = |cx: &mut gpui::VisualTestContext, draft: &'static str| cx.update(|_, app| {
            let composer = shell.read(app).composer.clone();
            composer.update(app, |input, cx| input.set_text(draft, cx));
        });
        const LIST: &str = "1. 一\n2. 二\n3. 三\n4. 四\n5. 五";
        set_draft(cx, "");
        cx.update(|_, app| {
            let composer = shell.read(app).composer.clone();
            composer.update(app, |input, cx| input.insert_text(&LIST.replace('\n', "\r\n"), cx));
        });
        assert_eq!(text(cx), LIST);
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(text(cx), format!("{LIST}\n6. "));
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(text(cx), format!("{LIST}\n"));
        set_draft(cx, "1. 中文");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(text(cx), "1. 中文\n2. ");
        set_draft(cx, "-");
        cx.simulate_keystrokes("space a shift-enter");
        assert_eq!(text(cx), "  - a\n  - ");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(text(cx), "  - a\n");
        set_draft(cx, "- 已有内容");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(text(cx), "- 已有内容\n- ");
    }

    #[gpui::test]
    fn markdown_cache_keeps_fences_tables_and_lists_across_streamed_chunks(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx));
        let mut body = String::new();
        for part in ["# Heading\n\n```txt\n", "Inside\n\n", "still fenced\n```\n\n| Key | Value |\n",
            "| --- | --- |\n| A | B |\n\n1. Entry\n", "   - Nested\n\n> Quote\n", "> end\n\nChinese text 中文"] {
            body.push_str(part);
            cx.update(|_, app| {
                let blocks = shell.read(app).cached_parse(&body, SelectionScope::Chat, 0);
                assert!(blocks.iter().map(|block| block.as_ref()).eq(&markdown::parse(&body)));
            });
        }
    }

    #[gpui::test]
    fn history_budget_evicts_the_oldest_disk_snapshot_and_restores_it(cx: &mut gpui::TestAppContext) {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("grok-history-budget-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("chat_history.jsonl");
        let rows = (1..=12).map(|turn| format!(
            "{}\n{}\n",
            serde_json::json!({"type":"user","content":format!("Question {turn}")}),
            serde_json::json!({"type":"assistant","content":format!("Answer {turn}")}),
        )).collect::<String>();
        std::fs::write(&path, &rows).unwrap();
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("front".into());
            let now = std::time::Instant::now();
            for (id, age) in [("old", 100), ("recent", 1), ("queued", 200), ("running", 300), ("unsaved", 400)] {
                shell.sessions.push(SessionRow {
                    id: id.into(), title: id.into(), dir: dir.clone(), messages: 24, cwd: String::new(),
                    summary: String::new(), created_at: String::new(), updated_at: String::new(),
                    model: String::new(), effort: String::new(), context_cap: 0,
                });
                let mut run = SessionRun::new();
                let mut view = history::load_history_page(&dir, 2);
                run.history_page = 2;
                run.last_agent_use = now - std::time::Duration::from_secs(age);
                if id == "unsaved" { Shell::append_stream_line(&mut view.lines, Role::User, "Unsaved".into()); }
                run.cached_history_bytes = history::disk_cache_bytes(&view.lines);
                run.lines = Some(view.lines);
                if id == "queued" {
                    run.queue.push_back(QueuedTurn { id: 1, text: "Queued".into(), images: vec![], files: vec![] });
                }
                run.prompt_in_flight = id == "running";
                shell.runs.insert(id.into(), run);
            }
            shell
        });
        cx.update(|_, app| {
            shell.update(app, |shell, cx| {
                let budget = ["recent", "queued", "running"].iter().map(|id| shell.runs[*id].cached_history_bytes).sum();
                shell.evict_background_history(budget);
                assert!(shell.runs["old"].lines.is_none());
                assert!(["recent", "queued", "running", "unsaved"].iter().all(|id| shell.runs[*id].lines.is_some()));
                assert_eq!(shell.runs["queued"].queue[0].text, "Queued");
                shell.active_id = Some("old".into());
                shell.start_open_history("old".into(), dir.clone(), cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, app| {
            let shell = shell.read(app);
            assert_eq!(shell.history_page, 2);
            assert_eq!(shell.lines.len(), 24);
            assert_eq!(shell.lines[0].body, "Question 1");
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), rows);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[gpui::test]
    fn wide_table_and_chat_scroll_on_their_own_axes(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("wide-table-fixture".into());
            let mut table = String::from("| # | Name | Schedule | Checklist | Remarks |\n| --- | --- | --- | --- | --- |\n");
            for index in 1..=8 {
                table.push_str(&format!("| {index} | Item {index} | {} | {} | {} |\n",
                    "Schedule for the next meeting. ".repeat(5),
                    "Review the agenda and confirm attendance. ".repeat(5),
                    "Updates are shared in the weekly newsletter. ".repeat(5),
                ));
            }
            shell.append_stream(Role::User, "Show the meeting schedule".into());
            shell.append_stream(Role::Assistant, table);
            shell
        });
        cx.simulate_resize(gpui::size(px(1080.), px(720.)));
        cx.update(|window, app| {
            window.draw(app).clear();
            shell.update(app, |shell, cx| {
                shell.thread_follow_bottom = false;
                shell.thread_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });
            window.draw(app).clear();
        });
        let first = "select-table-head-1-0-0";
        let second = "select-table-head-1-0-1";
        let start = cx.debug_bounds(first).unwrap();
        let second_x = cx.debug_bounds(second).unwrap().left();
        let position = cx.debug_bounds("select-table-row-1-0-0-1").unwrap().center();
        let wheel = |cx: &mut gpui::VisualTestContext, x, y, shift| {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position,
                delta: gpui::ScrollDelta::Lines(point(x, y)),
                modifiers: gpui::Modifiers { shift, ..Default::default() },
                touch_phase: Default::default(),
            });
            cx.update(|window, app| {
                window.draw(app).clear();
                shell.read(app).thread_scroll.offset().y
            })
        };

        let chat_y = wheel(cx, 0., -1., false);
        let after = cx.debug_bounds(first).unwrap();
        assert!(chat_y < px(0.) && after.top() < start.top());
        assert_eq!(after.left(), start.left(), "vertical scrolling moved the first column");
        assert_eq!(cx.debug_bounds(second).unwrap().left(), second_x);

        assert_eq!(wheel(cx, -1., 0., true), chat_y, "horizontal scrolling moved the chat");
        let shifted = cx.debug_bounds(first).unwrap();
        assert!(shifted.left() < start.left());
        assert_eq!(shifted.size.width, start.size.width);
        assert_eq!(cx.debug_bounds(second).unwrap().left() - second_x, shifted.left() - start.left());

        assert!(wheel(cx, 0., 1., false) > chat_y);
        assert_eq!(cx.debug_bounds(first).unwrap().left(), shifted.left());
        assert_eq!(wheel(cx, 1., 0., true), px(0.));
        assert_eq!(cx.debug_bounds(first).unwrap().left(), start.left());
    }

    #[gpui::test]
    fn thought_cards_use_the_default_until_manually_toggled(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("thinking-fixture".into());
            shell.append_stream(Role::User, "Question".into());
            shell.append_stream(Role::Thought, "First thought".into());
            shell.append_stream(Role::Assistant, "Commentary".into());
            shell.append_stream(Role::Thought, "Second thought".into());
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("thought-flow-1").is_some());
        assert!(cx.debug_bounds("thought-flow-3").is_some());
        let first_header = cx.debug_bounds("thought-header-1").unwrap().center();
        cx.simulate_click(first_header, Default::default());
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("thought-flow-1").is_none());
        assert!(cx.debug_bounds("thought-flow-3").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.settings.general.collapse_thinking = true; cx.notify(); });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("thought-flow-3").is_none());
        let second_header = cx.debug_bounds("thought-header-3").unwrap().center();
        cx.simulate_click(second_header, Default::default());
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("thought-flow-3").is_some());
    }

    #[gpui::test]
    fn chat_web_link_supports_selection_modifier_click_and_context_menu(cx: &mut gpui::TestAppContext) {
        cx.update(bind_keys);
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("web-link-fixture".into());
            shell.append_stream(Role::User, "Question".into());
            shell.append_stream(Role::Assistant, "example.org".into());
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        let bounds = cx.debug_bounds("select-rich-1-0").unwrap();
        let inside = point(bounds.left() + px(12.), bounds.center().y);
        let start = point(bounds.left() + px(1.), bounds.center().y);
        let end = point(bounds.right() - px(1.), bounds.center().y);
        cx.simulate_click(inside, Default::default());
        assert!(cx.opened_url().is_none());
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        cx.simulate_keystrokes("ctrl-c");
        let selection = cx.update(|_, app| app.read_from_clipboard().and_then(|item| item.text()).unwrap());
        assert_eq!(selection, "example.org");
        assert!(cx.opened_url().is_none());

        let shift = gpui::Modifiers { shift: true, ..Default::default() };
        cx.simulate_mouse_down(inside, MouseButton::Left, shift);
        cx.simulate_mouse_move(end, MouseButton::Left, shift);
        cx.simulate_mouse_up(inside, MouseButton::Left, shift);
        assert!(cx.opened_url().is_none());
        cx.simulate_click(inside, shift);
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.org"));
        cx.simulate_mouse_down(inside, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(inside, MouseButton::Right, Default::default());
        cx.update(|window, app| {
            assert!(matches!(shell.read(app).menu.as_ref().map(|menu| &menu.kind), Some(MenuKind::WebLink(url, _)) if url.as_ref() == "https://example.org"));
            shell.update(app, |shell, cx| shell.run_menu("copy-link", window, cx));
            assert_eq!(app.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("https://example.org"));
        });
    }

    #[gpui::test]
    fn session_tabs_can_be_reordered_and_scrolled(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("grok-tab-scroll-{}", std::process::id()));
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.display_settings_path = dir.join("settings.json");
            shell.active_id = Some("a".into());
            shell.open_tabs = ["a", "b"].map(String::from).to_vec();
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        let a = cx.debug_bounds("tab-item-a").unwrap();
        let b = cx.debug_bounds("tab-item-b").unwrap();
        let after_b = point(b.center().x + px(20.), b.center().y);
        cx.simulate_mouse_down(a.center(), MouseButton::Left, Default::default());
        cx.simulate_mouse_move(after_b, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(after_b, MouseButton::Left, Default::default());
        cx.update(|window, app| {
            assert_eq!(shell.read(app).open_tabs, ["b", "a"]);
            assert_eq!(shell.read(app).active_id.as_deref(), Some("a"));
            window.draw(app).clear();
        });
        assert_eq!(DesktopSettings::load_from(&dir.join("settings.json")).open_tabs, ["b", "a"]);
        let a = cx.debug_bounds("tab-item-a").unwrap();
        let b = cx.debug_bounds("tab-item-b").unwrap();
        let before_b = point(b.center().x - px(20.), b.center().y);
        cx.simulate_mouse_down(a.center(), MouseButton::Left, Default::default());
        cx.simulate_mouse_move(before_b, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(before_b, MouseButton::Left, Default::default());
        cx.update(|window, app| {
            assert_eq!(shell.read(app).open_tabs, ["a", "b"]);
            shell.update(app, |shell, cx| {
                shell.open_tabs.extend((0..12).map(|index| format!("extra-{index}")));
                cx.notify();
            });
            window.draw(app).clear();
        });
        let strip = cx.debug_bounds("session-tabs").unwrap();
        let thumb_start = point(strip.left() + px(8.), strip.bottom() + px(4.));
        let thumb_end = point(strip.right() - px(8.), thumb_start.y);
        cx.update(|_, app| assert!(shell.read(app).tab_scroll.max_offset().width > px(0.)));
        cx.simulate_mouse_down(thumb_start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(thumb_end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(thumb_end, MouseButton::Left, Default::default());
        cx.update(|window, app| {
            let scroll = &shell.read(app).tab_scroll;
            assert_eq!(scroll.offset().x, -scroll.max_offset().width);
            window.draw(app).clear();
        });
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: strip.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1000.))),
            ..Default::default()
        });
        cx.update(|_, app| assert_eq!(shell.read(app).tab_scroll.offset().x, px(0.)));
        std::fs::remove_file(dir.join("settings.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[gpui::test]
    fn tab_context_menu_closes_only_the_selected_tabs_and_keeps_background_runs(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("grok-tab-menu-{}", std::process::id()));
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.display_settings_path = dir.join("settings.json");
            shell.active_id = Some("c".into());
            shell.drafts.insert("c".into(), SharedString::default());
            for (id, cwd) in [("a", "project"), ("b", "project"), ("c", "another")] {
                shell.open_tabs.push(id.into());
                shell.sessions.push(SessionRow {
                    id: id.into(), cwd: dir.join(cwd).to_string_lossy().into_owned(), title: id.into(),
                    summary: String::new(), created_at: String::new(), updated_at: String::new(),
                    model: String::new(), effort: String::new(), context_cap: 0, messages: 0, dir: dir.join(id),
                });
            }
            shell.runs.entry("a".into()).or_insert_with(SessionRun::new).prompt_in_flight = true;
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| {
            window.draw(app).clear();
            let shell = shell.read(app);
            assert_eq!(shell.tab_close_targets("b", "tab-close-current"), ["b"]);
            assert_eq!(shell.tab_close_targets("b", "tab-close-others"), ["a", "c"]);
            assert_eq!(shell.tab_close_targets("b", "tab-close-left"), ["a"]);
            assert_eq!(shell.tab_close_targets("b", "tab-close-right"), ["c"]);
            assert_eq!(shell.tab_close_targets("b", "tab-close-project"), ["a", "b"]);
            assert_eq!(shell.tab_close_targets("b", "tab-close-all"), ["a", "b", "c"]);
        });
        let tab = cx.debug_bounds("tab-item-b").unwrap().center();
        cx.simulate_mouse_down(tab, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(tab, MouseButton::Right, Default::default());
        cx.update(|window, app| {
            window.draw(app).clear();
            let shell = shell.read(app);
            assert!(matches!(shell.menu.as_ref().map(|menu| &menu.kind), Some(MenuKind::Tab(id)) if id == "b"));
            assert_eq!(shell.active_id.as_deref(), Some("c"));
        });
        let project_item = cx.debug_bounds("menu-tab-close-project").unwrap().center();
        cx.simulate_click(project_item, Default::default());
        cx.update(|window, app| {
            window.draw(app).clear();
            let shell = shell.read(app);
            assert_eq!(shell.open_tabs, ["c"]);
            assert_eq!(shell.sessions.len(), 3);
            assert!(shell.runs.get("a").is_some_and(SessionRun::sending));
        });
        let tab = cx.debug_bounds("tab-item-c").unwrap().center();
        cx.simulate_mouse_down(tab, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(tab, MouseButton::Right, Default::default());
        cx.update(|window, app| window.draw(app).clear());
        let all_item = cx.debug_bounds("menu-tab-close-all").unwrap().center();
        cx.simulate_click(all_item, Default::default());
        cx.update(|_, app| {
            let shell = shell.read(app);
            assert!(shell.open_tabs.is_empty() && shell.active_id.is_none());
            assert_eq!(shell.sessions.len(), 3);
            assert!(shell.runs.get("a").is_some_and(SessionRun::sending));
        });
        std::fs::remove_file(dir.join("settings.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[gpui::test]
    fn changed_files_summary_waits_until_the_current_run_is_idle(cx: &mut gpui::TestAppContext) {
        const ID: &str = "deferred-files-fixture";
        let edit = |shell: &mut Shell, id: &str| {
            let input = serde_json::json!({"path": format!("src/{id}.rs"), "old_string": "old", "new_string": "new"}).to_string();
            Shell::upsert_tool_line(&mut shell.lines, id.into(), "search_replace".into(), "edit".into(), input, "ok".into(), "completed".into());
        };
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some(ID.into());
            shell.settings.general.show_thinking = true;
            shell.append_stream(Role::User, "Earlier request".into());
            edit(&mut shell, "earlier");
            let mut run = SessionRun::new();
            run.pending_file_summary_from = Some(shell.session_lines(ID).len());
            run.prompt_in_flight = true;
            shell.runs.insert(ID.into(), run);
            shell.append_stream(Role::User, "Current request".into());
            shell.append_stream(Role::Thought, "Working".into());
            edit(&mut shell, "before-guidance");
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        assert!(cx.debug_bounds("turn-file-list-0").is_some());
        assert!(cx.debug_bounds("turn-file-list-2").is_none());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.runs.get_mut(ID).unwrap().steer_pending = Some(QueuedTurn { id: 1, text: "Guidance".into(), images: vec![], files: vec![] });
                shell.finish_interject(ID, true, "", cx);
                edit(shell, "after-guidance");
                shell.apply_session_live(ID, LiveEvent::TurnFinished, cx);
                shell.apply_session_live(ID, LiveEvent::BackgroundActivity { busy: true }, cx);
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("turn-file-list-0").is_some());
        assert!(cx.debug_bounds("turn-file-list-2").is_none());
        assert!(cx.debug_bounds("turn-file-list-5").is_none());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.apply_session_live(ID, LiveEvent::BackgroundActivity { busy: false }, cx));
            window.draw(app).clear();
        });
        for selector in ["turn-file-list-0", "turn-file-list-2", "turn-file-list-5"] {
            assert!(cx.debug_bounds(selector).is_some(), "missing settled file summary: {selector}");
        }
    }

    #[gpui::test]
    fn changed_files_scroll_independently_and_thumb_returns_to_first_row(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.active_id = Some("files-fixture".into());
            shell.sessions_loading = false;
            shell.append_stream(Role::User, "Changed files".into());
            for index in 0..18 {
                let input = serde_json::json!({"path": format!("src/file-{index}.rs"), "old_string": "old", "new_string": "new"}).to_string();
                Shell::upsert_tool_line(&mut shell.lines, format!("edit-{index}"), "search_replace".into(), "edit".into(), input, "ok".into(), "completed".into());
            }
            shell.append_stream(Role::Assistant, "First paragraph.\n\n".repeat(26));
            shell.thread_scroll.scroll_to_bottom();
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(800.)));
        cx.update(|window, app| {
            shell.update(app, |shell, cx| { shell.thread_scroll.scroll_to_bottom(); cx.notify(); });
            window.draw(app).clear();
        });
        let list = cx.debug_bounds("turn-file-list-0").unwrap();
        let thread = cx.debug_bounds("view-chat").unwrap();
        assert!(list.top() >= thread.top() && list.bottom() <= thread.bottom() && list.bottom() <= px(800.),
            "list {list:?} must be inside the visible thread {thread:?}");
        let first = cx.debug_bounds("turn-file-0-0").unwrap();
        assert_eq!(list.size.height, px(264.));
        assert_eq!(first.top(), list.top());
        let outer_offset = cx.update(|_, app| shell.read(app).thread_scroll.offset().y);
        assert!(outer_offset < px(0.));
        for delta in [-900., 36.] {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: list.center(), delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
                modifiers: Default::default(), touch_phase: Default::default(),
            });
            cx.update(|window, app| {
                window.draw(app).clear();
                assert_eq!(shell.read(app).thread_scroll.offset().y, outer_offset);
            });
            if delta < 0. { assert_eq!(cx.debug_bounds("turn-file-0-17").unwrap().bottom(), list.bottom()); }
        }
        let thumb = point(list.right() - px(5.), list.bottom() - px(48.));
        cx.simulate_mouse_down(thumb, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(point(thumb.x, list.top()), MouseButton::Left, Default::default());
        cx.simulate_mouse_up(point(thumb.x, list.top()), MouseButton::Left, Default::default());
        cx.update(|window, app| window.draw(app).clear());
        assert_eq!(cx.debug_bounds("turn-file-0-0").unwrap().top(), list.top());
    }

    #[gpui::test]
    fn composer_toolbar_spans_the_card_and_empty_draft_shrinks_after_long_input(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let settings = DesktopSettings { locale: "zh".into(), ..Default::default() };
            let mut shell = Shell::new_view(settings, Default::default(), Vec::new(), cx);
            shell.active_id = Some("composer-layout".into());
            shell.sessions.push(SessionRow {
                id: "composer-layout".into(), cwd: r"D:\demo".into(), title: "示例".into(),
                model: "grok-4.6".into(), effort: "extra_high".into(), context_cap: 0, messages: 1,
                summary: String::new(), created_at: String::new(), updated_at: String::new(), dir: PathBuf::new(),
            });
            shell
        });
        for (window_width, zoom) in [(2450., 1.), (1450., 1.5), (1024., 1.2)] {
            cx.simulate_resize(gpui::size(px(window_width), px(950.)));
            for (draft, min_height, max_height) in [
                (String::new(), 80., 116.),
                ("很长的一段。".repeat(4000), 200., 254.),
                (String::new(), 80., 116.),
            ] {
                cx.update(|window, app| {
                    window.set_content_zoom(zoom);
                    shell.update(app, |shell, cx| shell.composer.update(cx, |input, cx| input.set_text(draft, cx)));
                    window.draw(app).clear();
                    window.draw(app).clear();
                });
                let card = cx.debug_bounds("composer-card").unwrap();
                let toolbar = cx.debug_bounds("composer-toolbar").unwrap();
                let send = cx.debug_bounds("composer-send").unwrap();
                assert!((px(min_height)..=px(max_height)).contains(&card.size.height),
                    "width {window_width}, zoom {zoom}: {card:?}");
                assert!((px(10.)..=px(16.)).contains(&(card.right() - toolbar.right())), "{toolbar:?} with card {card:?}");
                assert!((px(0.)..=px(18.)).contains(&(toolbar.right() - send.right())), "{send:?} with toolbar {toolbar:?}");
            }
        }
    }

    #[gpui::test]
    fn window_zoom_preserves_chat_completion_and_new_dialog(cx: &mut gpui::TestAppContext) {
        cx.update(bind_keys);
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
            shell.cli_loading = false;
            shell.sessions_loading = false;
            let id = "zoom-fixture".to_owned();
            shell.active_id = Some(id.clone());
            shell.open_tabs.push(id.clone());
            shell.sessions.push(SessionRow {
                id: id.clone(), cwd: r"D:\示例\目录".into(), title: "示例".into(),
                summary: String::new(), created_at: String::new(), updated_at: String::new(),
                model: "grok-4.7".into(), effort: String::new(), context_cap: 0, messages: 1,
                dir: std::env::temp_dir().join(format!("grok-zoom-fixture-{}", std::process::id())),
            });
            shell.append_stream(Role::User, "这轮结束了吗？".into());
            let mut run = SessionRun::new();
            run.prompt_in_flight = true;
            run.sync_run_clock();
            run.set_progress(Some(RunProgress::Thinking));
            shell.runs.insert(id, run);
            window.focus(&shell.composer.read(cx).focus_handle);
            shell
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("ctrl-+");
        cx.update(|window, app| {
            assert!((window.content_zoom() - 1.2_f32.sqrt()).abs() < 1e-6);
            shell.update(app, |shell, _| { shell.pending_zoom_save = None; });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("composer-stop").is_some());
        assert!(cx.debug_bounds("run-status").is_some());
        assert!(cx.debug_bounds("session-zoom-fixture-running").is_some());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.apply_session_live("zoom-fixture", LiveEvent::Assistant("已完成。".into()), cx);
                shell.apply_session_live("zoom-fixture", LiveEvent::TurnFinished, cx);
            });
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("composer-send").is_some());
        assert!(cx.debug_bounds("composer-stop").is_none());
        assert!(cx.debug_bounds("run-status").is_none());
        assert!(cx.debug_bounds("session-zoom-fixture-idle").is_some());

        cx.simulate_keystrokes("ctrl-n");
        cx.update(|window, app| {
            assert_eq!(
                shell.read(app).project_draft.as_ref().unwrap().dirs,
                [r"D:\示例\目录"],
            );
            window.draw(app).clear();
        });
        assert!(cx.debug_bounds("new-chat-card").is_some());
        cx.simulate_keystrokes("ctrl-0");
        cx.update(|window, app| {
            assert_eq!(window.content_zoom(), 1.0);
            shell.update(app, |shell, _| { shell.pending_zoom_save = None; });
        });
    }

    #[test]
    fn live_file_edits_appear_only_after_success_and_survive_partial_updates() {
        let mut lines = Vec::new();
        let input = serde_json::json!({"path":"src/main.rs", "old_string":"old\n", "new_string":"new\nextra\n"}).to_string();
        Shell::upsert_tool_line(&mut lines, "edit-1".into(), "search_replace".into(), "edit".into(), input.clone(), String::new(), "running".into());
        assert!(lines[0].edit.is_none());
        Shell::upsert_tool_line(&mut lines, "edit-1".into(), String::new(), String::new(), String::new(), "ok".into(), "completed".into());
        let edit = lines[0].edit.as_ref().unwrap();
        assert_eq!((edit.add, edit.del), (2, 1));
        assert_eq!(edit.key, "src/main.rs");
        Shell::upsert_tool_line(&mut lines, "edit-2".into(), "search_replace".into(), "edit".into(), input.clone(), String::new(), "running".into());
        Shell::upsert_tool_line(&mut lines, "edit-3".into(), "search_replace".into(), "edit".into(), input, String::new(), "failed".into());
        Shell::settle_tool_lines(&mut lines, "completed");
        assert!(lines[1].edit.is_some());
        assert!(lines[2].edit.is_none());
        Shell::upsert_tool_line(&mut lines, "review".into(), "Edit".into(), "edit".into(), String::new(), String::new(), "running".into());
        Shell::apply_tool_content(&mut lines, "review", serde_json::json!([{ "type":"diff", "path":"src/review.rs", "oldText":"old", "newText":"new\nextra" }]));
        assert!(lines[3].edit.is_none());
        Shell::upsert_tool_line(&mut lines, "review".into(), String::new(), String::new(), String::new(), String::new(), "completed".into());
        assert_eq!(lines[3].edit.as_ref().unwrap().key, "src/review.rs");
        assert_eq!((lines[3].edit.as_ref().unwrap().add, lines[3].edit.as_ref().unwrap().del), (2, 1));
        Shell::upsert_tool_line(&mut lines, "review".into(), String::new(), String::new(), String::new(), String::new(), "failed".into());
        assert!(lines[3].edit.is_none());
    }

    #[test]
    fn model_and_effort_match_the_composer_chip() {
        assert_eq!(pretty_model("grok-4.7-build-fast"), "Grok 4.7 Fast");
        assert_eq!(pretty_effort("xhigh"), "Extra High");
        assert_eq!(pretty_effort("extra-high"), "Extra High");
        assert_eq!(access_label("full", true), "完全访问");
    }

    #[test]
    fn background_sessions_keep_output_and_completion_separate() {
        let mut first = SessionRun::new();
        let mut second = SessionRun::new();
        first.prompt_in_flight = true;
        second.prompt_in_flight = true;
        first.apply_offscreen_event(LiveEvent::Assistant("first ".into()));
        second.apply_offscreen_event(LiveEvent::Assistant("second".into()));
        first.apply_offscreen_event(LiveEvent::Assistant("answer".into()));
        first.apply_offscreen_event(LiveEvent::TurnFinished);
        assert_eq!(first.lines.as_ref().unwrap()[0].body, "first answer");
        assert_eq!(second.lines.as_ref().unwrap()[0].body, "second");
        assert!(!first.sending());
        assert!(second.sending());
        second.apply_offscreen_event(LiveEvent::Failed("connection failed".into()));
        assert_eq!(second.status.render("en"), "connection failed");
        assert!(!second.sending());
    }

    #[test]
    fn failed_dispatch_preserves_the_pending_message_and_attachments() {
        let mut run = SessionRun::new();
        let message = QueuedTurn { id: 1, text: "retry later".into(), images: vec![PathBuf::from("image.png")],
            files: vec![PathBuf::from("notes.txt")] };
        for dispatched in [false, true] {
            run.prompt_in_flight = true;
            run.pending_turn = Some(PendingTurn { item: message.clone(), dispatched });
            assert_eq!(run.apply_activity(LiveEvent::Failed("disconnected".into())), Some("failed"));
            assert!(!run.prompt_in_flight);
            assert!(run.queue_paused);
            assert!(run.take_next_queued().is_none());
            assert_eq!(run.uncertain_steer.contains(&1), dispatched);
            let retried = run.queue.pop_front().unwrap();
            assert_eq!(retried.text, message.text);
            assert_eq!(retried.images, message.images);
            assert_eq!(retried.files, message.files);
        }

        run.prompt_in_flight = true;
        run.pending_turn = Some(PendingTurn { item: message.clone(), dispatched: true });
        assert_eq!(run.apply_activity(LiveEvent::Failed(acp::SERVICE_FORBIDDEN.into())), Some("failed"));
        assert!(run.rejected_403.contains(&1));
        assert!(!run.uncertain_steer.contains(&1));
        assert!(run.take_next_queued().is_none());
        assert_eq!(run.queue.pop_front().unwrap().text, message.text);

        run.prompt_in_flight = true;
        run.pending_turn = Some(PendingTurn { item: message, dispatched: true });
        assert_eq!(run.apply_activity(LiveEvent::TurnFinished), Some("completed"));
        assert!(run.pending_turn.is_none() && run.queue.is_empty());
    }

    #[test]
    fn stop_detaches_old_events_and_serializes_the_next_send() {
        use std::sync::mpsc::channel;
        use std::time::Duration;
        let mut run = SessionRun::new();
        let (started, running) = channel();
        let (finish, wait) = channel();
        let (closed, check_closed) = channel();
        run.spawn_turn(move |events, cancelled| {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst));
            let _ = events.send(LiveEvent::BackgroundActivity { busy: true });
            closed.send(()).unwrap();
        });
        running.recv_timeout(Duration::from_secs(3)).unwrap();
        run.cancel_runtime();
        run.spawn_turn(move |events, _| {
            check_closed.try_recv().expect("previous runtime should already have exited");
            events.send(LiveEvent::TurnFinished).unwrap();
        });
        finish.send(()).unwrap();
        assert!(matches!(run.events.recv_timeout(Duration::from_secs(3)), Ok(LiveEvent::TurnFinished)));
        run.worker.take().unwrap().join().unwrap();
        assert!(run.events.try_recv().is_err());
    }

    #[test]
    fn assistant_labels_follow_tool_and_turn_boundaries() {
        let mut lines = Vec::new();
        Shell::append_stream_line(&mut lines, Role::Assistant, "working".into());
        Shell::upsert_tool_line(&mut lines, "t".into(), "tool".into(), String::new(), String::new(), String::new(), "running".into());
        Shell::append_stream_line(&mut lines, Role::Assistant, "answer".into());
        assert_eq!(assistant_kind(&lines, 0, lines.len(), true), AssistantKind::Progress);
        assert_eq!(assistant_kind(&lines, 2, lines.len(), true), AssistantKind::Live);
        assert_eq!(assistant_kind(&lines, 2, lines.len(), false), AssistantKind::Final);
    }

    #[test]
    fn tool_status_does_not_regress_and_unfinished_tools_settle_with_the_run() {
        let mut run = SessionRun::new();
        let tool = |id: &str, status: &str| LiveEvent::Tool {
            id: id.into(), title: "command".into(), kind: "shell".into(),
            input: String::new(), output: String::new(), status: status.into(),
        };
        run.prompt_in_flight = true;
        run.apply_offscreen_event(tool("one", "running"));
        run.apply_offscreen_event(tool("one", "failed"));
        run.apply_offscreen_event(tool("one", "running"));
        run.apply_offscreen_event(tool("two", "running"));
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: true });
        run.apply_offscreen_event(LiveEvent::TurnFinished);
        assert_eq!(run.lines.as_ref().unwrap()[1].tool_status, "running");
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: false });
        run.apply_offscreen_event(LiveEvent::Thought("final transport fragment".into()));
        let lines = run.lines.unwrap();
        assert_eq!(lines[0].tool_status, "failed");
        assert_eq!(lines[1].tool_status, "completed");
    }

    #[test]
    fn queued_messages_wait_for_completion_and_preserve_attachments() {
        let mut run = SessionRun::new();
        run.prompt_in_flight = true;
        run.queue.push_back(QueuedTurn { id: 1, text: "first".into(), images: vec![], files: vec![PathBuf::from("a.txt")] });
        run.queue.push_back(QueuedTurn { id: 2, text: "second".into(), images: vec![PathBuf::from("b.png")], files: vec![] });
        assert!(run.take_next_queued().is_none());
        run.apply_offscreen_event(LiveEvent::TurnFinished);
        run.opening_history = Some(7);
        assert!(run.take_next_queued().is_none());
        run.opening_history = None;
        let first = run.take_next_queued().unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(first.files, vec![PathBuf::from("a.txt")]);
        run.queue_paused = true;
        assert!(run.take_next_queued().is_none());
        run.queue_paused = false;
        assert_eq!(run.take_next_queued().unwrap().id, 2);
    }

    #[test]
    fn pending_interject_prevents_the_queue_from_overtaking_it() {
        let mut run = SessionRun::new();
        run.prompt_in_flight = true;
        run.steer_pending = Some(QueuedTurn { id: 1, text: "guidance".into(), images: vec![], files: vec![] });
        run.queue.push_back(QueuedTurn { id: 2, text: "later".into(), images: vec![], files: vec![] });
        run.apply_offscreen_event(LiveEvent::TurnFinished);
        assert!(run.take_next_queued().is_none());
        assert!(run.resolve_steer(false).is_none());
        assert_eq!(run.take_next_queued().unwrap().id, 1);
        assert_eq!(run.take_next_queued().unwrap().id, 2);
    }

    #[test]
    fn uncertain_interjection_is_not_sent_again_automatically() {
        let mut run = SessionRun::new();
        run.queue.push_back(QueuedTurn { id: 1, text: "maybe sent".into(), images: vec![], files: vec![] });
        run.queue.push_back(QueuedTurn { id: 2, text: "later".into(), images: vec![], files: vec![] });
        run.uncertain_steer.insert(1);
        assert!(run.take_next_queued().is_none());
        run.uncertain_steer.clear();
        assert_eq!(run.take_next_queued().unwrap().id, 1);
        assert_eq!(run.take_next_queued().unwrap().id, 2);
    }

    #[test]
    fn call_wait_and_return_reservation_do_not_release_queued_messages() {
        let mut run = SessionRun::new();
        run.call_waiting = true; run.prompt_in_flight = true;
        run.queue.push_back(QueuedTurn { id: 1, text: "after audit".into(), images: vec![], files: vec![] });
        run.apply_offscreen_event(LiveEvent::TurnFinished);
        assert!(run.sending()); assert!(run.take_next_queued().is_none());
        run.call_waiting = false; run.call_reserved = true;
        assert!(run.take_next_queued().is_none());
        run.call_reserved = false; assert_eq!(run.take_next_queued().unwrap().id, 1);
    }

    #[gpui::test]
    fn stream_wakes_without_polling_and_drains_bursts_in_order(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let mut shell = Shell::new_view(Default::default(), Default::default(), vec![], cx);
            shell.active_id = Some("stream".into());
            let mut run = SessionRun::new();
            run.prompt_in_flight = true;
            shell.runs.insert("stream".into(), run);
            shell.ensure_pump(cx);
            shell
        });
        cx.run_until_parked();
        let tx = cx.update(|_, app| {
            let shell = shell.read(app);
            acp::LiveSender::new(shell.runs["stream"].tx.clone(), shell.pump.clone())
        });
        let chunks = (0..257).map(|i| format!("{i}中")).collect::<Vec<_>>();
        for chunk in &chunks { tx.send(LiveEvent::Assistant(chunk.clone())).unwrap(); }
        // The first batch is visible before any timer has fired.
        cx.run_until_parked();
        cx.update(|_, app| assert!(shell.read(app).lines[0].body.starts_with("0中")));
        for _ in 0..2 {
            cx.background_executor.advance_clock(std::time::Duration::from_millis(16));
            cx.run_until_parked();
        }
        cx.update(|_, app| assert_eq!(shell.read(app).lines[0].body, chunks.concat()));
    }

    #[gpui::test]
    fn background_wake_between_two_polls_does_not_finish_the_chat(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| Shell::new_view(Default::default(), Default::default(), vec![], cx));
        cx.update(|_, app| shell.update(app, |shell, cx| {
            let mut run = SessionRun::new();
            run.prompt_in_flight = true;
            run.sync_run_clock();
            let started = run.run_started;
            let tx = run.tx.clone();
            shell.runs.insert("turn".into(), run);
            tx.send(LiveEvent::TurnFinished).unwrap();
            shell.drain_events(cx);
            assert!(!shell.runs["turn"].completed && shell.runs["turn"].sending(), "advertised completion between polls");
            tx.send(LiveEvent::BackgroundActivity { busy: true }).unwrap();
            shell.drain_events(cx);
            assert_eq!(shell.runs["turn"].run_started, started);
            assert!(!shell.runs["turn"].prompt_in_flight && shell.runs["turn"].background_busy);
            tx.send(LiveEvent::BackgroundActivity { busy: false }).unwrap();
            shell.drain_events(cx);
            tx.send(LiveEvent::BackgroundActivity { busy: true }).unwrap();
            shell.drain_events(cx);
            assert!(shell.runs["turn"].pending_finish.is_none() && shell.runs["turn"].sending());
            tx.send(LiveEvent::BackgroundActivity { busy: false }).unwrap();
            shell.drain_events(cx);
            let run = shell.runs.get_mut("turn").unwrap();
            run.queue_paused = true;
            run.pending_finish.as_mut().unwrap().0 = std::time::Instant::now();
            shell.drain_events(cx);
            assert!(!shell.runs["turn"].sending() && shell.runs["turn"].completed);
            assert!(shell.runs["turn"].run_started.is_none());
        }));
    }

    #[test]
    fn background_follow_up_keeps_the_session_busy_after_prompt_finishes() {
        let mut run = SessionRun::new();
        run.prompt_in_flight = true;
        run.sync_run_clock();
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: true });
        run.apply_offscreen_event(LiveEvent::TurnFinished);
        assert!(run.sending());
        assert!(run.running_clock().is_some());
        assert!(run.progress.is_some());
        assert!(!run.completed);
        run.apply_offscreen_event(LiveEvent::BackgroundActivity { busy: false });
        assert!(!run.sending());
        assert!(run.running_clock().is_none());
        assert!(run.progress.is_none());
        assert!(run.completed);
    }

}
