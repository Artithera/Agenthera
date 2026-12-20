// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::*;
use egui::{pos2, vec2, Rect, Ui, UiBuilder};

const PAGES: [(&str, &str, &str); 8] = [
    ("Models", "Choose a provider and manage your model library.", "gguf vision projector server endpoint api key llama executable scan"),
    ("Inference", "Tune hardware, context, reasoning and sampling.", "auto automatic temperature top p k seed min p repeat penalty cache gpu cpu threads memory batch flash attention output tokens reasoning tokens moe mixture experts ornith mtp vram fit microbatch kv"),
    ("Agent", "Set team mode, tool limits and permissions.", "team practicality strategist critic system prompts instructions approval auto review command isolation sandbox trust timeout parallel rounds batch screenshot preview revoke"),
    ("Workspace", "Choose a project folder and manage persistent memory.", "directory files refresh objectives"),
    ("Runtime logs", "Inspect output from the local model server.", "diagnostics errors console filter"),
    ("Profile", "Manage your local profile picture.", "avatar image import"),
    ("About", "Version, attribution and licensing.", "copyright source github agpl"),
    ("Appearance", "Personalize the conversation and composer.", "chat width font size spacing avatars scroll follow enter shortcut keyboard send token streaming sequential convergence probability animation"),
];

fn page_matches(index: usize, query: &str) -> bool {
    let (name, description, keywords) = PAGES[index];
    query.split_whitespace().all(|word| {
        keywords.contains(word) || name.to_lowercase().contains(word) || description.to_lowercase().contains(word)
    })
}

fn navigation(nav: &mut Ui, tab: &mut usize, search: &mut String) {
    nav.horizontal(|ui| {
        ui.add_space(4.);
        crate::profile::bot(ui, 30.);
        ui.label(title("Settings", 21.));
    });
    nav.add_space(7.);
    nav.horizontal(|ui| {
        let width = ui.available_width() - if search.is_empty() { 0. } else { 36. };
        ui.add(
            egui::TextEdit::singleline(search)
                .desired_width(width - 20.)
                .margin(egui::Margin::symmetric(9, 8))
                .hint_text("Find settings…"),
        );
        if !search.is_empty() && ui.button("×").on_hover_text("Clear search").clicked() {
            search.clear();
        }
    });
    let query = search.trim().to_lowercase();
    nav.spacing_mut().item_spacing.y = 4.;
    egui::ScrollArea::vertical().id_salt("settings_nav").show(nav, |nav| {
        let mut found = false;
        for (heading, items) in [("ENGINE", &[0, 1, 2, 3][..]), ("PERSONAL", &[7, 5][..]), ("SYSTEM", &[4, 6][..])] {
            let mut first = true;
            for &index in items {
                if !page_matches(index, &query) {
                    continue;
                }
                if first {
                    nav.add_space(11.);
                    nav.label(RichText::new(format!("   {heading}")).color(MUTED).size(10.5).strong());
                    first = false;
                }
                found = true;
                let name = PAGES[index].0;
                let (rect, response) = nav.allocate_exact_size(vec2(nav.available_width(), 38.), egui::Sense::click());
                if response.clicked() {
                    *tab = index;
                }
                let selected = *tab == index;
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, name));
                let hover = response.hovered() || response.has_focus();
                let tint = if selected {
                    Color32::from_rgb(205, 191, 255)
                } else if hover {
                    TEXT
                } else {
                    Color32::from_rgb(182, 186, 201)
                };
                if selected || hover {
                    nav.painter().rect_filled(rect, 8, if selected { Color32::from_rgb(54, 44, 86) } else { BORDER });
                }
                if selected {
                    nav.painter().rect_filled(
                        Rect::from_center_size(rect.left_center() + vec2(2., 0.), vec2(3., 18.)),
                        2,
                        PURPLE,
                    );
                }
                nav_icon(nav, index, rect.left_center() + vec2(23., 0.), tint);
                nav.painter().text(
                    rect.left_center() + vec2(44., 0.),
                    egui::Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(14.5),
                    tint,
                );
                response.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
        if !found {
            nav.add_space(14.);
            muted(nav, "No matching sections");
        }
    });
}

fn title(s: &str, size: f32) -> RichText {
    RichText::new(s).family(crate::composer::bold_family()).size(size).color(TEXT)
}

#[derive(Clone, Copy)]
enum Picker {
    Folder,
    Server,
    Gguf,
    Image,
}

