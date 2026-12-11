// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use crate::agent::{self, Config, Event};
use crate::runtime::{self, Runtime};
use crate::history::{self, History};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use eframe::egui::{self, Align, Color32, FontFamily, FontId, Frame, Layout, RichText, Stroke, Vec2};
use serde_json::json;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::{path::Path, sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}, time::{Duration, Instant}};

const BG: Color32 = Color32::from_rgb(14, 15, 19);
const SIDE: Color32 = Color32::from_rgb(19, 20, 25);
const CARD: Color32 = Color32::from_rgb(28, 29, 35);
const TEXT_BLOCK: Color32 = Color32::from_rgb(19, 20, 25);
const ACTIVITY_MAX_HEIGHT: f32 = 1200.0;
const WRITE_ACTIVITY_MAX_HEIGHT: f32 = 300.0;
const REASONING_ACTIVITY_MAX_HEIGHT: f32 = 200.0;
const BORDER: Color32 = Color32::from_rgb(42, 44, 54);
const TEXT: Color32 = Color32::from_rgb(229, 231, 238);
const MUTED: Color32 = Color32::from_rgb(147, 152, 169);
const PURPLE: Color32 = Color32::from_rgb(153, 126, 255);
const BUTTON: Color32 = Color32::from_rgb(89, 63, 181);
const GREEN: Color32 = Color32::from_rgb(83, 211, 147);
const RED: Color32 = Color32::from_rgb(244, 118, 128);

// Per-card streaming metrics. OpenAI-compatible streams expose text fragments,
// not token boundaries; byte-based counts are estimates unless usage is reported.
#[derive(Clone, Default, Serialize, Deserialize)]
struct StreamMeter {
    bytes: u64,
    #[serde(skip)]
    first: Option<Instant>,
    #[serde(skip)]
    last: Option<Instant>,
    #[serde(default)]
    duration: Duration,
    exact: Option<u64>,
}
impl StreamMeter {
    fn add(&mut self, bytes: usize, at: Instant) {
        if bytes == 0 { return; }
        self.bytes = self.bytes.saturating_add(bytes as u64);
        self.first = Some(self.first.map_or(at, |t| t.min(at)));
        self.last = Some(self.last.map_or(at, |t| t.max(at)));
        self.duration = self.first.zip(self.last).map_or(Duration::ZERO, |(a, b)| b.saturating_duration_since(a));
    }
    fn label(&self, output: bool) -> Option<String> {
        if self.bytes == 0 && self.exact.is_none() { return None; }
        let seconds = self.duration.as_secs_f64();
        let tokens = self.exact.unwrap_or_else(|| self.bytes.div_ceil(4));
        let rate = if seconds >= 0.1 { format!("{:.1} tok/s", tokens as f64 / seconds) } else { "— tok/s".into() };
        Some(format!("{}{} tok · {}{}", if self.exact.is_some() { "" } else { "~" }, tokens, rate, if output { " (text)" } else { "" }))
    }
}

