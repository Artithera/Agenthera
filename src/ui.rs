use crate::agent::{self, Config, Event};
use crate::runtime::{self, Runtime};
use eframe::egui::{self, Align, Color32, FontFamily, FontId, Frame, Layout, RichText, Stroke, Vec2};
use serde_json::json;
use std::{path::Path, sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}, time::{Duration, Instant}};

const BG: Color32 = Color32::from_rgb(14, 15, 19);
const SIDE: Color32 = Color32::from_rgb(19, 20, 25);
const CARD: Color32 = Color32::from_rgb(25, 27, 34);
const BORDER: Color32 = Color32::from_rgb(42, 44, 54);
const TEXT: Color32 = Color32::from_rgb(229, 231, 238);
const MUTED: Color32 = Color32::from_rgb(147, 152, 169);
const PURPLE: Color32 = Color32::from_rgb(153, 126, 255);
const BUTTON: Color32 = Color32::from_rgb(89, 63, 181);
const GREEN: Color32 = Color32::from_rgb(83, 211, 147);
const RED: Color32 = Color32::from_rgb(244, 118, 128);

#[derive(Clone)]
struct Message { role: &'static str, text: String }
#[derive(Clone)]
struct Session { title: String, messages: Vec<Message>, pinned: bool, custom_title: bool }
enum ConversationAction { Select(usize), Rename(usize), Pin(usize), Duplicate(usize), Delete(usize) }
struct Approval { title: String, detail: String, reply: mpsc::Sender<bool> }

pub struct Agenthera {
    config: Config,
    runtime: Runtime,
    runtime_settings: runtime::Settings,
    models: Vec<String>,
    settings_tab: usize,
    settings_notice: String,
    sessions: Vec<Session>,
    selected: usize,
    rename: Option<(usize, String)>,
    delete: Option<usize>,
    draft: String,
    settings: bool,
    right_tab: usize,
    activities: Vec<String>,
    files: Vec<String>,
    rx: Option<mpsc::Receiver<Event>>,
    cancel: Arc<AtomicBool>,
    approval: Option<Approval>,
    started: Option<Instant>,
    elapsed: Duration,
    tokens: u64,
    status: String,
    failed: bool,
}

fn session() -> Session { Session { title: "New conversation".into(), messages: Vec::new(), pinned: false, custom_title: false } }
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
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = SIDE;
        style.visuals.extreme_bg_color = BG;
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
        cc.egui_ctx.set_style(style);
        let (prefs, notice) = match runtime::load_preferences() {
            Ok(prefs) => (prefs, String::new()),
            Err(e) => (runtime::Preferences::default(), e),
        };
        let mut app = Self {
            config: prefs.agent,
            runtime_settings: prefs.runtime,
            runtime: Runtime::default(),
            models: Vec::new(), settings_tab: 0, settings_notice: notice,
            sessions: vec![session()], selected: 0, rename: None, delete: None, draft: String::new(),
            settings: false, right_tab: 0, activities: Vec::new(), files: Vec::new(), rx: None,
            cancel: Arc::new(AtomicBool::new(false)), approval: None, started: None,
            elapsed: Duration::ZERO, tokens: 0, status: "Ready".into(), failed: false,
        };
        if let Err(e) = runtime::ensure_directories() {
            app.settings_notice = e;
        }
        if let Ok(models) = runtime::models(&app.runtime_settings.model_dir) {
            app.models = models;
        }
        app.refresh_files();
        app
    }

    fn busy(&self) -> bool { self.rx.is_some() }

    fn new_session(&mut self) {
        if self.busy() { return; }
        self.sessions.push(session());
        self.selected = self.sessions.len() - 1;
        self.draft.clear();
        self.reset_activity();
    }

    fn reset_activity(&mut self) {
        self.activities.clear();
        self.elapsed = Duration::ZERO;
        self.tokens = 0;
        self.failed = false;
        self.status = "Ready".into();
    }

    fn refresh_files(&mut self) {
        self.files.clear();
        match std::fs::read_dir(&self.config.workspace) {
            Ok(entries) => {
                for entry in entries.flatten().take(200) {
                    let suffix = if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) { "/" } else { "" };
                    self.files.push(format!("{}{suffix}", entry.file_name().to_string_lossy()));
                }
                self.files.sort();
            }
            Err(e) => self.files.push(format!("Cannot open workspace: {e}")),
        }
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
        }
        let text = std::mem::take(&mut self.draft);
        let session = &mut self.sessions[self.selected];
        if session.messages.is_empty() && !session.custom_title { session.title = text.chars().take(36).collect(); }
        session.messages.push(Message { role: "user", text });
        let history = session.messages.iter().filter(|m| m.role == "user" || m.role == "assistant")
            .map(|m| json!({"role":m.role,"content":m.text})).collect();
        self.reset_activity();
        self.status = "Contacting model".into();
        self.started = Some(Instant::now());
        self.cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        agent::launch(config, history, tx, self.cancel.clone());
    }

    fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(approval) = self.approval.take() { let _ = approval.reply.send(false); }
        self.status = "Stopping".into();
    }

    fn finish(&mut self, result: Result<String, String>) {
        self.elapsed = self.started.take().map(|t| t.elapsed()).unwrap_or_default();
        self.rx = None;
        self.approval = None;
        let (role, text) = match result {
            Ok(text) => { self.status = "Completed".into(); ("assistant", text) }
            Err(error) => { self.status = "Stopped / error".into(); self.failed = true; ("error", error) }
        };
        self.sessions[self.selected].messages.push(Message { role, text });
        self.refresh_files();
    }

    fn drain(&mut self) {
        loop {
            let event = match self.rx.as_ref().map(|r| r.try_recv()) {
                Some(Ok(e)) => e,
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.finish(Err("Agent worker disconnected.".into())); break;
                }
                _ => break,
            };
            match event {
                Event::Activity(s) => { self.status = s.clone(); self.activities.push(s); }
                Event::Tokens(n) => self.tokens = self.tokens.saturating_add(n),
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
    }

    fn header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header").frame(panel(SIDE)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("A").size(22.0).strong().color(PURPLE));
                ui.label(RichText::new("Agenthera").size(19.0).strong());
                ui.separator();
                muted(ui, "Programming workspace");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Settings").clicked() { self.settings = true; }
                    ui.separator();
                    muted(ui, format!("{} tokens", self.tokens));
                    ui.label(RichText::new(if self.busy() { "● Active" } else { "● Idle" })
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

    fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar").default_width(224.0).width_range(180.0..=300.0)
            .frame(panel(SIDE)).show(ctx, |ui| {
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
                egui::ScrollArea::vertical().id_salt("sessions").max_height(220.0).show(ui, |ui| {
                    let mut action = None;
                    let locked = self.busy() || self.rename.is_some() || self.delete.is_some();
                    let mut order: Vec<usize> = (0..self.sessions.len()).rev().collect();
                    order.sort_by_key(|&i| !self.sessions[i].pinned);
                    for i in order {
                        let session = &self.sessions[i];
                        let title = if session.pinned { format!("★  {}", session.title) } else { session.title.clone() };
                        ui.push_id(i, |ui| {
                            let response = ui.add_enabled(!locked, egui::Button::new(title)
                                .selected(i == self.selected).min_size(Vec2::new(ui.available_width(), 29.0)));
                            if response.clicked() { action = Some(ConversationAction::Select(i)); }
                            response.context_menu(|ui| {
                                ui.add_enabled_ui(!locked, |ui| {
                                    if ui.button("Rename").clicked() {
                                        action = Some(ConversationAction::Rename(i)); ui.close_menu();
                                    }
                                    if ui.button(if session.pinned { "Unpin" } else { "Pin" }).clicked() {
                                        action = Some(ConversationAction::Pin(i)); ui.close_menu();
                                    }
                                    if ui.button("Duplicate").clicked() {
                                        action = Some(ConversationAction::Duplicate(i)); ui.close_menu();
                                    }
                                    if ui.button("Copy transcript").clicked() {
                                        let transcript = session.messages.iter().map(|m| format!("{}: {}",
                                            match m.role { "user" => "You", "assistant" => "Agenthera", _ => "Error" },
                                            m.text)).collect::<Vec<_>>().join("\n\n");
                                        ui.ctx().copy_text(transcript);
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new("Delete conversation").color(RED)).clicked() {
                                        action = Some(ConversationAction::Delete(i)); ui.close_menu();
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
                self.selected = i;
                self.draft.clear();
                self.reset_activity();
            }
            ConversationAction::Rename(i) => self.rename = Some((i, self.sessions[i].title.clone())),
            ConversationAction::Pin(i) => self.sessions[i].pinned = !self.sessions[i].pinned,
            ConversationAction::Duplicate(i) => {
                let mut copy = self.sessions[i].clone();
                copy.title = format!("{} (copy)", copy.title);
                copy.pinned = false;
                copy.custom_title = true;
                self.sessions.push(copy);
                self.selected = self.sessions.len() - 1;
                self.draft.clear();
                self.reset_activity();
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
                self.sessions.remove(i);
                if self.sessions.is_empty() { self.sessions.push(session()); }
                if i == self.selected {
                    self.selected = i.min(self.sessions.len() - 1);
                    self.draft.clear();
                    self.reset_activity();
                } else if i < self.selected { self.selected -= 1; }
            }
        }
    }

    fn inspector(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("inspector").default_width(310.0).width_range(245.0..=460.0)
            .frame(panel(SIDE)).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.right_tab, 0, "Activity");
                    ui.selectable_value(&mut self.right_tab, 1, "Files");
                    ui.selectable_value(&mut self.right_tab, 2, "Logs");
                });
                ui.separator();
                if self.right_tab == 1 {
                    if ui.button("Refresh workspace").clicked() { self.refresh_files(); }
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for f in &self.files { ui.label(RichText::new(f).monospace().size(12.0)); }
                    });
                    return;
                }
                let elapsed = self.started.map(|t| t.elapsed()).unwrap_or(self.elapsed).as_secs();
                card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if self.busy() { ui.spinner(); }
                        else { ui.label(RichText::new("●").color(if self.failed { RED } else { GREEN })); }
                        ui.label(RichText::new(&self.status).strong());
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        muted(ui, format!("Elapsed  {}m {:02}s", elapsed / 60, elapsed % 60));
                        muted(ui, format!("Tokens  {}", self.tokens));
                    });
                    if self.busy() && ui.button("Stop task").clicked() { self.stop(); }
                });
                section(ui, if self.right_tab == 2 { "RUN LOG" } else { "AGENT ACTIVITY" });
                egui::ScrollArea::vertical().id_salt("activity").stick_to_bottom(true).show(ui, |ui| {
                    if self.activities.is_empty() { muted(ui, "Agent activity appears here when a task runs."); }
                    for (i, item) in self.activities.iter().enumerate() {
                        if self.right_tab == 2 {
                            ui.label(RichText::new(format!("{:02}  {item}", i + 1)).monospace().size(12.0));
                        } else {
                            card().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("{:02}", i + 1)).color(PURPLE).monospace());
                                    ui.label(item);
                                });
                            });
                        }
                    }
                });
            });
    }

    fn conversation(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(panel(BG)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("</>").color(PURPLE).size(20.0).strong());
                ui.vertical(|ui| {
                    ui.label(RichText::new(&self.sessions[self.selected].title).size(17.0).strong());
                    muted(ui, "Autonomous programming agent");
                });
            });
            ui.separator();
            egui::TopBottomPanel::bottom("composer").frame(panel(BG)).show_inside(ui, |ui| {
                card().show(ui, |ui| {
                    let busy = self.busy();
                    let input = ui.add_enabled(!busy, egui::TextEdit::multiline(&mut self.draft)
                        .hint_text("Describe what you want the agent to build, debug or improve…")
                        .desired_rows(3).desired_width(f32::INFINITY).frame(false));
                    let send_key = input.has_focus() && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        muted(ui, if self.config.review.enabled { "Auto Review  •  Ctrl + Enter" } else { "Manual approval  •  Ctrl + Enter" });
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
            egui::ScrollArea::vertical().id_salt("chat").stick_to_bottom(true).show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                        }
                    }
                }
                for message in &self.sessions[self.selected].messages {
                    let (label, color) = match message.role {
                        "user" => ("You", TEXT),
                        "assistant" => ("Agenthera", PURPLE),
                        _ => ("Task error", RED),
                    };
                    ui.add_space(8.0);
                    if message.role == "user" {
                        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                            ui.allocate_ui_with_layout(Vec2::new(ui.available_width() * 0.85, 0.0),
                                Layout::top_down(Align::LEFT), |ui| {
                                    card().show(ui, |ui| {
                                        ui.label(RichText::new(label).strong().color(color));
                                        ui.add(egui::Label::new(&message.text).wrap());
                                    });
                                });
                        });
                    } else {
                        ui.label(RichText::new(label).strong().color(color));
                        render_message(ui, &message.text);
                    }
                }
                if self.busy() {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| { ui.spinner(); muted(ui, &self.status); });
                }
            });
        });
    }

    fn settings(&mut self, ctx: &egui::Context) {
        let mut open = self.settings;
        let busy = self.busy();
        let active = self.runtime.active();
        egui::Window::new("Settings").open(&mut open).collapsible(false)
            .default_width(620.0).default_height(540.0).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (i, name) in ["Models", "Inference", "Agent", "Workspace", "Runtime logs"].iter().enumerate() {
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
                                    ui.add(egui::DragValue::new(&mut self.config.max_tokens).range(1..=32768).speed(128));
                                });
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
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Request timeout (seconds)");
                                    ui.add(egui::DragValue::new(&mut self.config.timeout_secs).range(30..=3600));
                                });
                                ui.label("Additional system instructions");
                                ui.add(egui::TextEdit::multiline(&mut self.config.instructions).desired_rows(8).desired_width(f32::INFINITY));
                                section(ui, "TOOL APPROVAL");
                                ui.checkbox(&mut self.config.review.enabled, "Auto Review");
                                muted(ui, "Local policy reviews each tool call. Unclassified actions still require approval.");
                                ui.add_enabled_ui(self.config.review.enabled, |ui| {
                                    ui.checkbox(&mut self.config.review.workspace_edits, "Automatically approve ordinary workspace source edits");
                                    ui.checkbox(&mut self.config.review.rust_commands, "Automatically approve routine Rust CLI commands");
                                    muted(ui, "Enable these only for trusted workspaces. Builds and tests can execute project code with your account permissions.");
                                });
                                if !self.config.review.enabled {
                                    muted(ui, "Manual mode: all file writes and terminal commands require approval.");
                                }
                            });
                        }
                        3 => {
                            section(ui, "PROJECT");
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.label("Workspace directory");
                                ui.add(egui::TextEdit::singleline(&mut self.config.workspace).desired_width(f32::INFINITY));
                                if primary(ui, "Refresh workspace").clicked() { self.refresh_files(); }
                            });
                        }
                        _ => {
                            ui.label(RichText::new(&self.runtime.status).strong());
                            for line in &self.runtime.logs {
                                ui.add(egui::Label::new(RichText::new(line).monospace().size(11.0)).wrap());
                            }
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

fn render_message(ui: &mut egui::Ui, text: &str) {
    let fence = "\u{60}\u{60}\u{60}";
    for (i, part) in text.split(fence).enumerate() {
        if part.is_empty() { continue; }
        if i % 2 == 0 {
            ui.add(egui::Label::new(part.trim()).wrap());
        } else {
            let (language, code) = part.split_once('\n').unwrap_or(("", part));
            card().show(ui, |ui| {
                ui.horizontal(|ui| {
                    muted(ui, if language.trim().is_empty() { "Code" } else { language.trim() });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Copy").clicked() { ui.ctx().copy_text(code.to_owned()); }
                    });
                });
                ui.separator();
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    ui.label(RichText::new(code.trim_end()).monospace().size(12.0));
                });
            });
        }
    }
}

impl eframe::App for Agenthera {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        self.runtime.poll();
        self.header(ctx);
        self.sidebar(ctx);
        self.inspector(ctx);
        self.conversation(ctx);
        if self.settings { self.settings(ctx); }
        self.approval(ctx);
        self.conversation_dialogs(ctx);
        if self.busy() || self.runtime.active() { ctx.request_repaint_after(Duration::from_millis(100)); }
    }
}

impl Drop for Agenthera {
    fn drop(&mut self) { self.stop(); }
}