fn path_row(ui: &mut Ui, frame: &eframe::Frame, label: &str, path: &mut String, kind: Picker) -> bool {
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
            egui::TextEdit::singleline(path).margin(egui::Margin::symmetric(10, 8)).hint_text(placeholder),
        )
        .on_hover_text(path.as_str());
        if !ui.add_sized([90.0, 34.0], egui::Button::new("Browse…").fill(BORDER)).clicked() {
            return false;
        }
        let mut dialog = rfd::FileDialog::new().set_parent(frame).set_title(label);
        let current = runtime::resolve(path.trim());
        if let Some(dir) = current.ancestors().find(|p| p.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let picked = match kind {
            Picker::Folder => dialog.pick_folder(),
            Picker::Server if cfg!(windows) => dialog.add_filter("Executable", &["exe"]).pick_file(),
            Picker::Server => dialog.pick_file(),
            Picker::Gguf => dialog.add_filter("GGUF", &["gguf"]).pick_file(),
            Picker::Image => dialog.add_filter("Image", &["png", "jpg", "jpeg", "webp"]).pick_file(),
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
    Frame::default().fill(CARD).corner_radius(12).stroke(Stroke::new(1.0, BORDER)).inner_margin(18).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !heading.is_empty() {
            ui.label(title(heading, 16.0));
            ui.separator();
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
        p.rect_stroke(Rect::from_center_size(center, vec2(w, h)), 3, stroke, egui::StrokeKind::Middle);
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
        7 => {
            rect(18., 13.);
            line(0., 7., 0., 10.);
            line(-4., 10., 4., 10.);
        }
        _ => {
            p.circle_stroke(center, 8., stroke);
            line(0., -1., 0., 4.);
            p.circle_filled(center - vec2(0., 4.), 1., color);
        }
    }
}

fn appearance(ui: &mut Ui, chat: &mut runtime::ChatSettings, profile: &crate::profile::Profile) {
    group(ui, "Live preview", |ui| {
        Frame::default().fill(BG).inner_margin(14).corner_radius(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let size = f32::from(chat.text_size);
            ui.set_min_height(137.);
            let width = ui.available_width() * f32::from(chat.width) / 1440.;
            centered(ui, width.max(260.), |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chat.avatars {
                        profile.show(ui, 28.);
                    }
                    Frame::default().fill(Color32::from_rgb(53, 43, 84)).inner_margin(10).corner_radius(10).show(
                        ui,
                        |ui| {
                            ui.label(RichText::new("Where do I start?").size(size));
                        },
                    );
                });
                ui.add_space(f32::from(chat.spacing));
                ui.horizontal_top(|ui| {
                    if chat.avatars {
                        crate::profile::bot(ui, 28.);
                    }
                    card().inner_margin(10).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Agenthera").color(PURPLE).strong());
                            ui.label(RichText::new("Start in src/main.rs.").size(size));
                        });
                    });
                });
            });
        });
    });
    group(ui, "Conversation", |ui| {
        egui::Grid::new("chat_layout").spacing(vec2(18., 8.)).show(ui, |ui| {
            ui.label("Text size");
            ui.add(egui::Slider::new(&mut chat.text_size, 12..=22).suffix(" pt"));
            ui.end_row();
            ui.label("Maximum width");
            ui.add(egui::Slider::new(&mut chat.width, 560..=1440).suffix(" pt"));
            ui.end_row();
            ui.label("Message spacing");
            ui.add(egui::Slider::new(&mut chat.spacing, 2..=24).suffix(" pt"));
            ui.end_row();
        });
        ui.checkbox(&mut chat.avatars, "Show profile pictures");
        ui.checkbox(&mut chat.follow, "Follow new messages while at the bottom");
    });
    group(ui, "Token streaming", |ui| {
        use runtime::StreamingStyle::*;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut chat.streaming_style, Standard, "Standard");
            ui.selectable_value(&mut chat.streaming_style, Sequential, "Sequential");
            ui.selectable_value(&mut chat.streaming_style, Convergence, "Convergence");
        });
        muted(ui, match chat.streaming_style {
            Standard => "Display generated text immediately.",
            Sequential => "Crossfade through real alternative tokens, moving upward into the sampled token.",
            Convergence => "Show real alternatives together, fading them out as the sampled token settles.",
        });
        muted(ui, "Standard streams live. On local llama.cpp, Sequential and Convergence buffer the response, then replay real token alternatives at 30 tokens/s after generation completes. This is required because streamed Chat Completions omit probability metadata.");
    });
    group(ui, "Composer", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Send with");
            ui.selectable_value(&mut chat.ctrl_enter, false, "Enter");
            ui.selectable_value(&mut chat.ctrl_enter, true, "Ctrl + Enter");
        });
        muted(
            ui,
            if chat.ctrl_enter {
                "Press Enter to start a new line."
            } else {
                "Press Shift + Enter to start a new line."
            },
        );
    });
    if ui.button("Restore appearance and composer defaults").clicked() {
        *chat = runtime::ChatSettings::default();
    }
}

fn sampling_presets(ui: &mut Ui, config: &mut Config) {
    ui.horizontal_wrapped(|ui| {
        for (name, temperature, top_p) in [("Focused", 0.1, 0.9), ("Balanced", 0.2, 0.95), ("Creative", 0.8, 1.0)] {
            let selected = config.temperature == temperature && config.top_p == top_p;
            if ui
                .selectable_label(selected, name)
                .on_hover_text(format!("Temperature {temperature} · Top P {top_p}"))
                .clicked()
            {
                config.temperature = temperature;
                config.top_p = top_p;
            }
        }
    });
    muted(ui, "Presets adjust temperature and Top P only.");
}