// History is deserialized from temporary buffers, so roles must own their data.
fn deserialize_role<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let role = String::deserialize(d)?;
    match role.as_str() {
        "user" | "assistant" | "reasoning" | "progress" | "tool" | "subagent" | "error" => Ok(role),
        _ => Err(serde::de::Error::custom("Unknown conversation message role")),
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Message {
    #[serde(deserialize_with = "deserialize_role")]
    role: String,
    text: String, tool: Option<ToolCard>, subagent: Option<SubagentCard>, expanded: bool, meter: StreamMeter,
}
#[derive(Clone, Serialize, Deserialize)]
struct ToolCard {
    id: u64, title: String, name: String, draft: bool, live_output: String,
    output: Option<String>, success: bool, review: Option<String>, output_meter: StreamMeter,
    #[serde(skip)]
    screenshot: Option<egui::TextureHandle>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SubagentCard {
    id: u64,
    title: String,
    #[serde(skip, default = "Instant::now")]
    started: Instant,
    reasoning: String,
    response: String,
    result: Option<SubagentResult>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SubagentResult {
    detail: String,
    success: bool,
    elapsed: Duration,
    tokens: Option<u64>,
    completion_tokens: Option<u64>,
}
impl Message {
    fn new(role: &str, text: String) -> Self { Self { role: role.to_owned(), text, tool: None, subagent: None, expanded: false, meter: StreamMeter::default() } }
}
#[derive(Clone, Serialize, Deserialize)]
struct RunHistory {
    activities: Vec<String>, elapsed: Duration, tokens: u64, status: String, failed: bool,
    running: bool, partial_answer: Option<usize>,
    #[serde(default)]
    context_used: u64,
    #[serde(default)]
    context_capacity: u64,
    #[serde(default)]
    context_estimated: bool,
    #[serde(default)]
    compactions: u32,
}
impl Default for RunHistory {
    fn default() -> Self { Self { activities: Vec::new(), elapsed: Duration::ZERO, tokens: 0,
        status: "Ready".into(), failed: false, running: false, partial_answer: None,
        context_used: 0, context_capacity: 0, context_estimated: true, compactions: 0 } }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Session {
    pub(crate) id: String,
    title: String, messages: Vec<Message>, pinned: bool, custom_title: bool,
    created: u64, updated: u64, draft: String, run: RunHistory,
}
impl Session {
    // Persisted activities have process-local IDs. Never resume or match an
    // old incomplete call after restart; only its display state is restored.
    fn recover(&mut self) -> bool {
        let interrupted = self.run.running || self.messages.iter().any(|m|
            m.tool.as_ref().is_some_and(|t| t.output.is_none()) ||
            m.subagent.as_ref().is_some_and(|a| a.result.is_none()));
        if interrupted {
            if let Some(index) = self.run.partial_answer.take() {
                if let Some(message) = self.messages.get_mut(index) {
                    if message.role == "assistant" { message.role = "progress".into(); }
                }
            }
            self.interrupt_pending_activities();
            self.run.running = false;
            self.run.failed = true;
            self.run.status = "Interrupted by application exit".into();
            self.messages.push(Message::new("error", "The previous task was interrupted. Its saved output is available; unfinished operations were not resumed automatically. Inspect the workspace before retrying.".into()));
        }
        interrupted
    }

    fn push_activity(&mut self, mut message: Message) {
        for previous in &mut self.messages {
            if previous.role == message.role && !previous.tool.as_ref().is_some_and(|t| t.output.is_none()) {
                previous.expanded = false;
            }
        }
        message.expanded = true;
        self.messages.push(message);
    }

    fn tool_draft(&mut self, id: u64, name: &str, arguments: &str, at: Instant) {
        if let Some(message) = self.messages.iter_mut().rev().find(|m| m.tool.as_ref().is_some_and(|t| t.id == id && t.output.is_none())) {
            let tool = message.tool.as_mut().unwrap();
            if tool.draft {
                tool.name.push_str(name);
                tool.title = if tool.name.is_empty() { "Preparing tool".into() } else { tool.name.clone() };
                message.text.push_str(arguments);
                message.meter.add(name.len() + arguments.len(), at);
            }
        } else {
            let mut meter = StreamMeter::default();
            meter.add(name.len() + arguments.len(), at);
            self.push_activity(Message {
                role: "tool".into(), text: arguments.to_owned(), subagent: None, expanded: true, meter,
                tool: Some(ToolCard { id, title: if name.is_empty() { "Preparing tool".into() } else { name.to_owned() },
                    name: name.to_owned(), draft: true, live_output: String::new(), output: None, success: false, review: None, output_meter: StreamMeter::default(), screenshot: None }),
            });
        }
    }

    fn start_tool(&mut self, id: u64, title: String, detail: String) {
        for message in &mut self.messages {
            if message.role == "tool" && !message.tool.as_ref().is_some_and(|t| t.output.is_none()) {
                message.expanded = false;
            }
        }
        if let Some(message) = self.messages.iter_mut().rev().find(|m| m.tool.as_ref().is_some_and(|t| t.id == id && t.output.is_none())) {
            let tool = message.tool.as_mut().unwrap();
            tool.draft = false;
            tool.title = title;
            message.text = detail;
            message.expanded = true;
        } else {
            self.push_activity(Message {
                role: "tool".into(), text: detail, subagent: None, expanded: true, meter: StreamMeter::default(),
                tool: Some(ToolCard { id, title, name: String::new(), draft: false, live_output: String::new(),
                    output: None, success: false, review: None, output_meter: StreamMeter::default(), screenshot: None }),
            });
        }
    }

    fn active_tool(&mut self, id: u64) -> Option<&mut ToolCard> {
        self.messages.iter_mut().rev().filter_map(|m| m.tool.as_mut())
            .find(|t| t.id == id && t.output.is_none())
    }

    fn start_subagent(&mut self, id: u64, title: String, detail: String) {
        self.push_activity(Message {
            role: "subagent".into(), text: detail, tool: None, expanded: true, meter: StreamMeter::default(),
            subagent: Some(SubagentCard { id, title, started: Instant::now(), reasoning: String::new(), response: String::new(), result: None }),
        });
    }

    fn subagent_delta(&mut self, id: u64, reasoning: bool, text: &str, at: Instant) {
        if let Some(message) = self.messages.iter_mut().rev().find(|m| m.subagent.as_ref().is_some_and(|a| a.id == id && a.result.is_none())) {
            message.meter.add(text.len(), at);
            let agent = message.subagent.as_mut().unwrap();
            if reasoning { agent.reasoning.push_str(text); }
            else { agent.response.push_str(text); }
        }
    }

    fn finish_subagent(&mut self, id: u64, result: SubagentResult) {
        if let Some(message) = self.messages.iter_mut().find(|m| m.subagent.as_ref().is_some_and(|a| a.id == id && a.result.is_none())) {
            message.meter.exact = result.completion_tokens;
            message.subagent.as_mut().unwrap().result = Some(result);
        }
    }

    fn interrupt_pending_activities(&mut self) {
        for message in &mut self.messages {
            if let Some(tool) = &mut message.tool {
                if tool.output.is_none() { tool.output = Some("Task ended before this tool reported a result.".into()); tool.success = false; }
            }
            if let Some(agent) = &mut message.subagent {
                if agent.result.is_none() {
                    agent.result = Some(SubagentResult {
                        detail: "Task ended before the subagent reported a result.".into(),
                        success: false, elapsed: agent.started.elapsed().max(message.meter.duration), tokens: None, completion_tokens: None,
                    });
                }
            }
        }
    }
}
enum ConversationAction { Select(usize), Rename(usize), Pin(usize), Duplicate(usize), Delete(usize) }
struct Approval { title: String, detail: String, reply: mpsc::Sender<bool> }

pub struct Agenthera {
    config: Config,
    runtime: Runtime,
    runtime_settings: runtime::Settings,
    semantic: crate::semantic::Engine,
    inference_gate: Arc<AtomicBool>,
    models: Vec<String>,
    settings_tab: usize,
    settings_notice: String,
    profile: crate::profile::Profile,
    profile_path: String,
    sessions: Vec<Session>,
    selected: usize,
    history: Option<History>,
    history_dirty: HashSet<String>,
    history_index_dirty: bool,
    history_due: Instant,
    history_notice: String,
    history_search: String,
    rename: Option<(usize, String)>,
    delete: Option<usize>,
    draft: String,
    markdown: CommonMarkCache,
    composer: crate::composer::Composer,
    settings: bool,
    right_tab: usize,
    activities: Vec<String>,
    files: crate::workspace_tree::WorkspaceTree,
    rx: Option<mpsc::Receiver<Event>>,
    live_answer: Option<usize>,
    live_reasoning: Option<usize>,
    cancel: Arc<AtomicBool>,
    approval: Option<Approval>,
    started: Option<Instant>,
    elapsed: Duration,
    tokens: u64,
    context_used: u64, context_capacity: u64, context_estimated: bool, compactions: u32,
    status: String,
    failed: bool,
}

pub(crate) fn session() -> Session {
    let now = history::timestamp();
    Session { id: history::new_id(), title: "New conversation".into(), messages: Vec::new(),
        pinned: false, custom_title: false, created: now, updated: now, draft: String::new(), run: RunHistory::default() }
}
fn panel(color: Color32) -> Frame { Frame::default().fill(color).inner_margin(14) }
fn card() -> Frame {
    Frame::default().fill(CARD).stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(8).inner_margin(12)
}
fn muted(ui: &mut egui::Ui, s: impl Into<String>) {
    ui.label(RichText::new(s.into()).color(MUTED).size(12.0));
}
fn section(ui: &mut egui::Ui, s: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(s).size(11.0).strong().color(MUTED));
    ui.add_space(5.0);
}
fn primary(ui: &mut egui::Ui, s: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(s).strong().color(Color32::WHITE))
        .fill(BUTTON).min_size(Vec2::new(0.0, 32.0)))
}

impl Agenthera {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("Roboto".into(), Arc::new(egui::FontData::from_static(
            include_bytes!("../assets/fonts/Roboto-Regular.ttf"),
        )));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "Roboto".into());
        fonts.font_data.insert("Roboto Bold".into(), Arc::new(egui::FontData::from_static(
            include_bytes!("../assets/fonts/Roboto-Bold.ttf"),
        )));
        let mut bold_fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
        bold_fallback.insert(0, "Roboto Bold".into());
        fonts.families.insert(crate::composer::bold_family(), bold_fallback);
        // Keep the fixed width font for source code and terminal output.
        fonts.families.entry(FontFamily::Monospace).or_default().push("Roboto".into());
        cc.egui_ctx.set_fonts(fonts);

        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = SIDE;
        style.visuals.extreme_bg_color = TEXT_BLOCK;
        style.visuals.faint_bg_color = TEXT_BLOCK;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.widgets.inactive.bg_fill = CARD;
        style.visuals.widgets.inactive.weak_bg_fill = CARD;
        style.visuals.widgets.hovered.bg_fill = BORDER;
        style.visuals.widgets.hovered.weak_bg_fill = BORDER;
        style.visuals.widgets.active.bg_fill = BUTTON;
        style.visuals.selection.bg_fill = BUTTON;
        style.visuals.selection.stroke = Stroke::new(1.0_f32, TEXT);
        style.spacing.item_spacing = Vec2::new(8.0, 7.0);
        style.spacing.button_padding = Vec2::new(10.0, 6.0);
        style.text_styles.insert(egui::TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
        style.text_styles.insert(egui::TextStyle::Button, FontId::new(13.0, FontFamily::Proportional));
        cc.egui_ctx.set_global_style(style);
        let (prefs, notice) = match runtime::load_preferences() {
            Ok(prefs) => (prefs, String::new()),
            Err(e) => (runtime::Preferences::default(), e),
        };
        let inference_gate = Arc::new(AtomicBool::new(false));
        let (history, mut sessions, selected_id, history_notice) = match History::open() {
            Ok((store, sessions, selected)) => (Some(store), sessions, selected, String::new()),
            Err(error) => (None, Vec::new(), None, format!("Chat saving unavailable: {error}. Existing history was not overwritten.")),
        };
        let mut history_dirty = HashSet::new();
        for chat in &mut sessions {
            if chat.recover() { history_dirty.insert(chat.id.clone()); }
        }
        let mut history_index_dirty = false;
        if sessions.is_empty() {
            let chat = session();
            history_dirty.insert(chat.id.clone());
            sessions.push(chat);
            history_index_dirty = true;
        }
        let selected = selected_id.as_ref().and_then(|id| sessions.iter().position(|s| &s.id == id)).unwrap_or(0);
        let mut app = Self {
            config: prefs.agent,
            runtime_settings: prefs.runtime,
            semantic: crate::semantic::Engine::new(inference_gate.clone()), inference_gate,
            runtime: Runtime::default(),
            models: Vec::new(), settings_tab: 0, settings_notice: notice,
            profile: crate::profile::Profile::load(&cc.egui_ctx), profile_path: String::new(),
            sessions, selected, history, history_dirty, history_index_dirty, history_due: Instant::now(), history_notice, history_search: String::new(),
            rename: None, delete: None, draft: String::new(),
            markdown: CommonMarkCache::default(), composer: crate::composer::Composer::default(),
            settings: false, right_tab: 0, activities: Vec::new(), files: crate::workspace_tree::WorkspaceTree::default(), rx: None,
            live_answer: None, live_reasoning: None,
            cancel: Arc::new(AtomicBool::new(false)), approval: None, started: None,
            elapsed: Duration::ZERO, tokens: 0, context_used: 0, context_capacity: 0, context_estimated: true, compactions: 0, status: "Ready".into(), failed: false,
        };
        if let Err(e) = runtime::ensure_directories() {
            app.settings_notice = e;
        }
        if let Ok(models) = runtime::models(&app.runtime_settings.model_dir) {
            app.models = models;
        }
        app.restore_current();
        app.refresh_files();
        app
    }

    fn busy(&self) -> bool { self.rx.is_some() }

    fn mark_history(&mut self, index: usize, immediate: bool) {
        if let Some(chat) = self.sessions.get_mut(index) {
            chat.updated = history::timestamp();
            self.history_dirty.insert(chat.id.clone());
        }
        if immediate { self.history_due = Instant::now(); }
    }

    fn capture_current(&mut self) {
        let running = self.busy();
        let elapsed = self.started.map(|t| t.elapsed()).unwrap_or(self.elapsed);
        let chat = &mut self.sessions[self.selected];
        chat.draft.clone_from(&self.draft);
        chat.run = RunHistory { activities: self.activities.clone(), elapsed, tokens: self.tokens,
            status: self.status.clone(), failed: self.failed, running, partial_answer: self.live_answer,
            context_used: self.context_used, context_capacity: self.context_capacity, context_estimated: self.context_estimated, compactions: self.compactions };
    }

    fn restore_current(&mut self) {
        let chat = &self.sessions[self.selected];
        self.draft.clone_from(&chat.draft);
        self.activities.clone_from(&chat.run.activities);
        self.elapsed = chat.run.elapsed;
        self.tokens = chat.run.tokens;
        self.context_used = chat.run.context_used; self.context_capacity = chat.run.context_capacity;
        self.context_estimated = chat.run.context_estimated; self.compactions = chat.run.compactions;
        self.status.clone_from(&chat.run.status);
        self.failed = chat.run.failed;
        self.started = None;
        self.live_answer = None;
        self.live_reasoning = None;
        self.markdown = CommonMarkCache::default();
        self.composer = crate::composer::Composer::default();
    }

    fn history_batch(&mut self, all: bool) -> history::Batch {
        self.capture_current();
        history::Batch {
            ids: self.sessions.iter().map(|s| s.id.clone()).collect(),
            selected: self.sessions[self.selected].id.clone(),
            chats: self.sessions.iter().filter(|s| all || self.history_dirty.contains(&s.id)).cloned().collect(),
        }
    }

    fn checkpoint_history(&mut self) {
        let result = self.history.as_mut().and_then(History::poll);
        if let Some(result) = result {
            match result {
                Ok(()) => self.history_notice.clear(),
                Err(error) => {
                    self.history_notice = format!("Chat save failed: {error}. Retrying.");
                    self.history_dirty.extend(self.sessions.iter().map(|s| s.id.clone()));
                    self.history_index_dirty = true;
                    self.history_due = Instant::now() + Duration::from_secs(5);
                }
            }
        }
        if self.history.as_ref().is_none_or(|store| store.busy()) ||
            (self.history_dirty.is_empty() && !self.history_index_dirty) ||
            Instant::now() < self.history_due { return; }
        let batch = self.history_batch(false);
        if let Some(store) = &mut self.history {
            match store.submit(batch) {
                Ok(()) => {
                    self.history_dirty.clear();
                    self.history_index_dirty = false;
                    self.history_due = Instant::now() + Duration::from_secs(2);
                }
                Err(error) => {
                    self.history_notice = format!("Chat save failed: {error}");
                    self.history_due = Instant::now() + Duration::from_secs(5);
                }
            }
        }
    }

    fn new_session(&mut self) {
        if self.busy() { return; }
        self.capture_current();
        self.history_dirty.insert(self.sessions[self.selected].id.clone());
        self.sessions.push(session());
        self.selected = self.sessions.len() - 1;
        self.restore_current();
        self.history_index_dirty = true;
        self.mark_history(self.selected, true);
    }

    fn reset_activity(&mut self) {
        self.activities.clear();
        self.elapsed = Duration::ZERO;
        self.tokens = 0;
        self.context_used = 0; self.context_capacity = 0; self.context_estimated = true; self.compactions = 0;
        self.failed = false;
        self.status = "Ready".into();
    }

    fn refresh_files(&mut self) {
        self.files.refresh(Path::new(&self.config.workspace));
        self.semantic.open(Path::new(&self.config.workspace));
    }

    fn start(&mut self) {
        if self.busy() || self.rename.is_some() || self.delete.is_some() || self.draft.trim().is_empty() { return; }
        let mut config = self.config.clone();
        if config.managed {
            let Some(connection) = &self.runtime.connection else {
                self.settings = true;
                self.settings_tab = 0;
                self.settings_notice = "Load a GGUF model before starting a task.".into();
                return;
            };
            config.endpoint = connection.endpoint.clone();
            config.model = connection.model.clone();
            config.api_key = Some(connection.key.clone());
            config.context_capacity = connection.context;
            config.vision = !self.runtime_settings.projector_path.trim().is_empty();
        }
        if self.inference_gate.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
            self.status = "Semantic Engine is using the model; stop its task or retry when idle.".into();
            return;
        }
        let text = std::mem::take(&mut self.draft);
        let session = &mut self.sessions[self.selected];
        if session.messages.is_empty() && !session.custom_title { session.title = text.chars().take(36).collect(); }
        session.messages.push(Message::new("user", text));
        let history = session.messages.iter().filter(|m| m.role == "user" || m.role == "assistant")
            .map(|m| json!({"role":m.role,"content":m.text})).collect();
        self.reset_activity();
        self.status = "Contacting model".into();
        self.started = Some(Instant::now());
        self.cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(1024);
        self.rx = Some(rx);
        self.live_answer = None;
        self.live_reasoning = None;
        self.mark_history(self.selected, true);
        self.checkpoint_history();
        agent::launch(config, history, tx, self.cancel.clone());
    }

    fn stop(&mut self) {
        if !self.busy() { return; }
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(approval) = self.approval.take() { let _ = approval.reply.send(false); }
        self.status = "Stopping".into();
        self.mark_history(self.selected, true);
    }

    fn finish(&mut self, result: Result<String, String>) {
        self.elapsed = self.started.take().map(|t| t.elapsed()).unwrap_or_default();
        self.rx = None;
        self.inference_gate.store(false, Ordering::Release);
        self.approval = None;
        let chat = &mut self.sessions[self.selected];
        match result {
            Ok(text) => {
                self.status = "Completed".into();
                // Reasoning can arrive after a content fragment. Ensure the
                // final response is the last visible message, preserving its meter.
                if let Some(index) = self.live_answer.take().filter(|&i| i < chat.messages.len()) {
                    let mut message = chat.messages.remove(index);
                    message.role = "assistant".into();
                    message.text = text;
                    chat.messages.push(message);
                } else { chat.messages.push(Message::new("assistant", text)); }
            }
            Err(error) => {
                self.status = "Stopped / error".into();
                self.failed = true;
                if let Some(message) = self.live_answer.take().and_then(|i| chat.messages.get_mut(i)) {
                    message.role = "progress".into();
                }
                chat.messages.push(Message::new("error", error));
            }
        }
        chat.interrupt_pending_activities();
        self.live_reasoning = None;
        self.mark_history(self.selected, true);
    }

    fn drain(&mut self, ctx: &egui::Context) {
        let started = Instant::now();
        let mut received = false;
        for _ in 0..512 {
            if started.elapsed() >= Duration::from_millis(8) { break; }
            let event = match self.rx.as_ref().map(|r| r.try_recv()) {
                Some(Ok(e)) => e,
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.finish(Err("Agent worker disconnected.".into())); break;
                }
                _ => break,
            };
            received = true;
            match event {
                Event::Activity(s) => {
                    if !self.cancel.load(Ordering::Relaxed) && self.approval.is_none() { self.status = s.clone(); }
                    self.activities.push(s);
                    if self.activities.len() > 2048 { self.activities.drain(..1024); }
                }
                Event::WorkspaceChanged(path) => self.files.tool_changed(path.as_deref()),
                Event::Tokens(n) => self.tokens = self.tokens.saturating_add(n),
                Event::CompletionTokens(_) => {},
                Event::Context { used, capacity, estimated, compactions } => {
                    self.context_used = used; self.context_capacity = capacity;
                    self.context_estimated = estimated; self.compactions = compactions;
                },
                Event::RoundStarted => {
                    self.live_answer = None;
                    self.live_reasoning = None;
                }
                Event::Delta { reasoning, text, at } => {
                    let chat = &mut self.sessions[self.selected];
                    let slot = if reasoning { &mut self.live_reasoning } else { &mut self.live_answer };
                    if let Some(index) = *slot {
                        chat.messages[index].text.push_str(&text);
                        chat.messages[index].meter.add(text.len(), at);
                    } else {
                        *slot = Some(chat.messages.len());
                        let mut message = Message::new(if reasoning { "reasoning" } else { "assistant" }, text);
                        message.meter.add(message.text.len(), at);
                        if reasoning { chat.push_activity(message); }
                        else { chat.messages.push(message); }
                    }
                    if !self.cancel.load(Ordering::Relaxed) {
                        self.status = if reasoning { "Reasoning".into() } else { "Generating response".into() };
                    }
                }
                Event::RoundTools => {
                    if let Some(index) = self.live_answer.take() {
                        self.sessions[self.selected].messages[index].role = "progress".into();
                    }
                    self.live_reasoning = None;
                }
                Event::ToolDraft { id, name, arguments, at } => {
                    if let Some(index) = self.live_answer.take() {
                        self.sessions[self.selected].messages[index].role = "progress".into();
                    }
                    self.sessions[self.selected].tool_draft(id, &name, &arguments, at);
                    if !self.cancel.load(Ordering::Relaxed) { self.status = "Generating tool arguments".into(); }
                }
                Event::ToolStarted { id, title, detail } => {
                    self.sessions[self.selected].start_tool(id, title, detail);
                }
                Event::ToolOutput { id, text, at } => {
                    if let Some(tool) = self.sessions[self.selected].active_tool(id) {
                        tool.output_meter.add(text.len(), at);
                        tool.live_output.push_str(&text);
                    }
                }
                Event::SubagentStarted { id, title, detail } => {
                    self.sessions[self.selected].start_subagent(id, title, detail);
                }
                Event::SubagentDelta { id, reasoning, text, at } => {
                    self.sessions[self.selected].subagent_delta(id, reasoning, &text, at);
                }
                Event::SubagentFinished { id, detail, success, elapsed, tokens, completion_tokens } => {
                    self.sessions[self.selected].finish_subagent(id, SubagentResult { detail, success, elapsed, tokens, completion_tokens });
                }
                Event::ToolReview { id, detail } => {
                    if let Some(tool) = self.sessions[self.selected].active_tool(id) {
                        tool.review = Some(detail);
                    }
                }
                Event::Screenshot { id, image } => {
                    let chat = &mut self.sessions[self.selected];
                    if let Some(tool) = chat.active_tool(id) {
                        tool.screenshot = Some(ctx.load_texture(format!("preview-{id}"), image, egui::TextureOptions::LINEAR));
                    }
                    for card in chat.messages.iter_mut().rev().filter_map(|m| m.tool.as_mut())
                        .filter(|t| t.screenshot.is_some()).skip(6) {
                        card.screenshot = None;
                    }
                }
                Event::ToolFinished { id, detail, success } => {
                    if let Some(tool) = self.sessions[self.selected].active_tool(id) {
                        tool.output = Some(detail);
                        tool.success = success;
                        // A discarded streamed call still contains raw arguments, not a started tool description.
                        // Preserve its preview and line count instead of treating JSON as source.
                        if success { tool.live_output = String::new(); }
                    }
                }
                Event::Approval { title, detail, reply } => {
                    if self.cancel.load(Ordering::Relaxed) { let _ = reply.send(false); }
                    else {
                        self.status = "Awaiting approval".into();
                        self.approval = Some(Approval { title, detail, reply });
                    }
                }
                Event::Done(result) => { self.finish(result); break; }
            }
        }
        if received { self.mark_history(self.selected, false); }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("header").resizable(false).frame(panel(SIDE)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("A").size(22.0).strong().color(PURPLE));
                ui.label(RichText::new("Agenthera").size(19.0).strong());
                ui.separator();
                muted(ui, "Programming workspace");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Settings").clicked() { self.settings = true; }
                    ui.separator();
                    muted(ui, format!("{} tokens", self.tokens));
                    if self.context_capacity > 0 {
                        let fraction = self.context_used as f32 / self.context_capacity as f32;
                        ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).desired_width(112.0)
                            .text(format!("{}{:0.0}% ctx", if self.context_estimated { "~" } else { "" }, fraction * 100.0)))
                            .on_hover_text(format!("{} / {} context tokens; {} compactions this turn. Compaction runs at 95% or earlier to reserve generation space.", self.context_used, self.context_capacity, self.compactions));
                    }
                    ui.label(RichText::new(if self.busy() { "Active" } else { "Idle" })
                        .color(if self.busy() { GREEN } else { MUTED }).size(12.0));
                    let model_label = if self.config.managed {
                        if self.runtime.connection.is_some() {
                            Path::new(&self.runtime_settings.model_path).file_name().and_then(|n| n.to_str()).unwrap_or("Loaded model")
                        } else { "Load model" }
                    } else { &self.config.model };
                    if ui.button(model_label.chars().take(34).collect::<String>()).on_hover_text(&self.runtime.status).clicked() {
                        self.settings_tab = 0; self.settings = true;
                    }
                });
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("sidebar").default_size(224.0).size_range(180.0..=300.0)
            .frame(panel(SIDE)).show(ui, |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| {
                    if ui.add_sized([ui.available_width(), 36.0],
                        egui::Button::new(RichText::new("+   New agent task").strong()).fill(BUTTON)).clicked() {
                        self.new_session();
                    }
                });
                section(ui, "WORKSPACE");
                let project = Path::new(&self.config.workspace).file_name()
                    .and_then(|n| n.to_str()).unwrap_or("Workspace");
                ui.label(RichText::new(project).strong());
                ui.label(RichText::new(&self.config.workspace).color(MUTED).size(11.0)).on_hover_text(&self.config.workspace);
                if ui.button("Change workspace").clicked() { self.settings = true; }
                section(ui, "CONVERSATIONS");
                ui.add(egui::TextEdit::singleline(&mut self.history_search).hint_text("Search conversations…").desired_width(f32::INFINITY));
                if !self.history_notice.is_empty() { ui.label(RichText::new(&self.history_notice).color(RED).size(11.0)); }
                egui::ScrollArea::vertical().id_salt("sessions").max_height((ui.ctx().content_rect().height() * 0.46).clamp(180.0, 520.0)).show(ui, |ui| {
                    let mut action = None;
                    let locked = self.busy() || self.rename.is_some() || self.delete.is_some();
                    let mut order: Vec<usize> = (0..self.sessions.len()).rev().collect();
                    order.sort_by_key(|&i| (!self.sessions[i].pinned, std::cmp::Reverse(self.sessions[i].updated)));
                    let query = self.history_search.trim().to_lowercase();
                    for i in order {
                        let session = &self.sessions[i];
                        if !query.is_empty() && !session.title.to_lowercase().contains(&query) { continue; }
                        let title = if session.pinned { format!("★  {}", session.title) } else { session.title.clone() };
                        ui.push_id(&session.id, |ui| {
                            let response = ui.add_enabled(!locked, egui::Button::new(title)
                                .selected(i == self.selected).min_size(Vec2::new(ui.available_width(), 29.0)));
                            if response.clicked() { action = Some(ConversationAction::Select(i)); }
                            response.context_menu(|ui| {
                                ui.add_enabled_ui(!locked, |ui| {
                                    if ui.button("Rename").clicked() {
                                        action = Some(ConversationAction::Rename(i)); ui.close();
                                    }
                                    if ui.button(if session.pinned { "Unpin" } else { "Pin" }).clicked() {
                                        action = Some(ConversationAction::Pin(i)); ui.close();
                                    }
                                    if ui.button("Duplicate").clicked() {
                                        action = Some(ConversationAction::Duplicate(i)); ui.close();
                                    }
                                    if ui.button("Copy transcript").clicked() {
                                        let transcript = session.messages.iter().map(|m| format!("{}: {}",
                                            match m.role.as_str() { "user" => "You", "assistant" | "progress" => "Agenthera", "reasoning" => "Reasoning / progress", "tool" => "Tool", "subagent" => "Subagent", _ => "Error" },
                                            m.text)).collect::<Vec<_>>().join("\n\n");
                                        ui.ctx().copy_text(transcript);
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new("Delete conversation").color(RED)).clicked() {
                                        action = Some(ConversationAction::Delete(i)); ui.close();
                                    }
                                });
                            });
                        });
                    }
                    if let Some(action) = action { self.conversation_action(action); }
                });
                section(ui, "AGENT TOOLS");
                for (name, info) in [
                    ("File explorer", "List workspace entries"),
                    ("Read files", "Inspect source files"),
                    ("Write files", "Reviewed by approval policy"),
                    ("Terminal", "Reviewed by approval policy"),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("•").color(PURPLE));
                        ui.label(name).on_hover_text(info);
                    });
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    muted(ui, "Agenthera  /  0.2.0");
                    ui.separator();
                    if ui.button("Model & workspace settings").clicked() { self.settings = true; }
                    card().show(ui, |ui| {
                        ui.label(RichText::new("Local workspace").strong().color(PURPLE));
                        muted(ui, "Your model. Your files.");
                    });
                });
            });
    }

    fn conversation_action(&mut self, action: ConversationAction) {
        if self.busy() { return; }
        match action {
            ConversationAction::Select(i) => {
                if i == self.selected { return; }
                self.capture_current();
                self.history_dirty.insert(self.sessions[self.selected].id.clone());
                self.selected = i;
                self.restore_current();
                self.history_index_dirty = true;
                self.history_due = Instant::now();
            }
            ConversationAction::Rename(i) => self.rename = Some((i, self.sessions[i].title.clone())),
            ConversationAction::Pin(i) => { self.sessions[i].pinned = !self.sessions[i].pinned; self.mark_history(i, true); }
            ConversationAction::Duplicate(i) => {
                self.capture_current();
                self.history_dirty.insert(self.sessions[self.selected].id.clone());
                let mut copy = self.sessions[i].clone();
                copy.id = history::new_id();
                copy.created = history::timestamp();
                copy.updated = copy.created;
                copy.title = format!("{} (copy)", copy.title);
                copy.pinned = false;
                copy.custom_title = true;
                self.sessions.push(copy);
                self.selected = self.sessions.len() - 1;
                self.restore_current();
                self.history_index_dirty = true;
                self.mark_history(self.selected, true);
            }
            ConversationAction::Delete(i) => self.delete = Some(i),
        }
    }

    fn conversation_dialogs(&mut self, ctx: &egui::Context) {
        let mut close = false;
        let mut save = false;
        if let Some((_, title)) = self.rename.as_mut() {
            egui::Window::new("Rename conversation").collapsible(false).resizable(false)
                .show(ctx, |ui| {
                    let input = ui.text_edit_singleline(title);
                    let enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() { close = true; }
                        if ui.add_enabled(!title.trim().is_empty(), egui::Button::new("Rename")).clicked()
                            || (enter && !title.trim().is_empty()) { save = true; }
                    });
                });
        }
        if close || save {
            if let Some((i, title)) = self.rename.take() {
                if save && !self.busy() {
                    if let Some(session) = self.sessions.get_mut(i) {
                        session.title = title.trim().chars().take(100).collect();
                        session.custom_title = true;
                        self.mark_history(i, true);
                    }
                }
            }
        }
        if let Some(i) = self.delete {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("Delete conversation?").collapsible(false).resizable(false)
                .show(ctx, |ui| {
                    if let Some(session) = self.sessions.get(i) {
                        ui.label(format!("Delete \"{}\" and its messages?", session.title));
                    }
                    muted(ui, "This cannot be undone.");
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() { cancel = true; }
                        if ui.button(RichText::new("Delete").color(RED)).clicked() { confirm = true; }
                    });
                });
            if cancel || confirm { self.delete = None; }
            if confirm && !self.busy() && i < self.sessions.len() {
                self.capture_current();
                let removed = self.sessions.remove(i);
                self.history_dirty.remove(&removed.id);
                if self.sessions.is_empty() {
                    self.sessions.push(session());
                    self.history_dirty.insert(self.sessions[0].id.clone());
                }
                if i == self.selected {
                    self.selected = i.min(self.sessions.len() - 1);
                    self.restore_current();
                } else if i < self.selected { self.selected -= 1; }
                self.history_index_dirty = true;
                self.history_due = Instant::now();
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("inspector").default_size(310.0).size_range(245.0..=460.0)
            .frame(panel(SIDE)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.right_tab, 0, "Files");
                    ui.selectable_value(&mut self.right_tab, 1, "Logs");
                    ui.selectable_value(&mut self.right_tab, 2, "Semantic");
                });
                ui.separator();
                if self.right_tab == 0 {
                    if ui.button("Refresh workspace").clicked() { self.refresh_files(); }
                    egui::ScrollArea::both().id_salt("workspace_tree").auto_shrink([false, false]).show(ui, |ui| {
                        self.files.show(ui);
                    });
                    if let Some((path, directory)) = self.files.take_semantic_selection() {
                        self.semantic.edit_scope(&path, directory);
                        self.right_tab = 2;
                    }
                    return;
                }
                if self.right_tab == 2 { self.semantic.show(ui); return; }
                let elapsed = self.started.map(|t| t.elapsed()).unwrap_or(self.elapsed).as_secs();
                card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if self.busy() { ui.spinner(); }
                        else { ui.label(RichText::new(if self.failed { "Error" } else { "Ready" }).color(if self.failed { RED } else { GREEN })); }
                        ui.label(RichText::new(&self.status).strong());
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        muted(ui, format!("Elapsed  {}m {:02}s", elapsed / 60, elapsed % 60));
                        muted(ui, format!("Tokens  {}", self.tokens));
                    });
                    if self.busy() && ui.button("Stop task").clicked() { self.stop(); }
                });
                section(ui, "RUN LOG");
                egui::ScrollArea::vertical().id_salt("run_log").stick_to_bottom(true).show(ui, |ui| {
                    if self.activities.is_empty() { muted(ui, "Run logs appear here when a task runs."); }
                    for (i, item) in self.activities.iter().enumerate() {
                        ui.label(RichText::new(format!("{:02}  {item}", i + 1)).monospace().size(12.0));
                    }
                });
            });
    }

    fn conversation(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default_margins().frame(panel(BG)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("</>").color(PURPLE).size(20.0).strong());
                ui.vertical(|ui| {
                    ui.label(RichText::new(&self.sessions[self.selected].title).size(17.0).strong());
                    muted(ui, "Autonomous programming agent");
                });
            });
            ui.separator();
            egui::Panel::bottom("composer").resizable(false).frame(Frame::default().fill(BG).inner_margin(6)).show(ui, |ui| {
                centered(ui, 880.0, |ui| {
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let busy = self.busy();
                        let mut send_key = false;
                        egui::ScrollArea::vertical().id_salt("draft_edit").max_height(180.0).show(ui, |ui| {
                            let composer = &mut self.composer;
                            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, width: f32| {
                                composer.layout(ui, buf.as_str(), width)
                            };
                            let input = ui.add_enabled(!busy, egui::TextEdit::multiline(&mut self.draft)
                                .hint_text("Describe what you want the agent to build, debug or improve…")
                                .desired_rows(3).desired_width(f32::INFINITY).frame(Frame::NONE)
                                .layouter(&mut layouter));
                            send_key = input.has_focus() && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));
                            if input.changed() { self.mark_history(self.selected, false); }
                        });
                        ui.horizontal(|ui| {
                            muted(ui, if self.config.auto_approve_workspace { "Workspace auto approval  •  Ctrl + Enter" } else if self.config.review.enabled { "Auto Review  •  Ctrl + Enter" } else { "Manual approval  •  Ctrl + Enter" });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if busy {
                                    if ui.button("Stop").clicked() { self.stop(); }
                                } else if primary(ui, "Send  →").clicked() || send_key {
                                    self.start();
                                }
                            });
                        });
                    });
                });
            });
            let chat_id = self.sessions[self.selected].id.clone();
            let mut expansion_changed = false;
            egui::ScrollArea::vertical().id_salt(("chat", &chat_id)).auto_shrink([false, false])
                .stick_to_bottom(true).show(ui, |ui| {
                centered(ui, 880.0, |ui| {
                    if self.sessions[self.selected].messages.is_empty() {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("A").size(48.0).color(PURPLE).strong());
                            ui.heading("What are we building?");
                            muted(ui, "Give Agenthera a task in your current workspace.");
                        });
                        ui.add_space(24.0);
                        for prompt in ["Inspect this project and explain its architecture.",
                            "Find bugs and propose a focused fix.",
                            "Implement a feature and verify it with tests."] {
                            if ui.add_sized([ui.available_width(), 40.0], egui::Button::new(prompt)).clicked() {
                                self.draft = prompt.into();
                                self.mark_history(self.selected, false);
                            }
                        }
                    }
                    let width = ui.available_width();
                    for (i, message) in self.sessions[self.selected].messages.iter_mut().enumerate() {
                        let expanded = message.expanded;
                        ui.add_space(10.0);
                        ui.push_id(i, |ui| {
                            if message.role == "user" {
                                let avatar = 32.0;
                                let spacing = ui.spacing().item_spacing.x;
                                let max_bubble = (width * 0.76).min((width - avatar - spacing).max(1.0));
                                let bubble = user_bubble_width(ui, &message.text, max_bubble);
                                ui.horizontal_top(|ui| {
                                    ui.add_space((width - bubble - avatar - spacing * 2.0).max(0.0));
                                    self.profile.show(ui, avatar);
                                    ui.allocate_ui_with_layout(Vec2::new(bubble, 0.0), Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(bubble);
                                        ui.set_max_width(bubble);
                                        card().inner_margin(10).show(ui, |ui| {
                                            ui.set_max_width((bubble - 22.0).max(1.0));
                                            render_message(ui, &mut self.markdown, &message.text);
                                        });
                                    });
                                });
                            } else if matches!(message.role.as_str(), "tool" | "reasoning" | "subagent") {
                                let writing = message.tool.as_ref().is_some_and(|tool| tool.name == "write_file" || tool.title.starts_with("Write "));
                                let editing = message.tool.as_ref().is_some_and(|tool| matches!(tool.name.as_str(), "edit_file" | "apply_patch") || tool.title.starts_with("Edit ") || tool.title.starts_with("Patch "));
                                let card_width = if writing || editing { width } else { (width * 0.82).max(width.min(240.0)) };
                                centered(ui, card_width, |ui| {
                                    card().inner_margin(9).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        if let Some(agent) = &message.subagent {
                                            let (status, color, elapsed) = match &agent.result {
                                                None => ("Running", PURPLE, agent.started.elapsed()),
                                                Some(result) if result.success => ("Completed", GREEN, result.elapsed),
                                                Some(result) => ("Interrupted / error", RED, result.elapsed),
                                            };
                                            activity_header(ui, &mut message.expanded,
                                                &format!("Subagent: {}  ·  {}  ·  {:.1}s", agent.title, status, elapsed.as_secs_f32()), color, None, message.meter.label(false).as_deref());
                                            if message.expanded {
                                                activity_body(ui, |ui| {
                                                if agent.result.is_none() { ui.horizontal(|ui| { ui.spinner(); muted(ui, "Assessing command"); }); }
                                                muted(ui, "Assigned task");
                                                plain_output(ui, "subagent_task", &message.text);
                                                if !agent.reasoning.is_empty() {
                                                    muted(ui, "Reasoning");
                                                    activity_text(ui, &mut self.markdown, &agent.reasoning);
                                                }
                                                if !agent.response.is_empty() && agent.result.as_ref().is_none_or(|r| !r.success) {
                                                    muted(ui, if agent.result.is_none() { "Generating verdict" } else { "Raw model output" });
                                                    highlighted_output(ui, "subagent_response", &agent.response, Some("json"));
                                                }
                                                if let Some(result) = &agent.result {
                                                    if let Some(tokens) = result.tokens { muted(ui, format!("Tokens: {tokens}")); }
                                                    muted(ui, "Review result");
                                                    plain_output(ui, "subagent_result", &result.detail);
                                                }
                                                });
                                            }
                                        } else if let Some(tool) = &message.tool {
                                            let (status, color) = match &tool.output {
                                                None if tool.draft => ("Generating", PURPLE),
                                                None => ("Running", PURPLE),
                                                Some(_) if tool.success => ("Completed", GREEN),
                                                Some(_) => ("Failed", RED),
                                            };
                                            let metrics = tool.output_meter.label(true).or_else(|| message.meter.label(false));
                                            let preview = if writing && tool.draft { write_preview(&message.text) } else { None };
                                            let source = if writing {
                                                if tool.draft { preview.as_ref().and_then(|p| p.content.as_deref()) }
                                                else { message.text.split_once("\n\n").map(|(_, text)| text) }
                                            } else if tool.title.starts_with("Read ") {
                                                if tool.success { tool.output.as_deref().map(|text| read_page_parts(text).0) } else { Some(tool.live_output.as_str()) }
                                            } else { None };
                                            let edit_args = if editing && tool.draft { partial_edit_preview(&message.text) } else { None };
                                            let lines = source.map(source_line_count).or_else(|| edit_args.as_ref().map(|p| p.fragments.iter().map(|f| f.old.as_deref().map_or(0, source_line_count) + f.new.as_deref().map_or(0, source_line_count)).sum()));
                                            let title = if let Some(path) = edit_args.as_ref().and_then(|args| args.path.as_deref()) {
                                                format!("{} {path}", if tool.name == "apply_patch" { "Patch" } else { "Edit" })
                                            } else if let Some(path) = preview.as_ref().and_then(|p| p.path.as_deref()) {
                                                format!("Write {path}")
                                            } else { tool.title.clone() };
                                            activity_header(ui, &mut message.expanded, &format!("{}  ·  {}", title, status), color, lines, metrics.as_deref());
                                            if message.expanded {
                                                activity_body_sized(ui, writing || editing, |ui| {
                                                    if let Some(review) = &tool.review {
                                                        muted(ui, "Review");
                                                        plain_output(ui, "review", review);
                                                    }
                                                    muted(ui, if tool.draft { "Generating arguments (preview)" } else { "Arguments" });
                                                    if writing && tool.draft {
                                                        if let Some(preview) = &preview {
                                                            if let Some(content) = &preview.content {
                                                                source_output(ui, "arguments", preview.path.as_deref(), content);
                                                            } else { highlighted_output(ui, "arguments", &message.text, Some("json")); }
                                                        } else { highlighted_output(ui, "arguments", &message.text, Some("json")); }
                                                    } else if tool.title.starts_with("Write ") {
                                                        if let Some((path, content)) = message.text.split_once("\n\n") {
                                                            source_output(ui, "arguments", Some(path), content);
                                                        } else { plain_output(ui, "arguments", &message.text); }
                                                    } else if editing {
                                                        if tool.draft {
                                                            if let Some(preview) = &edit_args {
                                                                render_edit_preview(ui, preview);
                                                            } else { muted(ui, "Waiting for edit arguments…"); }
                                                        } else { plain_output(ui, "arguments", &message.text); }
                                                    } else if tool.draft {
                                                        highlighted_output(ui, "arguments", &message.text, Some("json"));
                                                    } else { plain_output(ui, "arguments", &message.text); }
                                                    if !tool.live_output.is_empty() {
                                                        muted(ui, if tool.output.is_none() { "Live output" } else { "Partial output" });
                                                        if let Some(path) = tool.title.strip_prefix("Read ") {
                                                            file_output(ui, "live_output", &tool.live_output, Some(path));
                                                        } else { plain_output(ui, "live_output", &tool.live_output); }
                                                    }
                                                    if let Some(texture) = &tool.screenshot {
                                                        ui.add(egui::Image::new(texture).max_width(ui.available_width()).shrink_to_fit());
                                                    }
                                                    if let Some(output) = &tool.output {
                                                        muted(ui, "Result");
                                                        if let Some(path) = tool.title.strip_prefix("Read ").filter(|_| tool.success) {
                                                            let (source, footer) = read_page_parts(output);
                                                            file_output(ui, "result", source, Some(path));
                                                            if let Some(footer) = footer { muted(ui, footer); }
                                                        } else { plain_output(ui, "result", output); }
                                                    }
                                                });
                                            }
                                        } else {
                                            activity_header(ui, &mut message.expanded, "Reasoning / progress", MUTED, None, message.meter.label(false).as_deref());
                                            if message.expanded {
                                                egui::ScrollArea::vertical().id_salt("activity_body")
                                                    .max_height(REASONING_ACTIVITY_MAX_HEIGHT)
                                                    .min_scrolled_height(REASONING_ACTIVITY_MAX_HEIGHT)
                                                    .auto_shrink([false, true]).stick_to_bottom(true)
                                                    .show(ui, |ui| activity_text(ui, &mut self.markdown, &message.text));
                                            }
                                        }
                                    });
                                });
                            } else {
                                ui.horizontal_top(|ui| {
                                    crate::profile::bot(ui, 32.0);
                                    ui.vertical(|ui| {
                                        ui.set_max_width((width - 40.0).max(1.0));
                                        ui.label(RichText::new(if message.role == "assistant" || message.role == "progress" { "Agenthera" } else { "Task error" })
                                            .strong().color(if message.role == "assistant" || message.role == "progress" { PURPLE } else { RED }));
                                        render_message(ui, &mut self.markdown, &message.text);
                                    });
                                });
                            }
                        });
                        expansion_changed |= message.expanded != expanded;
                    }
                    if self.busy() {
                        ui.add_space(12.0);
                        ui.vertical_centered(|ui| {
                            ui.spinner();
                            muted(ui, &self.status);
                        });
                    }
                    ui.add_space(12.0);
                });
            });
            if expansion_changed { self.mark_history(self.selected, false); }
        });
    }

    fn settings(&mut self, ctx: &egui::Context) {
        let mut open = self.settings;
        let busy = self.busy() || self.inference_gate.load(Ordering::Acquire);
        let active = self.runtime.active();
        egui::Window::new("Settings").open(&mut open).collapsible(false)
            .default_width(620.0).default_height(540.0).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (i, name) in ["Models", "Inference", "Agent", "Workspace", "Runtime logs", "Profile", "About"].iter().enumerate() {
                        ui.selectable_value(&mut self.settings_tab, i, *name);
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                    match self.settings_tab {
                        0 => {
                            section(ui, "MODEL PROVIDER");
                            ui.add_enabled_ui(!active && !busy, |ui| {
                                ui.horizontal(|ui| {
                                    ui.selectable_value(&mut self.config.managed, true, "Managed llama.cpp");
                                    ui.selectable_value(&mut self.config.managed, false, "External server");
                                });
                            });
                            if self.config.managed {
                                card().show(ui, |ui| {
                                    ui.label(RichText::new(&self.runtime.status).strong()
                                        .color(if self.runtime.connection.is_some() { GREEN } else { TEXT }));
                                    if active && self.runtime.connection.is_none() { ui.spinner(); }
                                    if let Some(c) = &self.runtime.connection { muted(ui, &c.endpoint); }
                                    ui.horizontal(|ui| {
                                        if ui.add_enabled(!busy && !active && !self.runtime_settings.model_path.is_empty(),
                                            egui::Button::new("Load model").fill(BUTTON)).clicked() {
                                            self.runtime.load(self.runtime_settings.clone());
                                        }
                                        if ui.add_enabled(!busy && active, egui::Button::new("Unload / cancel")).clicked() {
                                            self.runtime.unload();
                                        }
                                    });
                                });
                                ui.add_enabled_ui(!busy && !active, |ui| {
                                    muted(ui, format!("Application root: {}", runtime::app_root().display()));
                                    ui.label("llama-server executable");
                                    ui.add(egui::TextEdit::singleline(&mut self.runtime_settings.executable).desired_width(f32::INFINITY));
                                    muted(ui, format!("Resolved: {}", runtime::resolve(&self.runtime_settings.executable).display()));
                                    ui.hyperlink_to("Official llama.cpp binaries", "https://github.com/ggml-org/llama.cpp/releases");
                                    muted(ui, "Install the runtime in the root runtime directory. Keep its libraries beside the executable.");
                                    if ui.button("Restore default paths").clicked() {
                                        self.runtime_settings.executable = runtime::default_executable();
                                        self.runtime_settings.model_dir = "models".into();
                                        self.runtime_settings.model_path.clear();
                                        self.runtime_settings.projector_path.clear();
                                        self.models = runtime::models("models").unwrap_or_default();
                                    }
                                    ui.label("Model library directory");
                                    ui.horizontal(|ui| {
                                        ui.text_edit_singleline(&mut self.runtime_settings.model_dir);
                                        if ui.button("Scan").clicked() {
                                            match runtime::models(&self.runtime_settings.model_dir) {
                                                Ok(models) => { self.settings_notice = format!("Found {} GGUF files.", models.len()); self.models = models; }
                                                Err(e) => { self.models.clear(); self.settings_notice = e; }
                                            }
                                        }
                                    });
                                    muted(ui, format!("Resolved: {}", runtime::resolve(&self.runtime_settings.model_dir).display()));
                                    if !self.models.is_empty() {
                                        egui::ComboBox::from_id_salt("model_library")
                                            .selected_text(if self.runtime_settings.model_path.is_empty() { "Select a discovered GGUF" } else {
                                                Path::new(&self.runtime_settings.model_path).file_name()
                                                    .and_then(|p| p.to_str()).unwrap_or("Selected model")
                                            }).width(480.0).show_ui(ui, |ui| {
                                                for path in &self.models {
                                                    let label = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
                                                    ui.selectable_value(&mut self.runtime_settings.model_path, path.clone(), label).on_hover_text(path);
                                                }
                                            });
                                    }
                                    ui.label("GGUF model path");
                                    ui.add(egui::TextEdit::singleline(&mut self.runtime_settings.model_path).desired_width(f32::INFINITY));
                                    ui.label("Vision projector path (optional)");
                                    ui.add(egui::TextEdit::singleline(&mut self.runtime_settings.projector_path).hint_text("Matching mmproj GGUF for screenshot input").desired_width(f32::INFINITY));
                                    section(ui, "MODEL LOAD PARAMETERS");
                                    ui.horizontal(|ui| {
                                        ui.label("Context tokens");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.context).range(512..=262144).speed(256));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("GPU layers");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.gpu_layers).range(0..=999));
                                        muted(ui, "0 = CPU, 99 = most/all layers");
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("CPU threads");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.threads).range(1..=256));
                                        ui.label("Batch");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.batch).range(32..=4096).speed(32));
                                    });
                                    ui.checkbox(&mut self.runtime_settings.flash, "Force flash attention (supported builds only)");
                                });
                                muted(ui, "Unload before changing model or hardware settings.");
                            } else {
                                ui.add_enabled_ui(!busy, |ui| {
                                    ui.label("OpenAI compatible HTTP base URL");
                                    ui.add(egui::TextEdit::singleline(&mut self.config.endpoint).desired_width(f32::INFINITY));
                                    ui.label("Model ID");
                                    ui.text_edit_singleline(&mut self.config.model);
                                    ui.checkbox(&mut self.config.vision, "Send screenshot images to this vision model");
                                    ui.horizontal(|ui| { ui.label("Model context capacity"); ui.add(egui::DragValue::new(&mut self.config.context_capacity).range(512..=262144).speed(256)); });
                                    muted(ui, "Match the external server context window. Managed models use the loaded runtime capacity automatically.");
                                    muted(ui, "Optional API key: AGENTHERA_API_KEY environment variable.");
                                });
                            }
                        }
                        1 => {
                            section(ui, "SAMPLING PARAMETERS");
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.add(egui::Slider::new(&mut self.config.temperature, 0.0..=2.0).text("Temperature"));
                                ui.add(egui::Slider::new(&mut self.config.top_p, 0.0..=1.0).text("Top P"));
                                ui.add_enabled_ui(self.config.managed, |ui| {
                                    ui.add(egui::Slider::new(&mut self.config.top_k, 0..=200).text("Top K"));
                                    ui.add(egui::Slider::new(&mut self.config.min_p, 0.0..=1.0).text("Min P"));
                                    ui.add(egui::Slider::new(&mut self.config.repeat_penalty, 0.8..=2.0).text("Repeat penalty"));
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Maximum output tokens");
                                    let unlimited = self.config.max_tokens == -1;
                                    if unlimited {
                                        ui.label("-1 (Unlimited)");
                                        if ui.button("Set limit").clicked() { self.config.max_tokens = Config::default().max_tokens; }
                                    } else {
                                        ui.add(egui::DragValue::new(&mut self.config.max_tokens).range(1..=32768).speed(128));
                                        if ui.button("Unlimited (-1)").clicked() { self.config.max_tokens = -1; }
                                    }
                                });
                                muted(ui, "Unlimited removes the configured output cap; each request is still bounded by remaining context. Context compacts at 95% or earlier to reserve output space.");
                                if ui.button("Reset sampling").clicked() {
                                    let defaults = Config::default();
                                    self.config.temperature = defaults.temperature; self.config.top_p = defaults.top_p;
                                    self.config.top_k = defaults.top_k; self.config.min_p = defaults.min_p;
                                    self.config.repeat_penalty = defaults.repeat_penalty; self.config.max_tokens = defaults.max_tokens;
                                }
                            });
                        }
                        2 => {
                            section(ui, "AGENT BEHAVIOR");
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("Maximum tool rounds");
                                    ui.add(egui::DragValue::new(&mut self.config.max_rounds).range(1..=128));
                                    ui.label("Parallel file tools");
                                    ui.add(egui::DragValue::new(&mut self.config.max_parallel_tools).range(1..=8));
                                });
                                ui.checkbox(&mut self.config.batch_tool_calls, "Batch multiple tool calls per model response");
                                muted(ui, "Off: finish each write before generating the next. On: independent tools may be generated together and executed concurrently.");
                                ui.horizontal(|ui| {
                                    ui.label("Model inactivity timeout (seconds)");
                                    ui.add(egui::DragValue::new(&mut self.config.timeout_secs).range(30..=3600));
                                    ui.label("Command timeout (seconds)");
                                    ui.add(egui::DragValue::new(&mut self.config.command_timeout_secs).range(10..=3600));
                                });
                                muted(ui, "The model timeout applies to idle network reads/writes, not total generation time. CLI review requests retain a separate bounded request deadline.");
                                ui.label("Additional system instructions");
                                ui.add(egui::TextEdit::multiline(&mut self.config.instructions).desired_rows(8).desired_width(f32::INFINITY));
                                section(ui, "COMMAND ISOLATION");
                                ui.label(crate::sandbox::backend_label());
                                ui.checkbox(&mut self.config.sandbox_workspace_writes, "Allow commands to modify the selected workspace");
                                muted(ui, "OS isolation is mandatory. Network and host home access are disabled. Missing or failed sandbox backends never run commands directly on the host. Windows requires Windows Sandbox and its CLI; install portable tools inside the workspace or use guest system tools.");
                                section(ui, "TOOL APPROVAL");
                                ui.checkbox(&mut self.config.auto_approve_workspace, "Automatically approve workspace tools");
                                muted(ui, "Trust the selected project for file operations and isolated commands without a separate reviewer. Commands may modify or delete workspace contents when workspace writes are enabled. Sensitive direct file access and semantic proposal approval remain protected.");
                                ui.add_enabled_ui(!self.config.auto_approve_workspace, |ui| {
                                ui.checkbox(&mut self.config.review.enabled, "Auto Review");
                                muted(ui, "Each CLI command is assessed by a separate, tool-free LLM review agent using the loaded model. Only deterministically eligible commands can be automatically approved. Unknown, high and critical risk commands require confirmation.");
                                ui.add_enabled_ui(self.config.review.enabled, |ui| {
                                    ui.checkbox(&mut self.config.review.workspace_edits, "Automatically approve ordinary workspace source edits");
                                    ui.checkbox(&mut self.config.review.low_risk_commands, "Automatically accept low risk CLI reviewer verdicts");
                                    ui.checkbox(&mut self.config.review.rust_commands, "Automatically approve trusted Rust project commands");
                                    muted(ui, "Enable these only for trusted workspaces. Builds and tests can execute project code inside the sandbox and may modify the selected workspace.");
                                });
                                if !self.config.review.enabled {
                                    muted(ui, "Manual mode: all file writes and terminal commands require approval.");
                                }
                                });
                            });
                        }
                        3 => {
                            section(ui, "PROJECT");
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.label("Workspace directory");
                                ui.add(egui::TextEdit::singleline(&mut self.config.workspace).desired_width(f32::INFINITY));
                                if primary(ui, "Refresh workspace").clicked() { self.refresh_files(); }
                                section(ui, "WORKSPACE AGENT MEMORY");
                                ui.checkbox(&mut self.config.workspace_memory, "Use persistent workspace objectives and memory");
                                muted(ui, "Created on the first chat turn: .agenthera/agent.toml (editable objective, instructions and notes) and agent-memory.json (local task checkpoints). Memory is not shared with scoped semantic jobs. The ledger stores short task objectives and action records, not raw tool output.");
                            });
                        }
                        4 => {
                            ui.label(RichText::new(&self.runtime.status).strong());
                            for line in &self.runtime.logs {
                                ui.add(egui::Label::new(RichText::new(line).monospace().size(11.0)).wrap());
                            }
                        }
                        5 => {
                            section(ui, "USER PROFILE");
                            self.profile.show(ui, 64.0);
                            ui.label("Profile picture (PNG, JPEG or WebP)");
                            ui.add(egui::TextEdit::singleline(&mut self.profile_path).hint_text("Local image file path").desired_width(f32::INFINITY));
                            ui.horizontal(|ui| {
                                if ui.button("Import picture").clicked() {
                                    self.settings_notice = match self.profile.import(ui.ctx(), self.profile_path.trim().trim_matches('"')) {
                                        Ok(()) => "Profile picture saved locally.".into(), Err(error) => error,
                                    };
                                }
                                if ui.button("Remove picture").clicked() {
                                    self.settings_notice = match self.profile.remove() { Ok(()) => "Profile picture removed.".into(), Err(error) => error };
                                }
                            });
                            muted(ui, "Pictures are resized locally and stored beside application settings. They are not sent to the model.");
                            section(ui, "AGENTHERA");
                            crate::profile::bot(ui, 64.0);
                        }
                        _ => {
                            ui.heading("Agenthera");
                            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                            ui.separator();
                            ui.label("Copyright (c) 2026 Artithera and Agenthera contributors.");
                            ui.label("Originally developed as Agenthera by Artithera.");
                            ui.label("https://github.com/Artithera/Agenthera");
                            if ui.button("Copy original project URL").clicked() {
                                ui.ctx().copy_text("https://github.com/Artithera/Agenthera".into());
                            }
                            ui.label("GNU Affero General Public License, version 3 only, with Section 7 additional terms.");
                            ui.label("This program comes with no warranty. You may redistribute and modify it under the applicable license terms.");
                            ui.collapsing("Copyright and attribution", |ui| {
                                ui.label(include_str!("../NOTICE.md"));
                            });
                            ui.collapsing("Additional license terms", |ui| {
                                ui.label(include_str!("../LICENSE-TERMS.md"));
                            });
                            ui.collapsing("GNU AGPL v3 license", |ui| {
                                ui.label(include_str!("../LICENSE"));
                            });
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Save settings").fill(BUTTON)).clicked() {
                        self.settings_notice = match runtime::save_preferences(&self.config, &self.runtime_settings) {
                            Ok(()) => "Settings saved.".into(),
                            Err(e) => format!("Unable to save settings: {e}"),
                        };
                    }
                    muted(ui, &self.settings_notice);
                });
            });
        self.settings = open;
    }

    fn approval(&mut self, ctx: &egui::Context) {
        let mut decision = None;
        if let Some(a) = &self.approval {
            egui::Window::new("Tool approval required").collapsible(false)
                .default_width(580.0).show(ctx, |ui| {
                    ui.label(RichText::new(&a.title).strong().color(PURPLE));
                    egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&a.detail).monospace().size(12.0)).wrap());
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Deny").clicked() { decision = Some(false); }
                        if primary(ui, "Approve once").clicked() { decision = Some(true); }
                    });
                });
        }
        if let Some(decision) = decision {
            if let Some(a) = self.approval.take() { let _ = a.reply.send(decision); }
        }
    }
}

