// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::*;
use egui::{pos2, vec2, Rect, Ui, UiBuilder};

const PAGES: [(&str, &str); 7] = [
    ("Models", "Choose a provider and configure your model."),
    ("Inference", "Tune sampling and response length."),
    ("Agent", "Manage tool use, instructions and permissions."),
    (
        "Workspace",
        "Choose where Agenthera works and stores project memory.",
    ),
    (
        "Runtime logs",
        "Inspect output from the local model server.",
    ),
    ("Profile", "Personalize your conversations."),
    ("About", "Version, attribution and licensing."),
];

fn title(s: &str, size: f32) -> RichText {
    RichText::new(s)
        .family(crate::composer::bold_family())
        .size(size)
        .color(TEXT)
}

#[derive(Clone, Copy)]
enum Picker {
    Folder,
    Server,
    Gguf,
    Image,
}

fn path_row(
    ui: &mut Ui,
    frame: &eframe::Frame,
    label: &str,
    path: &mut String,
    kind: Picker,
) -> bool {
    ui.label(title(label, 14.0));
    ui.horizontal(|ui| {
        let placeholder = match kind {
            Picker::Folder => "Choose a directory",
            Picker::Server => "Server executable",
            Picker::Gguf => "Choose a GGUF file",
            Picker::Image => "PNG, JPEG or WebP",
        };
        let width = (ui.available_width() - 100.0).max(80.0);
        ui.add_sized(
            [width, 34.0],
            egui::TextEdit::singleline(path)
                .margin(egui::Margin::symmetric(10, 8))
                .hint_text(placeholder),
        )
        .on_hover_text(path.as_str());
        if !ui
            .add_sized([90.0, 34.0], egui::Button::new("Browse…").fill(BORDER))
            .clicked()
        {
            return false;
        }
        let mut dialog = rfd::FileDialog::new().set_parent(frame).set_title(label);
        let current = runtime::resolve(path.trim());
        if let Some(dir) = current.ancestors().find(|p| p.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let picked = match kind {
            Picker::Folder => dialog.pick_folder(),
            Picker::Server if cfg!(windows) => {
                dialog.add_filter("Executable", &["exe"]).pick_file()
            }
            Picker::Server => dialog.pick_file(),
            Picker::Gguf => dialog.add_filter("GGUF", &["gguf"]).pick_file(),
            Picker::Image => dialog
                .add_filter("Image", &["png", "jpg", "jpeg", "webp"])
                .pick_file(),
        };
        if let Some(selected) = picked {
            *path = selected.display().to_string();
            true
        } else {
            false
        }
    })
    .inner
}

fn group(ui: &mut Ui, heading: &str, body: impl FnOnce(&mut Ui)) {
    Frame::default()
        .fill(CARD)
        .corner_radius(12)
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(18)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !heading.is_empty() {
                ui.label(title(heading, 16.0));
                ui.add_space(3.0);
            }
            body(ui);
        });
    ui.add_space(5.0);
}