impl Agenthera {
    pub(super) fn settings(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let busy = self.busy() || self.inference_gate.load(Ordering::Acquire);
        let size = (ctx.content_rect().size() - vec2(56., 48.)).min(vec2(1060., 790.));
        let modal = egui::Modal::new(egui::Id::unique("settings_page"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(Frame::default().fill(SIDE).corner_radius(18).stroke(Stroke::new(1., BORDER)))
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                ui.spacing_mut().interact_size.y = 30.;
                ui.spacing_mut().slider_width = 220.;
                ui.visuals_mut().extreme_bg_color = BG;
                ui.visuals_mut().widgets.inactive.corner_radius = 7.into();
                ui.visuals_mut().widgets.inactive.bg_fill = Color32::from_rgb(65, 67, 82);
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::from_rgb(40, 42, 52);
                ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::from_rgb(54, 54, 70);
                ui.visuals_mut().slider_trailing_fill = true;
                ui.spacing_mut().slider_rail_height = 5.;
                ui.visuals_mut().selection.bg_fill = Color32::from_rgb(105, 79, 197);
                let area = Rect::from_min_size(ui.min_rect().min, size);
                let split = area.left() + if size.x < 900. { 190. } else { 218. };
                let side = Rect::from_min_max(area.min, pos2(split, area.bottom()));
                ui.painter().rect_filled(
                    side,
                    egui::CornerRadius { nw: 18, sw: 18, ne: 0, se: 0 },
                    Color32::from_rgb(24, 25, 32),
                );
                ui.painter().vline(split, area.y_range(), Stroke::new(1., BORDER));
                let nav_rect = side.shrink2(vec2(14., 20.));
                let mut nav = ui.new_child(
                    UiBuilder::new().max_rect(Rect::from_min_max(nav_rect.min, nav_rect.max - vec2(0., 28.))),
                );
                navigation(&mut nav, &mut self.settings_tab, &mut self.settings_search);
                nav.painter().text(
                    side.left_bottom() + vec2(24., -26.),
                    egui::Align2::LEFT_CENTER,
                    concat!("Agenthera   ", env!("CARGO_PKG_VERSION")),
                    FontId::proportional(12.),
                    MUTED,
                );
                let left = split + 28.;
                let right = area.right() - 28.;
                let (name, description, _) = PAGES[self.settings_tab];
                let mut head = ui.new_child(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_max(pos2(left, area.top() + 22.), pos2(right, area.top() + 86.))),
                );
                head.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(32., 32.), egui::Sense::hover());
                    ui.painter().rect_filled(icon, 9, Color32::from_rgb(53, 43, 84));
                    nav_icon(ui, self.settings_tab, icon.center(), Color32::from_rgb(196, 176, 255));
                    ui.label(title(name, 23.));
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
                let mut content = ui.new_child(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_max(pos2(left, area.top() + 100.), pos2(right, bottom - 12.))),
                );
                egui::ScrollArea::vertical()
                    .id_salt(("settings_content", self.settings_tab))
                    .auto_shrink([false, false])
                    .show(&mut content, |ui| {
                        ui.set_width(ui.available_width() - 12.);
                        self.settings_content(ui, frame, busy);
                    });
                ui.painter().hline(split..=area.right(), bottom, Stroke::new(1., BORDER));
                let mut foot = ui.new_child(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_max(pos2(left, bottom), pos2(right, area.bottom())))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                if self.settings_notice == "Settings saved."
                    && ctx.input(|i| i.pointer.any_pressed() || !i.keys_down.is_empty())
                {
                    self.settings_notice.clear();
                }
                if foot
                    .add_enabled(
                        !busy,
                        egui::Button::new(title("Save settings", 14.)).fill(BUTTON).min_size(vec2(132., 36.)),
                    )
                    .clicked()
                {
                    self.settings_notice =
                        match runtime::save_preferences(&self.config, &self.runtime_settings, self.chat_settings) {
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
                let color = if notice.starts_with("Unable to save") {
                    RED
                } else if notice == "Settings saved." {
                    GREEN
                } else {
                    MUTED
                };
                foot.add(egui::Label::new(RichText::new(notice).color(color).size(12.)).truncate())
                    .on_hover_text(notice);
            });
        if modal.should_close() {
            self.settings = false;
        }
        if !self.settings {
            self.settings_search.clear();
        }
    }

    fn settings_content(&mut self, ui: &mut Ui, frame: &eframe::Frame, busy: bool) {
        let active = self.runtime.active();
        match self.settings_tab {
            0 => {
                ui.add_enabled_ui(!active && !busy, |ui| {
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 8.) * 0.5;
                        for (managed, label) in [(true, "Local   ·   llama.cpp"), (false, "External server")] {
                            let selected = self.config.managed == managed;
                            let (rect, response) = ui.allocate_exact_size(vec2(width, 64.), egui::Sense::click());
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, label)
                            });
                            let fill = if selected {
                                Color32::from_rgb(47, 39, 73)
                            } else if response.hovered() {
                                BORDER
                            } else {
                                CARD
                            };
                            ui.painter().rect(
                                rect,
                                11,
                                fill,
                                Stroke::new(1., if selected { PURPLE } else { BORDER }),
                                egui::StrokeKind::Inside,
                            );
                            let dot = rect.left_center() + vec2(21., 0.);
                            ui.painter().circle_stroke(
                                dot,
                                7.,
                                Stroke::new(1.5, if selected { PURPLE } else { MUTED }),
                            );
                            if selected {
                                ui.painter().circle_filled(dot, 4., PURPLE);
                            }
                            ui.painter().text(
                                dot + vec2(18., -10.),
                                egui::Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(15.),
                                TEXT,
                            );
                            let detail = if managed { "Run a GGUF on this device" } else { "Connect via HTTP" };
                            ui.painter().text(
                                dot + vec2(18., 11.),
                                egui::Align2::LEFT_CENTER,
                                detail,
                                FontId::proportional(12.),
                                Color32::from_rgb(181, 179, 202),
                            );
                            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.config.managed = managed;
                            }
                        }
                    });
                });
                ui.add_space(4.);
                if self.config.managed {
                    group(ui, "", |ui| {
                        ui.horizontal(|ui| {
                            let color = if self.runtime.connection.is_some() { GREEN } else { MUTED };
                            if active && self.runtime.connection.is_none() {
                                ui.spinner();
                            } else {
                                let (r, _) = ui.allocate_exact_size(vec2(12., 12.), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 4., color);
                            }
                            ui.add_sized(
                                [ui.available_width() - 152., 32.],
                                egui::Label::new(title(&self.runtime.status, 15.)).truncate(),
                            )
                            .on_hover_text(&self.runtime.status);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if active {
                                    if ui.add_enabled(!busy, egui::Button::new("Unload / cancel")).clicked() {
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
                            muted(ui, "Unload the model to change providers, files or hardware settings.");
                        }
                    });
                    ui.add_enabled_ui(!busy && !active, |ui| {
                        group(ui, "Model files", |ui| {
                            let previous = self.runtime_settings.model_path.clone();
                            path_row(ui, frame, "GGUF model", &mut self.runtime_settings.model_path, Picker::Gguf);
                            if !self.models.is_empty() {
                                egui::ComboBox::from_id_salt("model_library")
                                    .width(ui.available_width())
                                    .truncate()
                                    .selected_text(format!("Select from library  ·  {} available", self.models.len()))
                                    .show_ui(ui, |ui| {
                                        for path in &self.models {
                                            let label =
                                                Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
                                            ui.selectable_value(
                                                &mut self.runtime_settings.model_path,
                                                path.clone(),
                                                label,
                                            )
                                            .on_hover_text(path);
                                        }
                                    });
                            }
                            if previous != self.runtime_settings.model_path { self.runtime_settings.projector_path.clear(); }
                            ui.checkbox(&mut self.runtime_settings.auto_projector, "Automatically discover nearby vision projector");
                            path_row(
                                ui,
                                frame,
                                "Vision projector   ·   Manual override",
                                &mut self.runtime_settings.projector_path,
                                Picker::Gguf,
                            );
                            if ui.button("Clear manual projector").clicked() { self.runtime_settings.projector_path.clear(); }
                            muted(ui, "Leave blank to discover a single matching mmproj beside the selected GGUF. Multiple candidates require manual selection.");
                        });
                        group(ui, "Library and runtime", |ui| {
                            let chosen = path_row(
                                ui,
                                frame,
                                "Model library folder",
                                &mut self.runtime_settings.model_dir,
                                Picker::Folder,
                            );
                            ui.horizontal(|ui| {
                                if ui.button("Scan library").clicked() || chosen {
                                    match runtime::models(&self.runtime_settings.model_dir) {
                                        Ok(models) => {
                                            self.settings_notice = format!("Found {} GGUF files.", models.len());
                                            self.models = models;
                                        }
                                        Err(e) => {
                                            self.models.clear();
                                            self.settings_notice = e;
                                        }
                                    }
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            runtime::resolve(&self.runtime_settings.model_dir).display().to_string(),
                                        )
                                        .color(MUTED)
                                        .size(12.),
                                    )
                                    .truncate(),
                                );
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Installed runtimes:");
                                for (backend, label) in [("cuda", "CUDA 12"), ("cuda13", "CUDA 13"), ("vulkan", "Vulkan"), ("rocm", "ROCm"), ("sycl", "SYCL"), ("cpu", "CPU")] {
                                    let path = runtime::backend_executable(backend);
                                    if runtime::resolve(&path).is_file() && ui.selectable_label(self.runtime_settings.executable == path, label).clicked() {
                                        self.runtime_settings.executable = path;
                                        self.runtime_settings.devices.clear();
                                    }
                                }
                                if ui.selectable_label(self.runtime_settings.executable == runtime::default_executable(), "Default / existing").clicked() {
                                    self.runtime_settings.executable = runtime::default_executable();
                                    self.runtime_settings.devices.clear();
                                }
                            });
                            muted(ui, "AMD RX 6000 and Intel: Vulkan. NVIDIA: CUDA 12 (older GPUs) or CUDA 13 (supported newer GPUs). For side-by-side installs run setup-runtime.ps1 -Backend vulkan -SideBySide.");
                            path_row(
                                ui,
                                frame,
                                "llama-server executable",
                                &mut self.runtime_settings.executable,
                                Picker::Server,
                            );
                            ui.horizontal(|ui| {
                                ui.hyperlink_to(
                                    "Official llama.cpp binaries",
                                    "https://github.com/ggml-org/llama.cpp/releases",
                                );
                                if ui.button("Restore default paths").clicked() {
                                    self.runtime_settings.executable = runtime::default_executable();
                                    self.runtime_settings.devices.clear();
                                    self.runtime_settings.model_dir = "models".into();
                                    self.runtime_settings.model_path.clear();
                                    self.runtime_settings.projector_path.clear();
                                    self.models = runtime::models("models").unwrap_or_default();
                                }
                            });
                            muted(ui, format!("Application root   {}", runtime::app_root().display()));
                        });
                    });
                } else {
                    ui.add_enabled_ui(!busy, |ui| {
                        group(ui, "Connection", |ui| {
                            ui.label("OpenAI compatible HTTP base URL");
                            ui.add(egui::TextEdit::singleline(&mut self.config.endpoint).desired_width(f32::INFINITY));
                            ui.label("Model ID");
                            ui.add(egui::TextEdit::singleline(&mut self.config.model).desired_width(f32::INFINITY));
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Model context capacity");
                                ui.add(egui::DragValue::new(&mut self.config.context_capacity).range(512..=262144).speed(256));
                            });
                            muted(ui, "Match the context window configured on the server.");
                            ui.add_space(6.0);
                            ui.label("Context embedding endpoint");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_endpoint)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the chat endpoint"));
                            ui.label("Context embedding model");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_model)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the active model"));
                            muted(ui, "Must expose an OpenAI compatible /embeddings API. Set AGENTHERA_EMBEDDING_API_KEY when authentication is required.");
                        });
                        group(ui, "Data sharing", |ui| {
                            ui.checkbox(&mut self.config.vision, "Send screenshot images to this vision model");
                            muted(ui, "Use a trusted local HTTP server. It receives messages, tool results and review requests. Set AGENTHERA_API_KEY before launch if required.");
                        });
                                });
                }
            }
            1 => {
                group(ui, "Inference mode", |ui| {
                    ui.add_enabled(!busy && !active, egui::Checkbox::new(
                        &mut self.runtime_settings.auto_inference, "Auto · Choose inference settings for me"));
                    if self.config.managed {
                        muted(ui, "Auto checks the model and available memory at each load. It chooses placement, acceleration and sampling. Context can be automatic or set below.");
                        if active {
                            if ui.add_enabled(!busy && !self.runtime.stopping(), egui::Button::new("Unload to change mode")).clicked() {
                                self.runtime.unload();
                            }
                        } else if self.runtime_settings.auto_inference {
                            if self.runtime_settings.model_path.is_empty() {
                                muted(ui, "Select a GGUF in Models to get started.");
                            } else if ui.add_enabled(!busy, egui::Button::new("Load with Auto").fill(BUTTON)).clicked() {
                                self.runtime.load(self.runtime_settings.clone());
                            }
                        }
                    } else {
                        muted(ui, "Auto chooses sampling and output length using your configured context. The external server controls hardware and acceleration.");
                    }
                });
                if self.config.managed {
                    group(ui, "GPU devices", |ui| {
                        ui.add_enabled_ui(!busy && !active, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Device IDs");
                                ui.add(egui::TextEdit::singleline(&mut self.runtime_settings.devices).hint_text("Automatic").desired_width(180.));
                                if ui.button("Auto").clicked() { self.runtime_settings.devices.clear(); }
                                if ui.button("CPU").clicked() { self.runtime_settings.devices = "none".into(); }
                            });
                        });
                        muted(ui, "Leave empty for automatic GPU placement, or enter IDs from Runtime logs (e.g. Vulkan0, CUDA0, ROCm0). Separate multiple IDs with commas. Select none for CPU-only. Unload before changing.");
                        for line in self.runtime.logs.iter().filter(|line| line.starts_with("Device ") || line.starts_with("No GPU devices")).take(16) {
                            ui.label(RichText::new(line).color(MUTED));
                        }
                    });
                }
                if self.runtime_settings.auto_inference {
                    if self.config.managed {
                        let loaded_context = self.runtime.connection.as_ref().map(|c| c.context);
                        group(ui, "Context", |ui| {
                            let settings = &mut self.runtime_settings;
                            let mut tokens = settings.auto_context.or(loaded_context).unwrap_or(8192).clamp(512, 262144);
                            let mut automatic = settings.auto_context.is_none();
                            ui.add_enabled_ui(!busy, |ui| {
                                if ui.checkbox(&mut automatic, "Choose context automatically").changed() {
                                    settings.auto_context = if automatic { None } else { Some(tokens) };
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Context tokens");
                                    if ui.add(egui::DragValue::new(&mut tokens).range(512..=262144).speed(256)).changed() {
                                        settings.auto_context = Some(tokens);
                                    }
                                    for preset in [4096, 8192, 16384, 32768] {
                                        if ui.button(format!("{}K", preset / 1024)).clicked() {
                                            settings.auto_context = Some(preset);
                                        }
                                    }
                                });
                            });
                            muted(ui, "Editing the value fixes the context size. The model limit still applies. Auto selects a size from available memory when enabled.");
                            ui.add_space(6.0);
                            ui.label("Vector embedding endpoint");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_endpoint)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the chat endpoint"));
                            ui.label("Vector embedding model");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_model)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the active model"));
                            muted(ui, "Use a local OpenAI compatible /embeddings service. A separate server avoids unloading the chat model. Set AGENTHERA_EMBEDDING_API_KEY if needed.");
                            if let Some(context) = loaded_context {
                                muted(ui, format!("Currently loaded: {context} tokens. Changes apply after unloading and loading the model."));
                            }
                        });
                    } else {
                        group(ui, "Context", |ui| {
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Context tokens");
                                    ui.add(egui::DragValue::new(&mut self.config.context_capacity).range(512..=262144).speed(256));
                                });
                            });
                            muted(ui, "Match the context window configured on the external server.");
                            ui.add_space(6.0);
                            ui.label("Vector embedding endpoint");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_endpoint)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the chat endpoint"));
                            ui.label("Vector embedding model");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_model)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the active model"));
                            muted(ui, "Must expose an OpenAI compatible /embeddings API. Set AGENTHERA_EMBEDDING_API_KEY when authentication is required.");
                        });
                    }
                    if !self.config.managed {
                        group(ui, "Automatic sampling", |ui| {
                            ui.label(runtime::Automatic::external(self.config.context_capacity).summary(false));
                        });
                    } else if let Some(c) = &self.runtime.connection {
                        if let Some(auto) = &c.automatic {
                            group(ui, "Active settings", |ui| {
                                ui.label(&auto.hardware);
                                ui.label(if c.mtp { "MTP enabled · up to 3 draft tokens" } else { "Standard decoding" });
                                ui.separator();
                                ui.label(auto.summary(true));
                            });
                        }
                    } else {
                        group(ui, "Automatic settings", |ui| {
                            ui.label(&self.runtime.status);
                            muted(ui, "Resolved settings appear here after loading. Auto uses sampling hints from the GGUF when available and falls back to coding defaults.");
                        });
                    }
                    return;
                }
                if self.config.managed {
                    if active {
                        muted(ui, "Unload the local model in Models before changing hardware or context.");
                    }
                    ui.add_enabled_ui(!busy && !active, |ui| {
                        group(ui, "Hardware and context", |ui| {
                            let s = &mut self.runtime_settings;
                            ui.checkbox(&mut s.auto_fit, "Let llama.cpp fit GPU layers to available VRAM");
                            if s.auto_fit {
                                ui.horizontal(|ui| {
                                    ui.label("Reserve per GPU");
                                    ui.add(egui::DragValue::new(&mut s.fit_margin).range(0..=65536).speed(64).suffix(" MiB"));
                                });
                            }
                            egui::Grid::new("hardware").spacing(vec2(18., 8.)).show(ui, |ui| {
                                ui.label("Context tokens");
                                ui.add(egui::DragValue::new(&mut self.runtime_settings.context).range(512..=262144).speed(256));
                                ui.horizontal(|ui| {
                                    for tokens in [4096, 8192, 16384, 32768] {
                                        ui.selectable_value(&mut self.runtime_settings.context, tokens, format!("{}K", tokens / 1024));
                                    }
                                });
                                ui.end_row();
                                if !self.runtime_settings.auto_fit {
                                    ui.label("GPU layers");
                                    ui.add(egui::DragValue::new(&mut self.runtime_settings.gpu_layers).range(0..=999));
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(&mut self.runtime_settings.gpu_layers, 0, "CPU only");
                                        ui.selectable_value(&mut self.runtime_settings.gpu_layers, 99, "99 layers");
                                    });
                                    ui.end_row();
                                }
                                ui.label("CPU threads");
                                ui.add(egui::DragValue::new(&mut self.runtime_settings.threads).range(1..=256));
                                ui.end_row();
                                ui.label("Batch size");
                                ui.add(egui::DragValue::new(&mut self.runtime_settings.batch).range(32..=4096).speed(32));
                                ui.end_row();
                                let s = &mut self.runtime_settings;
                                ui.label("Prompt threads");
                                ui.add(egui::DragValue::new(&mut s.prompt_threads).range(0..=256));
                                ui.label("0 uses CPU threads");
                                ui.end_row();
                                ui.label("Microbatch");
                                ui.add(egui::DragValue::new(&mut s.micro_batch).range(0..=s.batch).speed(16));
                                ui.label("0 uses runtime default");
                                ui.end_row();
                                for (label, cache) in [("K cache", &mut self.runtime_settings.cache_type_k), ("V cache", &mut self.runtime_settings.cache_type_v)] {
                                    ui.label(label);
                                    egui::ComboBox::from_id_salt(label).width(92.).selected_text(cache.as_str())
                                        .show_ui(ui, |ui| {
                                            for kind in runtime::CacheType::ALL {
                                                ui.selectable_value(cache, kind, kind.as_str());
                                            }
                                        });
                                    ui.end_row();
                                }
                            });
                            muted(ui, "Longer contexts use more memory. Lower cache precision can save memory at a cost to quality.");
                            ui.checkbox(&mut self.runtime_settings.cpu_kv, "Keep KV cache on CPU to save VRAM");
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
                            ui.separator();
                            ui.label("Vector embedding endpoint");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_endpoint)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the chat endpoint"));
                            ui.label("Vector embedding model");
                            ui.add(egui::TextEdit::singleline(&mut self.config.context_embedding_model)
                                .desired_width(f32::INFINITY)
                                .hint_text("Blank uses the active model"));
                            muted(ui, "Use an OpenAI compatible /embeddings service. Set AGENTHERA_EMBEDDING_API_KEY if authentication is required.");
                        });
                    });
                }
                if self.config.managed {
                    ui.add_enabled_ui(!busy && !active, |ui| {
                        group(ui, "Mixture of experts (MoE)", |ui| {
                            use runtime::ExpertPlacement;
                            let s = &mut self.runtime_settings;
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Apply Ornith 35B · 8 GiB preset").clicked() { s.ornith_8gb(); }
                                muted(ui, "Text only · 8K context · 28 CPU expert layers · MTP 3");
                            });
                            muted(ui, "The preset resets hardware and cache options and clears the vision projector. It keeps your selected model and CPU thread count.");
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Expert weights");
                                ui.selectable_value(&mut s.experts, ExpertPlacement::Default, "Runtime default");
                                ui.selectable_value(&mut s.experts, ExpertPlacement::FirstLayers, "First layers on CPU");
                                ui.selectable_value(&mut s.experts, ExpertPlacement::AllCpu, "All on CPU");
                            });
                            if s.experts != ExpertPlacement::Default {
                                if s.experts == ExpertPlacement::FirstLayers {
                                    ui.horizontal(|ui| {
                                        ui.label("Layers with CPU experts");
                                        ui.add(egui::DragValue::new(&mut s.cpu_expert_layers).range(1..=999));
                                    });
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("GPU expert cache");
                                    ui.add(egui::DragValue::new(&mut s.expert_cache_mib).range(0..=65536).speed(64).suffix(" MiB"));
                                    if s.expert_cache_mib > 0 {
                                        ui.label("Cache misses handled by CPU");
                                        ui.add(egui::DragValue::new(&mut s.expert_cpu_percent).range(0..=100).suffix("%"));
                                    }
                                });
                                muted(ui, "More CPU layers save VRAM while attention can stay on the GPU. The optional expert cache uses extra VRAM. Set it to 0 to disable it.");
                            }
                            muted(ui, "Expert settings apply only to MoE models with GPU layers. They do not change how many experts the model uses per token.");
                        });
                        group(ui, "Acceleration", |ui| {
                            ui.checkbox(&mut self.runtime_settings.mtp, "Enable native MTP when model metadata supports it");
                            ui.add_enabled_ui(self.runtime_settings.mtp, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("Maximum draft tokens");
                                    ui.add(egui::DragValue::new(&mut self.runtime_settings.mtp_draft).range(1..=16));
                                });
                            });
                            muted(ui, "Requires a compatible llama.cpp runtime. Standard GGUFs automatically use normal decoding.");
                            ui.checkbox(&mut self.runtime_settings.projector_cpu, "Run vision projector on CPU (save VRAM)");
                            muted(ui, "CPU image encoding may be slower, but preserves GPU memory for the language model.");
                        });
                    });
                }
                group(ui, "Reasoning", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Maximum reasoning tokens");
                        ui.add(egui::DragValue::new(&mut self.config.max_reasoning_tokens)
                            .range(0..=65_536).speed(128).suffix(" tokens"));
                    });
                    muted(ui, "Soft target only. As the model approaches this amount, it is instructed to finish its current reasoning and provide its answer or next necessary tool call. This setting never stops or truncates generation. Set 0 to disable. Maximum output tokens remains a separate limit.");
                });
                group(ui, "Sampling", |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        sampling_presets(ui, &mut self.config);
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
                        muted(ui, "A fixed seed helps compare prompts. External servers may ignore this value.");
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
                    group(ui, "Agent team", |ui| {
                        use agent::team::Opening;
                        ui.checkbox(&mut self.config.team_mode, "Use team mode for chat");
                        team_roster(ui, self.chat_settings.avatars);
                        let team = &mut self.config.team_settings;
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Start each turn");
                            ui.selectable_value(&mut team.opening, Opening::Full, "Full team");
                            ui.selectable_value(&mut team.opening, Opening::Critic, "Critic only");
                            ui.selectable_value(&mut team.opening, Opening::OnDemand, "On demand");
                        });
                        muted(ui, match team.opening {
                            Opening::Full => "Strategist opens with the plan and may consult a specialist. Practicality checks feasibility; Critic reviews risks. A directed answer can replace that specialist’s opening contribution.",
                            Opening::Critic => "One independent risk review before Agenthera starts. Skip opening proposals and peer replies.",
                            Opening::OnDemand => "Agenthera starts immediately and consults members only when it asks a specific question.",
                        });
                        muted(ui, "Advisors use direct responses without a separate reasoning stream. Lead reasoning is unchanged.");
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Tokens per advisor");
                            ui.add(egui::DragValue::new(&mut team.reply_tokens).range(0..=2048).speed(16));
                            ui.selectable_value(&mut team.reply_tokens, 0, "Auto (256)");
                            ui.selectable_value(&mut team.reply_tokens, 256, "256");
                            ui.selectable_value(&mut team.reply_tokens, 512, "512");
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Peer replies per discussion");
                            ui.add(egui::DragValue::new(&mut team.peer_replies).range(0..=3));
                            if team.opening != Opening::OnDemand {
                                ui.label("Failure reviews per turn");
                                ui.add(egui::DragValue::new(&mut team.failure_reviews).range(0..=4));
                            }
                        });
                        if team.opening == Opening::Full {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Interjection checks per turn");
                                ui.add(egui::DragValue::new(&mut team.interjections).range(0..=6));
                            });
                            muted(ui, "Any advisor can interject Agenthera after meaningful new tool evidence. Specialists rotate; checks with no objections remain silent. Zero disables successful checkpoint reviews.");
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Investigation tools per advisor");
                            ui.add(egui::DragValue::new(&mut team.research_calls).range(0..=6));
                        });
                        muted(ui, "Advisors independently inspect workspace files and, when enabled, public documentation. Maximum 18 investigation calls per user turn. Zero disables advisor tools. Only Agenthera executes changes.");
                        muted(ui, "Strategist coordinates useful specialist investigations and may mention an advisor in openings, consultations or automatic reviews. The recipient speaks next within the reply budget. Set peer replies to zero to disable mentions.");
                    });
                    group(ui, "Team system prompts", |ui| {
                        muted(ui, "Agenthera adds a mandatory independent recommendation contract to each prompt. Peer questions are optional and should be reserved for important decisions or uncertainties. Replies stream live; only recommendations enter the lead context. Select Save settings to keep changes after restart.");
                        for role in agent::team::MEMBERS {
                            egui::CollapsingHeader::new(role.name).id_salt(("team_prompt", role.name)).show(ui, |ui| {
                                let prompts = &mut self.config.team_prompts;
                                let mut default = String::new();
                                let prompt = prompts.get_mut(role.name).unwrap_or_else(|| {
                                    default = role.default_prompt();
                                    &mut default
                                });
                                let changed = ui.add(egui::TextEdit::multiline(prompt)
                                    .id_salt(("team_prompt_text", role.name))
                                    .desired_rows(8).desired_width(f32::INFINITY)).changed();
                                if prompt.trim().is_empty() { muted(ui, "An empty prompt uses the default instructions."); }
                                if changed && !prompts.contains_key(role.name) {
                                    prompts.insert(role.name.into(), default);
                                }
                                if ui.add_enabled(prompts.contains_key(role.name), egui::Button::new("Reset to default")).clicked() {
                                    prompts.remove(role.name);
                                }
                            });
                        }
                    });
                    group(ui, "Tool execution", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Maximum tool rounds");
                            ui.add(egui::DragValue::new(&mut self.config.max_rounds).range(1..=128));
                            ui.label("Parallel file tools");
                            ui.add(egui::DragValue::new(&mut self.config.max_parallel_tools).range(1..=8));
                        });
                        ui.checkbox(&mut self.config.batch_tool_calls, "Batch multiple tool calls per model response");
                        muted(ui, "Batching lets independent tools run together. Leave it off to generate one call at a time.");
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Model inactivity timeout (seconds)");
                            ui.add(egui::DragValue::new(&mut self.config.timeout_secs).range(30..=3600));
                            ui.label("Command timeout (seconds)");
                            ui.add(egui::DragValue::new(&mut self.config.command_timeout_secs).range(10..=3600));
                        });
                        muted(ui, "The model timeout applies to network inactivity. A healthy stream can run longer.");
                    });
                    group(ui, "Computer use", |ui| {
                        ui.add_enabled(!self.busy(), egui::Checkbox::new(
                            &mut self.config.computer_use_enabled,
                            "Enable Agenthera desktop control",
                        ));
                        ui.add_enabled(!self.busy() && self.config.computer_use_enabled, egui::Checkbox::new(
                            &mut self.config.live_desktop,
                            "Enable live desktop by default",
                        ));
                        muted(ui, "Disabled by default. Every session requires separate approval. Screenshots are sent to the configured vision model; anything visible on screen may be exposed.");
                        muted(ui, if cfg!(windows) {
                            "Windows: per monitor desktop capture and input are supported. Use monitor specific screenshots for accurate targeting. Press Esc globally or use Stop control to revoke access and cancel the task."
                        } else if cfg!(target_os = "linux") {
                            "Linux: requires X11, XRandR and XTEST. Wayland is not supported. Linux text entry is currently ASCII only."
                        } else {
                            "This operating system does not have a supported native desktop backend."
                        });
                        if !self.config.vision {
                            muted(ui, "Vision is currently disabled. Enable image delivery and reload a compatible vision model before starting Computer Use.");
                        }
                    });
                    group(ui, "Additional system instructions", |ui| {
                        muted(ui, "Applied to future tasks. Keep project specific notes in workspace memory.");
                        ui.add(egui::TextEdit::multiline(&mut self.config.instructions).desired_rows(6).desired_width(f32::INFINITY));
                    });
                    group(ui, "Command execution", |ui| {
                        ui.label(crate::sandbox::backend_label());
                        ui.checkbox(
                            &mut self.config.sandbox_workspace_writes,
                            if cfg!(windows) { "Enable native commands (independent review required)" } else { "Allow commands to modify the selected workspace" },
                        );
                        muted(ui, if cfg!(windows) {
                            "File tools stay within the selected workspace. Native commands start there but are not OS isolated; each requires independent review and may access host files, tools and the network. Disable native commands to use file tools only."
                        } else {
                            "Sandbox commands run without network or host home access. There is no fallback to host execution."
                        });
                    });
                    group(ui, "Web browsing", |ui| {
                        ui.checkbox(&mut self.config.web_browsing,"Enable public web search and page reading");
                        muted(ui,"Read-only HTTPS requests require approval; no browser account or API key is used. Search queries and page URLs are sent to external sites. Web content is untrusted.");
                    });
                    group(ui, "Screenshot permissions", |ui| {
                        muted(ui, "Choose Always allow screenshots in a preview prompt to trust a workspace. Previews run outside the command sandbox. Save settings after revoking access.");
                        if self.config.screenshot_workspaces.is_empty() { muted(ui, "All workspaces require approval."); }
                        self.config.screenshot_workspaces.retain(|root| {
                            ui.horizontal_wrapped(|ui| {
                                let revoke = ui.button("Revoke").clicked();
                                ui.label(agent::display_path(root));
                                !revoke
                            }).inner
                        });
                    });
                    group(ui, "Tool approval", |ui| {
                        ui.checkbox(
                            &mut self.config.auto_approve_workspace,
                            "Automatically approve workspace tools",
                        );
                        muted(ui, "File tools can change project files. Sensitive file access and semantic proposals still require approval.");
                        ui.add_enabled_ui(!self.config.auto_approve_workspace, |ui| {
                            ui.checkbox(&mut self.config.review.enabled, "Apply file approval rules");
                            ui.add_enabled_ui(self.config.review.enabled, |ui| {
                                ui.checkbox(&mut self.config.review.workspace_edits, "Automatically approve ordinary workspace source edits");
                            });
                        });
                        ui.separator();
                        ui.label("CLI Auto Review (always active)");
                        muted(ui, "An independent reviewer checks every command. Deny blocks execution. Ask or an unavailable review requires your approval.");
                        ui.checkbox(&mut self.config.review.accept_reviewer, "Automatically run every command the reviewer accepts");
                        if self.config.review.accept_reviewer {
                            muted(ui, "Accept skips confirmation even when local checks flag a command as risky. On Windows, commands run with your user permissions and can access files outside the project and the network.");
                        } else {
                            ui.checkbox(&mut self.config.review.low_risk_commands, "Automatically accept eligible low risk commands");
                            ui.checkbox(&mut self.config.review.rust_commands, "Trust Rust project builds and tests");
                            ui.checkbox(&mut self.config.review.trusted_builds, "Trust other installed build and package tools");
                            muted(ui, "Local rules also apply. Builds can execute project or dependency code. Shell scripts, external paths and sensitive operations require confirmation.");
                        }
                    });
                });
            }
            3 => {
                ui.add_enabled_ui(!busy, |ui| {
                    group(ui, "Project", |ui| {
                        let picked = path_row(ui, frame, "Workspace folder", &mut self.workspace_input, Picker::Folder);
                        if picked || primary(ui, "Open project folder").clicked() {
                            let path = self.workspace_input.clone();
                            match self.switch_project(&path) {
                                Ok(()) => self.settings_notice = "Project opened.".into(),
                                Err(error) => self.settings_notice = format!("Unable to open project: {error}"),
                            }
                        }
                        if ui.button("Refresh workspace").clicked() { self.refresh_files(); }
                        muted(ui, "Each directory has its own conversations. Opening a folder restores its saved chats.");
                    });
                    group(ui, "Agent memory", |ui| {
                        ui.checkbox(
                            &mut self.config.workspace_memory,
                            "Use persistent workspace objectives and memory",
                        );
                        muted(ui, "Edit .agenthera/agent.toml for project goals and conventions. Local task checkpoints live in agent-memory.json. Semantic jobs use their own rules.");
                    });
                });
            }
            4 => {
                group(ui, "Local server", |ui| {
                    ui.label(RichText::new(&self.runtime.status).strong());
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.log_filter)
                                .hint_text("Filter log entries…")
                                .desired_width((ui.available_width() - 100.).max(80.)),
                        );
                        if ui.button("Clear filter").clicked() {
                            self.log_filter.clear();
                        }
                    });
                    let query = self.log_filter.trim().to_lowercase();
                    let visible: Vec<_> = self
                        .runtime
                        .logs
                        .iter()
                        .map(String::as_str)
                        .filter(|line| query.is_empty() || line.to_lowercase().contains(&query))
                        .collect();
                    ui.horizontal(|ui| {
                        muted(ui, format!("{} of {} entries", visible.len(), self.runtime.logs.len()));
                        if ui.add_enabled(!visible.is_empty(), egui::Button::new("Copy visible")).clicked() {
                            ui.ctx().copy_text(visible.join("\n"));
                            self.settings_notice = "Visible log entries copied.".into();
                        }
                    });
                    if visible.is_empty() {
                        muted(
                            ui,
                            if self.runtime.logs.is_empty() {
                                "Load a local model to see server output."
                            } else {
                                "No matching entries."
                            },
                        );
                    } else {
                        Frame::default().fill(BG).corner_radius(8).inner_margin(12).show(ui, |ui| {
                            for line in visible {
                                ui.add(egui::Label::new(RichText::new(line).monospace().size(12.0)).wrap());
                            }
                        });
                    }
                });
            }
            5 => {
                group(ui, "Your picture", |ui| {
                    self.profile.show(ui, 64.0);
                    path_row(ui, frame, "Profile image", &mut self.profile_path, Picker::Image);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Import picture").clicked() {
                            self.settings_notice =
                                match self.profile.import(ui.ctx(), self.profile_path.trim().trim_matches('"')) {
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
            7 => appearance(ui, &mut self.chat_settings, &self.profile),
            _ => {
                group(ui, "Agenthera", |ui| {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_sections_and_related_controls() {
        for (index, (name, _, _)) in PAGES.iter().enumerate() {
            assert!(page_matches(index, ""));
            assert!(page_matches(index, &name.to_lowercase()));
        }
        assert!(page_matches(1, "gpu cache"));
        assert!(page_matches(1, "moe"));
        assert!(page_matches(1, "ornith"));
        assert!(page_matches(1, "auto"));
        assert!(page_matches(2, "auto review"));
        assert!(page_matches(7, "font size"));
        assert!(!page_matches(0, "font size"));
    }
}