fn centered(ui: &mut egui::Ui, max_width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let available = ui.available_width();
    let width = available.min(max_width).max(1.0);
    ui.horizontal_top(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        ui.add_space(((available - width) * 0.5 - spacing).max(0.0));
        ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(width);
            ui.set_max_width(width);
            add(ui);
        });
    });
}

fn user_bubble_width(ui: &egui::Ui, text: &str, maximum: f32) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    // Measure only until reaching the cap; do not shape an enormous pasted
    // source line solely to calculate the chat bubble width.
    let mut natural = 0.0_f32;
    for line in text.lines() {
        let sample: String = line.chars().take(512).collect();
        let width = ui.painter().layout_no_wrap(sample, font.clone(), TEXT).size().x;
        natural = natural.max(width);
        if natural + 22.0 >= maximum { return maximum; }
    }
    (natural + 22.0).max(44.0).min(maximum)
}

fn render_message(ui: &mut egui::Ui, cache: &mut CommonMarkCache, text: &str) {
    CommonMarkViewer::new().syntax_theme_dark("base16-ocean.dark").show(ui, cache, text);
}

fn activity_header(ui: &mut egui::Ui, expanded: &mut bool, title: &str, color: Color32, lines: Option<usize>, metrics: Option<&str>) {
    let symbol = if *expanded { "-" } else { "+" };
    let mut toggle = false;
    ui.horizontal(|ui| {
        toggle |= ui.small_button(symbol).clicked();
        if let Some(lines) = lines {
            ui.label(RichText::new(format!("{lines} ln")).monospace().size(11.0).color(MUTED))
                .on_hover_text("Logical source lines currently shown (not wrapped display rows).");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(metrics) = metrics {
                ui.label(RichText::new(metrics).monospace().size(11.0).color(MUTED))
                    .on_hover_text("Generated output token count and average streaming speed. ~ means estimated from UTF-8 bytes; text indicates tool output rather than model inference.");
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                toggle |= ui.add(egui::Button::new(RichText::new(title).color(color).strong()).frame(false).wrap()).clicked();
            });
        });
    });
    if toggle { *expanded = !*expanded; }
    if *expanded { ui.separator(); }
}