fn nav_icon(ui: &Ui, i: usize, center: egui::Pos2, color: Color32) {
    let p = ui.painter();
    let stroke = Stroke::new(1.5, color);
    let line = |a: f32, b: f32, c: f32, d: f32| {
        p.line_segment([center + vec2(a, b), center + vec2(c, d)], stroke);
    };
    let rect = |w, h| {
        p.rect_stroke(
            Rect::from_center_size(center, vec2(w, h)),
            3,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    match i {
        0 => {
            for y in [-5., 0., 5.] {
                line(-8., y, 0., y + 4.);
                line(0., y + 4., 8., y);
            }
            line(-8., -5., 0., -9.);
            line(0., -9., 8., -5.);
        }
        1 => {
            for (y, x) in [(-6., 2.), (0., -3.), (6., 4.)] {
                line(-8., y, x - 2., y);
                line(x + 2., y, 8., y);
                p.circle_stroke(center + vec2(x, y), 2., stroke);
            }
        }
        2 => {
            rect(17., 13.);
            line(0., -7., 0., -10.);
            for x in [-3., 3.] {
                line(x, -1.5, x, 1.5);
            }
        }
        3 => {
            rect(17., 12.);
            line(-7., -6., -7., -8.);
            line(-7., -8., -2., -8.);
            line(-2., -8., 0., -6.);
        }
        4 => {
            rect(18., 15.);
            line(-5., -3., -2., 0.);
            line(-2., 0., -5., 3.);
            line(0., 3., 5., 3.);
        }
        5 => {
            p.circle_stroke(center - vec2(0., 4.), 3.5, stroke);
            line(-7., 8., -6., 4.);
            line(-6., 4., 0., 2.);
            line(0., 2., 6., 4.);
            line(6., 4., 7., 8.);
        }
        _ => {
            p.circle_stroke(center, 8., stroke);
            line(0., -1., 0., 4.);
            p.circle_filled(center - vec2(0., 4.), 1., color);
        }
    }
}

impl Agenthera {
    pub(super) fn settings(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let busy = self.busy() || self.inference_gate.load(Ordering::Acquire);
        let size = (ctx.content_rect().size() - vec2(56., 48.)).min(vec2(1010., 754.));
        let modal = egui::Modal::new(egui::Id::unique("settings_page"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(
                Frame::default()
                    .fill(SIDE)
                    .corner_radius(18)
                    .stroke(Stroke::new(1., BORDER)),
            )
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                ui.spacing_mut().interact_size.y = 30.;
                ui.spacing_mut().slider_width = 220.;
                ui.visuals_mut().extreme_bg_color = BG;
                ui.visuals_mut().widgets.inactive.corner_radius = 7.into();
                let area = Rect::from_min_size(ui.min_rect().min, size);
                let split = area.left() + 206.;
                let side = Rect::from_min_max(area.min, pos2(split, area.bottom()));
                ui.painter().rect_filled(
                    side,
                    egui::CornerRadius {
                        nw: 18,
                        sw: 18,
                        ne: 0,
                        se: 0,
                    },
                    Color32::from_rgb(24, 25, 32),
                );
                ui.painter()
                    .vline(split, area.y_range(), Stroke::new(1., BORDER));
                let mut nav = ui.new_child(UiBuilder::new().max_rect(side.shrink2(vec2(14., 24.))));
                nav.horizontal(|ui| {
                    ui.add_space(6.);
                    ui.label(title("Settings", 23.));
                });
                nav.add_space(14.);
                for (i, (name, _)) in PAGES.iter().enumerate() {
                    if i == 4 {
                        nav.add_space(4.);
                        nav.separator();
                        nav.add_space(4.);
                    }
                    let (rect, resp) = nav.allocate_exact_size(
                        vec2(nav.available_width(), 40.),
                        egui::Sense::click(),
                    );
                    if resp.clicked() {
                        self.settings_tab = i;
                    }
                    let selected = self.settings_tab == i;
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Tab,
                            true,
                            selected,
                            *name,
                        )
                    });
                    if selected || resp.hovered() {
                        nav.painter().rect_filled(
                            rect,
                            8,
                            if selected {
                                Color32::from_rgb(56, 45, 89)
                            } else {
                                BORDER
                            },
                        );
                    }
                    let color = if selected {
                        Color32::from_rgb(202, 186, 255)
                    } else if resp.hovered() {
                        TEXT
                    } else {
                        Color32::from_rgb(178, 182, 199)
                    };
                    nav_icon(&nav, i, rect.left_center() + vec2(22., 0.), color);
                    nav.painter().text(
                        rect.left_center() + vec2(44., 0.),
                        egui::Align2::LEFT_CENTER,
                        *name,
                        FontId::proportional(15.),
                        color,
                    );
                    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
                nav.painter().text(
                    side.left_bottom() + vec2(24., -26.),
                    egui::Align2::LEFT_CENTER,
                    concat!("Agenthera   ", env!("CARGO_PKG_VERSION")),
                    FontId::proportional(12.),
                    MUTED,
                );
                let left = split + 28.;
                let right = area.right() - 28.;
                let (name, description) = PAGES[self.settings_tab];
                let mut head = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(
                    pos2(left, area.top() + 22.),
                    pos2(right, area.top() + 86.),
                )));
                head.horizontal(|ui| {
                    ui.label(title(name, 24.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_sized([32., 32.], egui::Button::new(RichText::new("×").size(22.)))
                            .on_hover_text("Close settings (Esc)")
                            .clicked()
                        {
                            self.settings = false;
                        }
                    });
                });
                muted(&mut head, description);
                let bottom = area.bottom() - 70.;
                let mut content = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(
                    pos2(left, area.top() + 100.),
                    pos2(right, bottom - 12.),
                )));
                egui::ScrollArea::vertical()
                    .id_salt(("settings_content", self.settings_tab))
                    .auto_shrink([false, false])
                    .show(&mut content, |ui| {
                        ui.set_width(ui.available_width() - 12.);
                        self.settings_content(ui, frame, busy);
                    });
                ui.painter()
                    .hline(split..=area.right(), bottom, Stroke::new(1., BORDER));
                let mut foot = ui.new_child(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_max(
                            pos2(left, bottom),
                            pos2(right, area.bottom()),
                        ))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                if foot
                    .add_enabled(
                        !busy,
                        egui::Button::new(title("Save settings", 14.))
                            .fill(BUTTON)
                            .min_size(vec2(132., 36.)),
                    )
                    .clicked()
                {
                    self.settings_notice =
                        match runtime::save_preferences(&self.config, &self.runtime_settings) {
                            Ok(()) => {
                                self.refresh_files();
                                "Settings saved.".into()
                            }
                            Err(e) => format!("Unable to save settings: {e}"),
                        };
                }
                let notice = if busy {
                    "Some controls are locked during a task."
                } else if self.settings_notice.is_empty() {
                    "Changes apply now. Save to keep them after restart."
                } else {
                    &self.settings_notice
                };
                foot.add(egui::Label::new(RichText::new(notice).color(MUTED).size(12.)).truncate())
                    .on_hover_text(notice);
            });
        if modal.should_close() {
            self.settings = false;
        }
    }

    fn settings_content(&mut self, ui: &mut Ui, frame: &eframe::Frame, busy: bool) {
        let active = self.runtime.active();
        match self.settings_tab {
            0 => {
                ui.add_enabled_ui(!active && !busy, |ui| {
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 8.) * 0.5;
                        for (managed, label) in
                            [(true, "Local   ·   llama.cpp"), (false, "External server")]
                        {
                            let selected = self.config.managed == managed;
                            let button = egui::Button::new(title(label, 14.))
                                .fill(if selected {
                                    Color32::from_rgb(52, 43, 82)
                                } else {
                                    CARD
                                })
                                .stroke(Stroke::new(1., if selected { PURPLE } else { BORDER }))
                                .corner_radius(9);
                            if ui.add_sized([width, 40.], button).clicked() {
                                self.config.managed = managed;
                            }
                        }
                    });
                });
                ui.add_space(4.);
                if self.config.managed {
                    group(ui, "", |ui| {
                        ui.horizontal(|ui| {
                            let color = if self.runtime.connection.is_some() {
                                GREEN
                            } else {
                                MUTED
                            };
                            if active && self.runtime.connection.is_none() {
                                ui.spinner();
                            } else {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(12., 12.), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 4., color);
                            }
                            ui.add_sized(
                                [ui.available_width() - 152., 32.],
                                egui::Label::new(title(&self.runtime.status, 15.)).truncate(),
                            )
                            .on_hover_text(&self.runtime.status);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if active {
                                    if ui
                                        .add_enabled(!busy, egui::Button::new("Unload / cancel"))
                                        .clicked()
                                    {
                                        self.runtime.unload();
                                    }
                                } else if ui
                                    .add_enabled(
                                        !busy && !self.runtime_settings.model_path.is_empty(),
                                        egui::Button::new("Load model").fill(BUTTON),
                                    )
                                    .clicked()
                                {
                                    self.runtime.load(self.runtime_settings.clone());
                                }
                            });
                        });
                        if let Some(c) = &self.runtime.connection {
                            muted(ui, &c.endpoint);
                        }
                        if active {
                            muted(
                                ui,
                                "Unload the model to change providers, files or hardware settings.",
                            );
                        }
                    });
                    ui.add_enabled_ui(!busy && !active,|ui|{
                        group(ui,"Model files",|ui|{
                            path_row(ui,frame,"GGUF model",&mut self.runtime_settings.model_path,Picker::Gguf);
                            if !self.models.is_empty(){
                                egui::ComboBox::from_id_salt("model_library").width(ui.available_width()).truncate()
                                    .selected_text(format!("Select from library  ·  {} available",self.models.len())).show_ui(ui,|ui|{
                                        for path in &self.models {
                                            let label=Path::new(path).file_name().and_then(|n|n.to_str()).unwrap_or(path);
                                            ui.selectable_value(&mut self.runtime_settings.model_path,path.clone(),label).on_hover_text(path);
                                        }
                                    });
                            }
                            path_row(ui,frame,"Vision projector   ·   Optional",&mut self.runtime_settings.projector_path,Picker::Gguf);
                            muted(ui,"Choose the matching mmproj file to let the model inspect screenshots.");
                        });
                        group(ui,"Library and runtime",|ui|{
                            let chosen=path_row(ui,frame,"Model library folder",&mut self.runtime_settings.model_dir,Picker::Folder);
                            ui.horizontal(|ui|{
                                if ui.button("Scan library").clicked() || chosen {
                                    match runtime::models(&self.runtime_settings.model_dir) {
                                        Ok(models)=>{self.settings_notice=format!("Found {} GGUF files.",models.len());self.models=models;}
                                        Err(e)=>{self.models.clear();self.settings_notice=e;}
                                    }
                                }
                                ui.add(egui::Label::new(RichText::new(runtime::resolve(&self.runtime_settings.model_dir).display().to_string()).color(MUTED).size(12.)).truncate());
                            });
                            path_row(ui,frame,"llama-server executable",&mut self.runtime_settings.executable,Picker::Server);
                            ui.horizontal(|ui|{
                                ui.hyperlink_to("Official llama.cpp binaries","https://github.com/ggml-org/llama.cpp/releases");
                                if ui.button("Restore default paths").clicked(){
                                    self.runtime_settings.executable=runtime::default_executable();
                                    self.runtime_settings.model_dir="models".into();
                                    self.runtime_settings.model_path.clear();
                                    self.runtime_settings.projector_path.clear();
                                    self.models=runtime::models("models").unwrap_or_default();
                                }
                            });
                            muted(ui,format!("Application root   {}",runtime::app_root().display()));
                        });
                        group(ui,"Hardware and context",|ui|{
ui.horizontal_wrapped(|ui| {
                                        ui.label("Context tokens");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.context).range(512..=262144).speed(256));
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("GPU layers");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.gpu_layers).range(0..=999));
                                        muted(ui, "0 = CPU, 99 = most/all layers");
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("CPU threads");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.threads).range(1..=256));
                                        ui.label("Batch");
                                        ui.add(egui::DragValue::new(&mut self.runtime_settings.batch).range(32..=4096).speed(32));
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("K cache");
                                        egui::ComboBox::from_id_salt("cache_type_k")
                                            .selected_text(self.runtime_settings.cache_type_k.as_str())
                                            .show_ui(ui, |ui| {
                                                for kind in runtime::CacheType::ALL {
                                                    ui.selectable_value(&mut self.runtime_settings.cache_type_k, kind, kind.as_str());
                                                }
                                            });
                                        ui.label("V cache");
                                        egui::ComboBox::from_id_salt("cache_type_v")
                                            .selected_text(self.runtime_settings.cache_type_v.as_str())
                                            .show_ui(ui, |ui| {
                                                for kind in runtime::CacheType::ALL {
                                                    ui.selectable_value(&mut self.runtime_settings.cache_type_v, kind, kind.as_str());
                                                }
                                            });
                                    });
                                    muted(ui, "KV cache precision controls context memory independently of model weight quantization. Lower precision can reduce memory use at a cost to quality. Supported types depend on your runtime, model and GPU.");
                                    let required_flash = self.runtime_settings.cache_type_v.requires_flash();
                                    if required_flash {
                                        let mut enabled = true;
                                        ui.add_enabled(false, egui::Checkbox::new(&mut enabled, "Flash attention (required by selected V cache)"));
                                    } else {
                                        ui.checkbox(&mut self.runtime_settings.flash, "Force flash attention (supported builds only)");
                                    }
                                    if required_flash {
                                        muted(ui, "If model loading fails with this V cache type, select f16 or use a compatible runtime.");
                                    }
                                });
});
                } else {
                    ui.add_enabled_ui(!busy, |ui| {
                                    group(ui,"Connection",|ui|{
 ui.label("OpenAI compatible HTTP base URL");
                                    ui.add(egui::TextEdit::singleline(&mut self.config.endpoint).desired_width(f32::INFINITY));
                                    ui.label("Model ID");
                                    ui.add(egui::TextEdit::singleline(&mut self.config.model).desired_width(f32::INFINITY));
                                    ui.checkbox(&mut self.config.vision, "Send screenshot images to this vision model");
                                    ui.horizontal_wrapped(|ui| { ui.label("Model context capacity"); ui.add(egui::DragValue::new(&mut self.config.context_capacity).range(512..=262144).speed(256)); });
                                    muted(ui, "Match the external server context window. Managed models use the loaded runtime capacity automatically.");
                                    muted(ui, "Optional API key from AGENTHERA_API_KEY"); });
                                });
                }
            }
            1 => {
                group(ui, "Sampling", |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                                ui.add(egui::Slider::new(&mut self.config.temperature, 0.0..=2.0).text("Temperature"));
                                ui.add(egui::Slider::new(&mut self.config.top_p, 0.0..=1.0).text("Top P"));
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Seed");
                                    let mut fixed = self.config.seed.is_some();
                                    if ui.checkbox(&mut fixed, "Fixed seed").changed() {
                                        self.config.seed = if fixed { Some(42) } else { None };
                                    }
                                    if let Some(seed) = self.config.seed.as_mut() {
                                        ui.add(egui::DragValue::new(seed).range(0..=i32::MAX as u32));
                                    } else {
                                        ui.label("Random every generation");
                                    }
                                });
                                muted(ui, "Random generates a fresh seed for every model request, including tool continuations and retries. Fixed reuses the selected value. External servers may ignore or reject seed parameters.");
                                ui.add_enabled_ui(self.config.managed, |ui| {
                                    ui.add(egui::Slider::new(&mut self.config.top_k, 0..=200).text("Top K"));
                                    ui.add(egui::Slider::new(&mut self.config.min_p, 0.0..=1.0).text("Min P"));
                                    ui.add(egui::Slider::new(&mut self.config.repeat_penalty, 0.8..=2.0).text("Repeat penalty"));
                                });
                                ui.horizontal_wrapped(|ui| {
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
                                    self.config.seed = defaults.seed;
                                    self.config.top_k = defaults.top_k; self.config.min_p = defaults.min_p;
                                    self.config.repeat_penalty = defaults.repeat_penalty; self.config.max_tokens = defaults.max_tokens;
                                }
                            });
                });
            }
            2 => {
                ui.add_enabled_ui(!busy, |ui| {
                    group(ui, "Tool execution", |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Maximum tool rounds");
                                    ui.add(egui::DragValue::new(&mut self.config.max_rounds).range(1..=128));
                                    ui.label("Parallel file tools");
                                    ui.add(egui::DragValue::new(&mut self.config.max_parallel_tools).range(1..=8));
                                });
                                ui.checkbox(&mut self.config.batch_tool_calls, "Batch multiple tool calls per model response");
                                muted(ui, "Off: finish each write before generating the next. On: independent tools may be generated together and executed concurrently.");
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Model inactivity timeout (seconds)");
                                    ui.add(egui::DragValue::new(&mut self.config.timeout_secs).range(30..=3600));
                                    ui.label("Command timeout (seconds)");
                                    ui.add(egui::DragValue::new(&mut self.config.command_timeout_secs).range(10..=3600));
                                });
                                muted(ui, "The model timeout applies to idle network reads/writes, not total generation time. CLI review requests retain a separate bounded request deadline.");
                                ui.label("Additional system instructions");
                                ui.add(egui::TextEdit::multiline(&mut self.config.instructions).desired_rows(8).desired_width(f32::INFINITY));
                                });
                    group(ui, "Command isolation", |ui| {
                        ui.label(crate::sandbox::backend_label());
                        ui.checkbox(
                            &mut self.config.sandbox_workspace_writes,
                            "Allow commands to modify the selected workspace",
                        );
                        muted(ui, "OS isolation is mandatory. Network and host home access are disabled. Missing or failed sandbox backends never run commands directly on the host. Windows requires Windows Sandbox and its CLI; install portable tools inside the workspace or use guest system tools.");
                    });
                    group(ui, "Tool approval", |ui| {
                        ui.checkbox(
                            &mut self.config.auto_approve_workspace,
                            "Automatically approve workspace tools",
                        );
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
                });
            }
            3 => {
                ui.add_enabled_ui(!busy, |ui| {
                    group(ui, "Project", |ui| {
                        if path_row(
                            ui,
                            frame,
                            "Workspace folder",
                            &mut self.config.workspace,
                            Picker::Folder,
                        ) {
                            self.refresh_files();
                        }
                        if primary(ui, "Refresh workspace").clicked() {
                            self.refresh_files();
                        }
                    });
                    group(ui, "Agent memory", |ui| {
                        ui.checkbox(
                            &mut self.config.workspace_memory,
                            "Use persistent workspace objectives and memory",
                        );
                        muted(ui, "Created on the first chat turn: .agenthera/agent.toml (editable objective, instructions and notes) and agent-memory.json (local task checkpoints). Memory is not shared with scoped semantic jobs. The ledger stores short task objectives and action records, not raw tool output.");
                    });
                });
            }
            4 => {
                group(ui, "Local server", |ui| {
                    ui.label(RichText::new(&self.runtime.status).strong());
                    for line in &self.runtime.logs {
                        ui.add(egui::Label::new(RichText::new(line).monospace().size(11.0)).wrap());
                    }
                });
            }
            5 => {
                group(ui, "Your picture", |ui| {
                    self.profile.show(ui, 64.0);
                    path_row(
                        ui,
                        frame,
                        "Profile image",
                        &mut self.profile_path,
                        Picker::Image,
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Import picture").clicked() {
                            self.settings_notice = match self
                                .profile
                                .import(ui.ctx(), self.profile_path.trim().trim_matches('"'))
                            {
                                Ok(()) => "Profile picture saved locally.".into(),
                                Err(error) => error,
                            };
                        }
                        if ui.button("Remove picture").clicked() {
                            self.settings_notice = match self.profile.remove() {
                                Ok(()) => "Profile picture removed.".into(),
                                Err(error) => error,
                            };
                        }
                    });
                    muted(ui, "Pictures are resized locally and stored beside application settings. They are not sent to the model.");
                });
                group(ui, "Agenthera", |ui| {
                    crate::profile::bot(ui, 64.0);
                });
            }
            _ => {
                group(ui, "Agenthera", |ui| {
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.separator();
                    ui.label("Copyright (c) 2026 Artithera and Agenthera contributors.");
                    ui.label("Originally developed as Agenthera by Artithera.");
                    ui.label("https://github.com/Artithera/Agenthera");
                    if ui.button("Copy original project URL").clicked() {
                        ui.ctx()
                            .copy_text("https://github.com/Artithera/Agenthera".into());
                    }
                    ui.label("GNU Affero General Public License, version 3 only, with Section 7 additional terms.");
                    ui.label("This program comes with no warranty. You may redistribute and modify it under the applicable license terms.");
                    ui.collapsing("Copyright and attribution", |ui| {
                        ui.label(include_str!("../../NOTICE.md"));
                    });
                    ui.collapsing("Additional license terms", |ui| {
                        ui.label(include_str!("../../LICENSE-TERMS.md"));
                    });
                    ui.collapsing("GNU AGPL v3 license", |ui| {
                        ui.label(include_str!("../../LICENSE"));
                    });
                });
            }
        }
    }
}