fn activity_body(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    activity_body_sized(ui, false, body);
}

fn activity_body_sized(ui: &mut egui::Ui, writing: bool, body: impl FnOnce(&mut egui::Ui)) {
    let viewport = ui.ctx().content_rect().height();
    let height = if writing { WRITE_ACTIVITY_MAX_HEIGHT }
        else { (viewport * 1.10).clamp(480.0, ACTIVITY_MAX_HEIGHT) };
    let mut scroll = egui::ScrollArea::vertical().id_salt("activity_body").max_height(height)
        .auto_shrink([false, true]).stick_to_bottom(true);
    // A maximum alone cannot expand a nested scroll area beyond available space.
    // Reserve the larger scrolling viewport for source previews, shrinking for short files.
    if writing { scroll = scroll.min_scrolled_height(height); }
    scroll.show(ui, body);
}

fn partial_string(input: &str) -> Option<(String, usize, bool)> {
    if !input.starts_with('"') { return None; }
    let mut escaped = false;
    for (i, c) in input.char_indices().skip(1) {
        if escaped { escaped = false; continue; }
        if c == '\\' { escaped = true; continue; }
        if c == '"' {
            let end = i + 1;
            return serde_json::from_str::<String>(&input[..end]).ok().map(|s| (s, end, true));
        }
    }
    // A chunk can end within an escape or a Unicode surrogate pair.
    // At most 12 bytes of a trailing escape need to be held for the next chunk.
    for end in (1..=input.len()).rev().take(13) {
        if !input.is_char_boundary(end) { continue; }
        let candidate = format!("{}\"", &input[..end]);
        if let Ok(s) = serde_json::from_str::<String>(&candidate) { return Some((s, input.len(), false)); }
    }
    None
}

// Decode partial JSON strings in write_file arguments without executing or modifying them.
// Only top-level string fields are expected by this tool.
#[derive(Default)]
struct WritePreview { path: Option<String>, content: Option<String> }

fn write_preview(raw: &str) -> Option<WritePreview> {
    let mut rest = raw.trim_start().strip_prefix('{')?.trim_start();
    let mut preview = WritePreview::default();
    // Both fields may arrive in either order. Preserve already decoded fields
    // even if the next JSON key/value or escape has not arrived yet.
    loop {
        let Some((key, consumed, true)) = partial_string(rest) else { break; };
        let Some(value_text) = rest[consumed..].trim_start().strip_prefix(':') else { break; };
        rest = value_text.trim_start();
        let Some((value, consumed, complete)) = partial_string(rest) else { break; };
        match key.as_str() {
            "path" if complete => preview.path = Some(value),
            "content" => preview.content = Some(value),
            _ => {}
        }
        if !complete { break; }
        let Some(next) = rest[consumed..].trim_start().strip_prefix(',') else { break; };
        rest = next.trim_start();
    }
    Some(preview)
}


#[derive(Default)]
struct EditFragment { old: Option<String>, new: Option<String> }
#[derive(Default)]
struct EditPreview { path: Option<String>, fragments: Vec<EditFragment> }

// A restricted, nonexecuting JSON prefix parser. Decode incomplete string
// values without guessing their missing contents. Objects and arrays retain
// their completed members even if a later field is still being generated.
fn partial_value(input: &str, depth: usize) -> Option<(serde_json::Value, usize, bool)> {
    use serde_json::{Map, Value};
    if depth > 6 { return None; }
    let rest = input.trim_start();
    let leading = input.len() - rest.len();
    let first = rest.as_bytes().first().copied()?;
    if first == b'"' {
        let (value, used, complete) = partial_string(rest)?;
        return Some((Value::String(value), leading + used, complete));
    }
    if first == b'{' || first == b'[' {
        let object = first == b'{';
        let close = if object { '}' } else { ']' };
        let mut map = Map::new();
        let mut items = Vec::new();
        let mut pos = 1;
        let mut complete = false;
        for _ in 0..64 {
            let tail = rest[pos..].trim_start();
            pos = rest.len() - tail.len();
            if tail.starts_with(close) { pos += 1; complete = true; break; }
            let key = if object {
                let Some((key, used, true)) = partial_string(tail) else { break; };
                pos += used;
                let tail = rest[pos..].trim_start();
                if !tail.starts_with(':') { break; }
                pos = rest.len() - tail.len() + 1;
                Some(key)
            } else { None };
            let Some((value, used, ended)) = partial_value(&rest[pos..], depth + 1) else { break; };
            pos += used;
            if let Some(key) = key {
                // A partial path is not a reliable filename or syntax hint.
                if key != "path" || ended { map.insert(key, value); }
            } else { items.push(value); }
            if !ended { break; }
            let tail = rest[pos..].trim_start();
            pos = rest.len() - tail.len();
            if tail.starts_with(close) { pos += 1; complete = true; break; }
            if !tail.starts_with(',') { break; }
            pos += 1;
        }
        return Some((if object { Value::Object(map) } else { Value::Array(items) }, leading + pos, complete));
    }
    let end = rest.find(|c: char| c == ',' || c == '}' || c == ']' || c.is_whitespace()).unwrap_or(rest.len());
    if end == 0 { return None; }
    let value = serde_json::from_str::<Value>(&rest[..end]).ok()?;
    Some((value, leading + end, true))
}
fn partial_edit_preview(raw: &str) -> Option<EditPreview> {
    let (value, _, _) = partial_value(raw, 0)?;
    if !value.is_object() { return None; }
    let path = value["path"].as_str().map(str::to_owned);
    let fragment = |item: &serde_json::Value| EditFragment {
        old: item["old_text"].as_str().map(str::to_owned),
        new: item["new_text"].as_str().map(str::to_owned),
    };
    let fragments = if let Some(edits) = value["edits"].as_array() {
        edits.iter().take(32).filter(|v| v.is_object()).map(fragment).collect()
    } else { vec![fragment(&value)] };
    Some(EditPreview { path, fragments })
}
fn render_edit_preview(ui: &mut egui::Ui, preview: &EditPreview) {
    if let Some(path) = &preview.path { muted(ui, path); }
    else { muted(ui, "Waiting for file path…"); }
    if !preview.fragments.iter().any(|f| f.old.is_some() || f.new.is_some()) {
        muted(ui, "Waiting for source fragments…");
    }
    for (i, fragment) in preview.fragments.iter().enumerate() {
        ui.push_id(i, |ui| {
            if preview.fragments.len() > 1 { muted(ui, format!("Replacement {}", i + 1)); }
            if let Some(old) = &fragment.old {
                ui.label(RichText::new(format!("− {} lines · Original", source_line_count(old))).color(RED));
                if !old.is_empty() { file_output(ui, "edit_old", old, preview.path.as_deref()); }
            }
            if let Some(new) = &fragment.new {
                ui.label(RichText::new(format!("+ {} lines · Replacement", source_line_count(new))).color(GREEN));
                if !new.is_empty() { file_output(ui, "edit_new", new, preview.path.as_deref()); }
                else { muted(ui, "Empty replacement"); }
            }
        });
    }
}

fn activity_text(ui: &mut egui::Ui, cache: &mut CommonMarkCache, text: &str) {
    Frame::default().fill(TEXT_BLOCK).corner_radius(5).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        render_message(ui, cache, text);
    });
}

fn source_output(ui: &mut egui::Ui, id: &str, path: Option<&str>, source: &str) {
    if let Some(path) = path { muted(ui, path); }
    file_output(ui, id, source, path);
}

fn syntax_set() -> &'static syntect::parsing::SyntaxSet {
    use syntect::parsing::{SyntaxDefinition, SyntaxSet};
    static SYNTAX: std::sync::OnceLock<SyntaxSet> = std::sync::OnceLock::new();
    SYNTAX.get_or_init(|| {
        let defaults = SyntaxSet::load_defaults_newlines();
        if defaults.find_syntax_by_extension("css").is_some() { return defaults; }
        // Some syntax packs omit CSS. Keep a bundled grammar for common CSS
        // selectors, declarations, strings, numbers and multiline comments.
        let mut builder = defaults.into_builder();
        if let Ok(css) = SyntaxDefinition::load_from_str(CSS_SYNTAX, true, Some("CSS")) {
            builder.add(css);
        }
        builder.build()
    })
}

const CSS_SYNTAX: &str = r#"%YAML 1.2
---
name: CSS
file_extensions: [css]
scope: source.css
contexts:
  main:
    - include: common
    - match: '@[a-zA-Z_-][\w-]*'
      scope: keyword.control.css
    - match: '[.#]?[a-zA-Z_-][\w-]*'
      scope: entity.name.tag.css
    - match: '\{'
      scope: punctuation.section.block.begin.css
      push: declarations
  declarations:
    - include: common
    - match: '\}'
      scope: punctuation.section.block.end.css
      pop: true
    - match: '[-\w]+(?=\s*:)'
      scope: support.type.property-name.css
    - match: ':'
      scope: punctuation.separator.key-value.css
      push: value
  value:
    - include: common
    - match: '(?=[;}])'
      pop: true
    - match: '#[0-9a-fA-F]{3,8}\b'
      scope: constant.numeric.color.css
    - match: '[+-]?(?:\d*\.\d+|\d+)(?:%|[a-zA-Z]+)?'
      scope: constant.numeric.css
    - match: '[-\w]+(?=\()'
      scope: support.function.css
    - match: '!important\b'
      scope: keyword.other.important.css
    - match: '[-\w]+'
      scope: constant.language.css
  common:
    - match: '/\*'
      scope: punctuation.definition.comment.begin.css
      push:
        - meta_scope: comment.block.css
        - match: '\*/'
          pop: true
    - match: '"'
      push:
        - meta_scope: string.quoted.double.css
        - match: '\\.'
          scope: constant.character.escape.css
        - match: '"'
          pop: true
    - match: "'"
      push:
        - meta_scope: string.quoted.single.css
        - match: '\\.'
          scope: constant.character.escape.css
        - match: "'"
          pop: true
"#;

fn source_syntax<'a>(syntaxes: &'a syntect::parsing::SyntaxSet, language: &str, text: &str) -> &'a syntect::parsing::SyntaxReference {
    // File names (Makefile, Dockerfile, etc.) matter as well as extensions.
    let filename = language.rsplit(['/', '\\']).next().unwrap_or(language);
    let token = Path::new(filename).extension().and_then(|e| e.to_str()).unwrap_or(filename).to_ascii_lowercase();
    syntaxes.find_syntax_by_extension(filename)
        .or_else(|| syntaxes.find_syntax_by_token(&token))
        .or_else(|| {
            let alias = match token.as_str() {
                "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => "js",
                "scss" | "sass" | "less" => "css",
                "htm" | "vue" | "svelte" => "html",
                "jsonc" => "json",
                "yml" => "yaml",
                "psm1" | "psd1" => "ps1",
                _ => return None,
            };
            syntaxes.find_syntax_by_token(alias)
        })
        .or_else(|| text.lines().next().and_then(|line| syntaxes.find_syntax_by_first_line(line)))
        .unwrap_or_else(|| syntaxes.find_syntax_plain_text())
}

fn read_page_parts(text: &str) -> (&str, Option<&str>) {
    if let Some(source) = text.strip_suffix("\n[Output truncated]") { return (source, Some("[Output truncated]")); }
    if let Some((source, tail)) = text.rsplit_once("\n[Output truncated; next byte offset: ") {
        if let Some((next, total)) = tail.strip_suffix(']').and_then(|tail| tail.split_once("; total bytes: ")) {
            if next.parse::<u64>().is_ok() && total.parse::<u64>().is_ok() {
                return (source, Some(&text[source.len()+1..]));
            }
        }
    }
    (text, None)
}

fn source_line_count(text: &str) -> usize {
    // Count physical source lines, not visual rows, JSON escapes or the empty
    // cursor position after a final line ending.
    text.lines().count()
}

fn highlighted_job(text: &str, language: &str, numbered: bool) -> egui::text::LayoutJob {
    use syntect::{easy::HighlightLines, highlighting::ThemeSet, util::LinesWithEndings};
    static THEMES: std::sync::OnceLock<ThemeSet> = std::sync::OnceLock::new();
    let syntaxes = syntax_set();
    let themes = THEMES.get_or_init(ThemeSet::load_defaults);
    let syntax = source_syntax(syntaxes, language, text);
    let mut highlighter = HighlightLines::new(syntax, &themes.themes["base16-ocean.dark"]);
    let mut job = egui::text::LayoutJob::default();
    let digits = if numbered { source_line_count(text).max(1).to_string().len() } else { 0 };
    for (index, line) in LinesWithEndings::from(text).enumerate() {
        if numbered {
            job.append(&format!("{:>digits$} │ ", index + 1), 0.0, egui::text::TextFormat {
                font_id: FontId::monospace(13.0), color: MUTED, ..Default::default()
            });
        }
        // The last streaming fragment can be an incomplete line; supply the
        // virtual newline expected by the newline-aware syntax definitions.
        let padded;
        let input = if line.ends_with('\n') { line } else {
            padded = format!("{line}\n");
            &padded
        };
        let mut remaining = line.len();
        match highlighter.highlight_line(input, syntaxes) {
            Ok(spans) => for (style, span) in spans {
                let take = span.len().min(remaining);
                if take == 0 { break; }
                job.append(&span[..take], 0.0, egui::text::TextFormat {
                    font_id: FontId::monospace(13.0),
                    color: Color32::from_rgb(style.foreground.r, style.foreground.g, style.foreground.b),
                    ..Default::default()
                });
                remaining -= take;
            },
            Err(_) => job.append(line, 0.0, egui::text::TextFormat { font_id: FontId::monospace(13.0), color: TEXT, ..Default::default() }),
        }
    }
    job
}

fn plain_output(ui: &mut egui::Ui, id: &str, text: &str) {
    highlighted_output(ui, id, text, None);
}

fn highlighted_output(ui: &mut egui::Ui, id: &str, text: &str, language: Option<&str>) {
    render_output(ui, id, text, language, false);
}

fn file_output(ui: &mut egui::Ui, id: &str, text: &str, path: Option<&str>) {
    render_output(ui, id, text, Some(path.unwrap_or("")), true);
}

fn render_output(ui: &mut egui::Ui, id: &str, text: &str, language: Option<&str>, numbered: bool) {
    ui.push_id(id, |ui| {
        Frame::default().fill(TEXT_BLOCK).corner_radius(5).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                muted(ui, "Text");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Copy").clicked() { ui.ctx().copy_text(text.to_owned()); }
                });
            });
            ui.add_space(3.0);
            if let Some(language) = language {
                // Cache unchanged output between frames; only new streamed text is highlighted.
                let key = ui.scope_id().with(("highlighted", numbered));
                let job = ui.ctx().data_mut(|data| {
                    let cached = data.get_temp::<(String, String, egui::text::LayoutJob)>(key);
                    if let Some((old, lang, job)) = cached {
                        if old == text && lang == language { return job; }
                    }
                    let job = highlighted_job(text, language, numbered);
                    data.insert_temp(key, (text.to_owned(), language.to_owned(), job.clone()));
                    job
                });
                if numbered {
                    // Keep source rows aligned with line numbers; long lines scroll horizontally.
                    egui::ScrollArea::horizontal().id_salt("source_horizontal").auto_shrink([false, true]).show(ui, |ui| {
                        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                    });
                } else { ui.add(egui::Label::new(job).wrap()); }
            } else {
                let mut job = egui::text::LayoutJob::default();
                for line in text.split_inclusive('\n') {
                    let lower = line.trim_start().to_ascii_lowercase();
                    let color = if line.starts_with("- ") { RED }
                        else if line.starts_with("+ ") { GREEN }
                        else if lower.starts_with("error") || lower.starts_with("fatal") || lower.starts_with("failed") { RED }
                        else if lower.starts_with("warning") { Color32::from_rgb(224, 184, 104) }
                        else if lower.starts_with("finished") || lower.starts_with("success") || lower.starts_with("exit: exit code: 0") || lower.starts_with("exit: exit status: 0") { GREEN }
                        else if lower.starts_with("compiling") || lower.starts_with("running") || lower.starts_with("checking") { PURPLE }
                        else { TEXT };
                    job.append(line, 0.0, egui::text::TextFormat { font_id: FontId::monospace(13.0), color, ..Default::default() });
                }
                ui.add(egui::Label::new(job).wrap());
            }
        });
    });
}

impl eframe::App for Agenthera {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain(ctx);
        self.checkpoint_history();
        self.runtime.poll();
        self.files.poll();
        let mut connection = self.config.clone();
        let ready = if connection.managed {
            if let Some(c) = &self.runtime.connection {
                connection.endpoint = c.endpoint.clone(); connection.model = c.model.clone(); connection.api_key = Some(c.key.clone()); connection.context_capacity = c.context; true
            } else { false }
        } else { !connection.endpoint.is_empty() && !connection.model.is_empty() };
        self.semantic.poll(ready.then_some(connection));
        let interval = if self.busy() || self.semantic.active() { 33 } else if self.runtime.active() && self.runtime.connection.is_none() { 100 } else { 250 };
        ctx.request_repaint_after(Duration::from_millis(interval));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.header(ui);
        self.sidebar(ui);
        self.inspector(ui);
        self.conversation(ui);
        if self.settings { self.settings(&ctx); }
        self.approval(&ctx);
        self.conversation_dialogs(&ctx);
        self.semantic.editor(&ctx);
    }
}

impl Drop for Agenthera {
    fn drop(&mut self) {
        self.stop();
        // Flush the latest state, including any changes made while an earlier
        // checkpoint was being written. An active run is recovered as interrupted.
        if let Some(store) = self.history.take() {
            let batch = self.history_batch(true);
            if let Err(error) = store.close(batch) { eprintln!("Could not save conversation history on exit: {error}"); }
        }
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn session_history_deserializes_from_owned_reader() {
        let chat = session();
        let bytes = serde_json::to_vec(&chat).unwrap();
        let restored: Session = serde_json::from_reader(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(restored.id, chat.id);
        let mut value = serde_json::to_value(&chat).unwrap();
        value["messages"] = json!([Message::new("assistant", "saved reply".into())]);
        let restored: Session = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(restored.messages[0].role, "assistant");
        value["messages"][0]["role"] = json!("invalid");
        assert!(serde_json::from_value::<Session>(value).is_err());
    }

    #[test]
    fn conversation_history_roundtrip_preserves_content_and_metrics() {
        let mut chat = session();
        chat.title = "Persistent project".into(); chat.pinned = true; chat.custom_title = true;
        chat.draft = "next step".into();
        chat.messages.push(Message::new("user", "build it".into()));
        chat.messages.push(Message::new("assistant", "done".into()));
        let now = Instant::now();
        chat.tool_draft(42, "write_file", r#"{"path":"a.rs","content":"fn main() {}"}"#, now);
        chat.tool_draft(42, "", " ", now + Duration::from_secs(1));
        chat.start_tool(42, "Write a.rs".into(), "a.rs\n\nfn main() {}".into());
        let tool = chat.active_tool(42).unwrap();
        tool.review = Some("Approved".into()); tool.output = Some("Wrote file".into()); tool.success = true;
        let loaded: Session = serde_json::from_slice(&serde_json::to_vec(&chat).unwrap()).unwrap();
        assert_eq!(loaded.id, chat.id);
        assert_eq!(loaded.draft, "next step");
        assert!(loaded.pinned && loaded.custom_title);
        assert_eq!(loaded.messages[0].role, "user");
        assert_eq!(loaded.messages[2].text, "a.rs\n\nfn main() {}");
        assert_eq!(loaded.messages[2].meter.label(false), chat.messages[2].meter.label(false));
        assert_eq!(loaded.messages[2].tool.as_ref().unwrap().output.as_deref(), Some("Wrote file"));
    }

    #[test]
    fn interrupted_history_never_reuses_old_tool_ids() {
        let mut chat = session();
        chat.run.running = true;
        chat.messages.push(Message::new("assistant", "partial response".into()));
        chat.run.partial_answer = Some(0);
        chat.tool_draft(1, "write_file", "{", Instant::now());
        assert!(chat.recover());
        assert_eq!(chat.messages[0].role, "progress");
        assert!(!chat.run.running);
        assert!(chat.messages[1].tool.as_ref().unwrap().output.is_some());
        assert!(!chat.recover());
        chat.tool_draft(1, "read_file", "{}", Instant::now());
        assert_eq!(chat.messages.len(), 4);
        assert_eq!(chat.messages[3].tool.as_ref().unwrap().name, "read_file");
    }

    #[test]
    fn newest_activity_expands_independently_by_type() {
        let mut chat = session();
        chat.push_activity(Message::new("reasoning", "first plan".into()));
        chat.push_activity(Message::new("tool", "first tool".into()));
        assert!(chat.messages[0].expanded);
        assert!(chat.messages[1].expanded);
        chat.push_activity(Message::new("tool", "second tool".into()));
        assert!(chat.messages[0].expanded);
        assert!(!chat.messages[1].expanded);
        assert!(chat.messages[2].expanded);
        chat.push_activity(Message::new("reasoning", "second plan".into()));
        assert!(!chat.messages[0].expanded);
        assert!(chat.messages[2].expanded);
        assert!(chat.messages[3].expanded);
    }

    #[test]
    fn subagent_cards_are_independent_and_finish_by_id() {
        let mut chat = session();
        chat.push_activity(Message::new("reasoning", "plan".into()));
        chat.push_activity(Message::new("tool", "command".into()));
        chat.start_subagent(1, "Review".into(), "first".into());
        chat.start_subagent(2, "Review".into(), "second".into());
        assert!(chat.messages[0].expanded);
        assert!(chat.messages[1].expanded);
        assert!(!chat.messages[2].expanded);
        assert!(chat.messages[3].expanded);
        chat.subagent_delta(1, true, "Assess ", Instant::now());
        chat.subagent_delta(1, true, "risk", Instant::now());
        chat.subagent_delta(2, false, "verdict", Instant::now());
        assert_eq!(chat.messages[2].subagent.as_ref().unwrap().reasoning, "Assess risk");
        assert_eq!(chat.messages[3].subagent.as_ref().unwrap().response, "verdict");
        chat.finish_subagent(1, SubagentResult {
            detail: "Ask".into(), success: true, elapsed: Duration::from_secs(1), tokens: Some(42), completion_tokens: Some(12),
        });
        assert_eq!(chat.messages[2].subagent.as_ref().unwrap().result.as_ref().unwrap().detail, "Ask");
        assert!(chat.messages[3].subagent.as_ref().unwrap().result.is_none());
        chat.interrupt_pending_activities();
        assert!(!chat.messages[3].subagent.as_ref().unwrap().result.as_ref().unwrap().success);
    }

    #[test]
    fn tool_streams_are_routed_and_reused_by_id() {
        let mut chat = session();
        chat.tool_draft(10, "write_", "{", Instant::now());
        chat.tool_draft(11, "list_files", "{}", Instant::now());
        chat.tool_draft(10, "file", "\"path\":\"x\"}", Instant::now());
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.messages[0].tool.as_ref().unwrap().name, "write_file");
        chat.start_tool(10, "Write x".into(), "x".into());
        chat.active_tool(10).unwrap().live_output.push_str("output");
        assert_eq!(chat.messages.len(), 2);
        assert!(chat.messages[0].expanded);
        assert!(!chat.messages[0].tool.as_ref().unwrap().draft);
        assert_eq!(chat.messages[0].tool.as_ref().unwrap().live_output, "output");
        assert!(chat.messages[1].tool.as_ref().unwrap().live_output.is_empty());
    }

    #[test]
    fn stream_meter_counts_across_chunks_and_freezes_at_last_delta() {
        let mut meter = StreamMeter::default();
        let now = Instant::now();
        meter.add(3, now);
        meter.add(5, now + Duration::from_secs(1));
        assert_eq!(meter.label(false).as_deref(), Some("~2 tok · 2.0 tok/s"));
        meter.exact = Some(4);
        assert_eq!(meter.label(false).as_deref(), Some("4 tok · 4.0 tok/s"));
        assert!(StreamMeter::default().label(false).is_none());
    }

    #[test]
    fn partial_write_preview_decodes_source_text() {
        let preview = write_preview(r#"{"path":"a.rs","content":"fn main() {\n"#).unwrap();
        assert_eq!(preview.path.as_deref(), Some("a.rs"));
        assert_eq!(preview.content.as_deref(), Some("fn main() {\n"));
        assert_eq!(write_preview(r#"{"content":"hello\u00"#).unwrap().content.as_deref(), Some("hello"));
        let preview = write_preview(r#"{"content":"body {\n color: red;\n}","path":"css/site.CSS"}"#).unwrap();
        assert_eq!(preview.path.as_deref(), Some("css/site.CSS"));
        assert_eq!(preview.content.as_deref(), Some("body {\n color: red;\n}"));
        assert_eq!(preview.content.unwrap().lines().count(), 3);
    }

    #[test]
    fn streaming_edit_preview_decodes_unfinished_fields_in_any_order() {
        let preview = partial_edit_preview(r#"{"new_text":"function f() {\n  return 1;\n","old_text":"function f"#).unwrap();
        assert_eq!(preview.path, None);
        assert_eq!(preview.fragments[0].new.as_deref(), Some("function f() {\n  return 1;\n"));
        assert_eq!(preview.fragments[0].old.as_deref(), Some("function f"));
        let preview = partial_edit_preview(r#"{"edits":[{"old_text":"a","new_text":"b"},{"new_text":"x\n","old_text":"y\u00"#).unwrap();
        assert_eq!(preview.fragments.len(), 2);
        assert_eq!(preview.fragments[0].new.as_deref(), Some("b"));
        assert_eq!(preview.fragments[1].old.as_deref(), Some("y"));
        assert_eq!(preview.fragments[1].new.as_deref(), Some("x\n"));
        let preview = partial_edit_preview(r#"{"old_text":"a","new_text":"","path":"script.js"}"#).unwrap();
        assert_eq!(preview.path.as_deref(), Some("script.js"));
        assert_eq!(preview.fragments[0].new.as_deref(), Some(""));
    }

    #[test]
    fn line_counts_match_physical_source_lines() {
        assert_eq!(source_line_count(""), 0);
        assert_eq!(source_line_count("a\r\nb\r\n"), 2);
        assert_eq!(source_line_count("a\n\nb"), 3);
        assert_eq!(source_line_count("a very long line"), 1);
        let (source, footer) = read_page_parts("a\nb\n[Output truncated; next byte offset: 3; total bytes: 10]");
        assert_eq!(source_line_count(source), 2);
        assert!(footer.unwrap().contains("next byte offset: 3"));
        let preview = write_preview(r#"{"path":"site.css","content":"a\n\nb"#).unwrap();
        assert_eq!(source_line_count(preview.content.as_deref().unwrap()), 3);
    }

    #[test]
    fn css_preview_colors_partial_lines_and_preserves_source() {
        let source = ".card {\n  color: #fff;\n  margin: 10px";
        let job = highlighted_job(source, "css/site.CSS", false);
        assert_eq!(job.text, source);
        let mut colors = Vec::new();
        for section in &job.sections {
            if !colors.contains(&section.format.color) { colors.push(section.format.color); }
        }
        assert!(colors.len() > 1, "CSS must not render as plain text");
        let numbered = highlighted_job(source, "css/site.css", true);
        assert_eq!(numbered.text, "1 │ .card {\n2 │   color: #fff;\n3 │   margin: 10px");
    }

    #[test]
    fn final_answer_does_not_collapse_reasoning() {
        let mut chat = session();
        chat.push_activity(Message::new("reasoning", "plan".into()));
        chat.messages.push(Message::new("assistant", "done".into()));
        assert!(chat.messages[0].expanded);
        assert!(!chat.messages[1].expanded);
    }
}
