// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use super::{
    ide::{icon, icon_button, Glyph, Section},
    *,
};

fn chrome() -> Frame {
    Frame::default()
        .fill(SIDE)
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::symmetric(12, 7))
}

fn title_bar_interaction(ui: &mut egui::Ui) -> egui::Response {
    let content = egui::Rect::from_min_size(
        ui.min_rect().min,
        Vec2::new(ui.available_width(), 30.0),
    );
    // Include the frame margins so the whole header participates in dragging.
    let title = chrome().outer_rect(content);
    ui.interact(title, ui.scope_id().with("window_drag"), egui::Sense::click_and_drag())
}

fn name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Workspace")
}

fn nav_item(ui: &mut egui::Ui, glyph: Glyph, label: &str, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), egui::Sense::click());
    if selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            5,
            if selected {
                Color32::from_rgb(47, 34, 75)
            } else {
                CARD
            },
        );
    }
    if selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + 3.0, rect.bottom())),
            2,
            PURPLE,
        );
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(9.0);
    icon(
        &mut child,
        glyph,
        23.0,
        if selected { PURPLE } else { TEXT },
    );
    child.add(egui::Label::new(RichText::new(label).size(13.0).color(if selected {
        Color32::WHITE
    } else {
        TEXT
    })).selectable(false));
    response
}

const AGENT_TOOLS_HEADER_HEIGHT: f32 = 28.0;

fn agent_tools_header_rect(bounds: egui::Rect, open: bool) -> egui::Rect {
    let height = AGENT_TOOLS_HEADER_HEIGHT.min(bounds.height().max(0.0));
    let top = if open {
        bounds.top()
    } else {
        bounds.bottom() - height
    };
    egui::Rect::from_min_size(
        egui::pos2(bounds.left(), top),
        Vec2::new(bounds.width(), height),
    )
}

fn agent_tools_top_spacer(available_height: f32, item_spacing: f32, open: bool) -> f32 {
    if open {
        0.0
    } else {
        (available_height - AGENT_TOOLS_HEADER_HEIGHT - item_spacing).max(0.0)
    }
}

fn tool_row(ui: &mut egui::Ui, label: &str, glyph: Glyph, active: bool) -> egui::Response {
    Frame::default()
        .fill(if active { CARD } else { TEXT_BLOCK })
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icon(ui, glyph, 14.0, if active { TEXT } else { MUTED });
                ui.add(
                    egui::Label::new(RichText::new(label).size(11.5).color(if active {
                        TEXT
                    } else {
                        MUTED
                    }))
                    .truncate()
                    .selectable(false),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    icon(ui, Glyph::Check, 12.0, if active { GREEN } else { MUTED });
                });
            });
        })
        .response
        .interact(egui::Sense::click())
}

impl Agenthera {
    fn project_dialog(&self, frame: &eframe::Frame) -> Option<String> {
        let mut dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Open project folder");
        if Path::new(&self.config.workspace).is_dir() {
            dialog = dialog.set_directory(&self.config.workspace);
        }
        dialog.pick_folder().map(|p| p.display().to_string())
    }

    pub(super) fn workspace_header(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        egui::Panel::top("workspace_header")
            .resizable(false)
            .frame(chrome())
            .show(ui, |ui| {
                let drag = title_bar_interaction(ui);
                if drag.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                ui.horizontal(|ui| {
                    icon(ui, Glyph::Logo, 30.0, PURPLE);
                    ui.add(egui::Label::new(RichText::new("Agenthera").size(18.0).strong()).selectable(false));
                    ui.add_space(10.0);
                    let locked = self.busy()
                        || self.rename.is_some()
                        || self.delete.is_some()
                        || self.wipe_project.is_some()
                        || self.semantic.active()
                        || self.inference_gate.load(Ordering::Acquire);
                    let mut chosen = None;
                    ui.add_enabled_ui(!locked, |ui| {
                        icon(ui, Glyph::Folder, 18.0, MUTED);
                        ui.menu_button(format!("{}  ▾", name(&self.config.workspace)), |ui| {
                            ui.set_min_width(210.0);
                            ui.label(RichText::new("Projects").strong().color(MUTED));
                            for (_, workspace) in &self.projects {
                                if ui
                                    .selectable_label(
                                        workspace == &self.config.workspace,
                                        name(workspace),
                                    )
                                    .on_hover_text(workspace)
                                    .clicked()
                                {
                                    chosen = Some(workspace.clone());
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Open project folder…").clicked() {
                                chosen = self.project_dialog(frame);
                                ui.close();
                            }
                        });
                    });
                    if let Some(path) = chosen {
                        if let Err(error) = self.switch_project(&path) {
                            self.history_notice = error;
                            self.ide.section = Section::History;
                        }
                    }
                    ide::icon(ui, Glyph::Cube, 18.0, PURPLE);
                    self.composer_model(
                        ui,
                        !self.busy()
                            && !self.semantic.active()
                            && !self.inference_gate.load(Ordering::Acquire),
                    );
                    if ui.available_width() > 240.0 {
                        let local = self.config.managed;
                        let label = if local {
                            "llama.cpp"
                        } else {
                            "External inference"
                        };
                        ui.horizontal(|ui| {
                            let color = if self.runtime.connection.is_some() || !local {
                                GREEN
                            } else {
                                MUTED
                            };
                            ui.add(egui::Label::new(RichText::new("●").color(color)).selectable(false));
                            if ui
                                .button(label)
                                .on_hover_text(&self.runtime.status)
                                .clicked()
                            {
                                self.settings_tab = 1;
                                self.settings = true;
                            }
                        });
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Glyph::Close, 16.0, TEXT, "Close window").clicked() {
                            self.request_window_close(ui.ctx());
                        }
                        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                        if icon_button(
                            ui,
                            if maximized {
                                Glyph::Restore
                            } else {
                                Glyph::Stop
                            },
                            15.0,
                            TEXT,
                            "Maximize or restore",
                        )
                        .clicked()
                        {
                            ui.ctx()
                                .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }
                        if icon_button(ui, Glyph::Minimize, 16.0, TEXT, "Minimize window").clicked()
                        {
                            ui.ctx()
                                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        ui.add_space(8.0);
                        if ui.button("Settings").clicked() {
                            self.settings = true;
                        }
                        icon(ui, Glyph::Settings, 19.0, MUTED);
                    });
                });
            });
    }

    pub(super) fn workspace_navigation(&mut self, ui: &mut egui::Ui) {
        let width = if ui.ctx().content_rect().width() < 1150.0 {
            76.0
        } else {
            88.0
        };
        egui::Panel::left("activity_bar")
            .resizable(false)
            .exact_size(width)
            .frame(
                Frame::default()
                    .fill(SIDE)
                    .stroke(Stroke::new(1.0, BORDER))
                    .inner_margin(egui::Margin::same(2)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (glyph, label, section) in [
                    (Glyph::Code, "Workspace", Section::Workspace),
                    (Glyph::History, "History", Section::History),
                    (Glyph::Bot, "Agents", Section::Agents),
                    (Glyph::Cube, "Models", Section::Models),
                ] {
                    if nav_item(ui, glyph, label, self.ide.section == section).clicked() {
                        self.ide.section = section;
                    }
                }
                if nav_item(ui, Glyph::Settings, "Settings", false).clicked() {
                    self.settings = true;
                }
            });
    }

    pub(super) fn workspace_sidebar(&mut self, ui: &mut egui::Ui) {
        let width = if ui.ctx().content_rect().width() < 1150.0 {
            205.0
        } else {
            285.0
        };
        egui::Panel::left("workspace_sidebar")
            .default_size(width)
            .size_range(195.0..=340.0)
            .frame(
                Frame::default()
                    .fill(SIDE)
                    .stroke(Stroke::new(1.0, BORDER))
                    .inner_margin(egui::Margin::same(9)),
            )
            .show(ui, |ui| match self.ide.section {
                Section::Workspace => self.workspace_files(ui),
                Section::History => self.workspace_history(ui),
                Section::Agents => self.workspace_agents(ui),
                Section::Models => self.workspace_models(ui),
            });
    }

    fn workspace_files(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let root = ui.label(
                RichText::new(name(&self.config.workspace).to_uppercase())
                    .strong()
                    .size(13.0),
            );
            root.context_menu(|ui| {
                if ui.button("Semantic rules…").clicked() {
                    self.semantic.edit_scope(Path::new("."), true);
                    self.ide.section = Section::Agents;
                    self.right_tab = 2;
                    ui.close();
                }
                ui.separator();
                let can_wipe = !self.busy()
                    && self.rename.is_none()
                    && self.delete.is_none()
                    && self.wipe_project.is_none()
                    && !self.semantic.active()
                    && !self.inference_gate.load(Ordering::Acquire)
                    && !self.ide.editor.dirty()
                    && self.history.as_ref().is_some_and(|history| !history.busy());
                if ui.add_enabled(can_wipe, egui::Button::new(RichText::new("Wipe project").color(RED)))
                    .on_hover_text("Remove .agenthera metadata and all saved chats for this project; source files are preserved.")
                    .clicked()
                {
                    self.wipe_project = Some(WipeProjectDialog {
                        anchor: root.rect.right_top() + egui::vec2(8.0, 0.0),
                        error: None,
                    });
                    ui.close();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, Glyph::Refresh, 15.0, MUTED, "Refresh workspace").clicked() {
                    self.refresh_files();
                    self.ide.editor.disk_changed(None);
                }
            });
        });
        let height = (ui.available_height() * 0.51).max(130.0);
        egui::ScrollArea::vertical()
            .id_salt("ide_tree")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(path) = self.files.show(ui, self.ide.editor.selected_path()) {
                    self.ide.editor.open_file(&path);
                }
            });
        if let Some((path, directory)) = self.files.take_semantic_selection() {
            self.semantic.edit_scope(&path, directory);
            self.ide.section = Section::Agents;
            self.right_tab = 2;
        }
        ui.separator();
        self.workspace_tools(ui);
    }

    fn workspace_tools(&mut self, ui: &mut egui::Ui) {
        let enabled = |n: &str| match n {
            "computer" => self.config.computer_use_enabled && self.config.vision
                && (cfg!(windows) || cfg!(target_os = "linux")),
            _ => self.config.web_browsing || !n.starts_with("web_"),
        };
        let count = self.ide.tools.iter().filter(|(n, _)| enabled(n)).count();
        let id = ui.make_persistent_id("workspace_agent_tools");
        let mut section =
            egui::containers::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                true,
            );

        // Register the click against the header's current position before laying
        // it out. This lets a collapse move the header to the bottom immediately.
        let bounds = ui.available_rect_before_wrap();
        let hit_rect = agent_tools_header_rect(bounds, section.is_open());
        let arrow_rect = egui::Rect::from_min_size(
            hit_rect.min,
            Vec2::new(ui.spacing().indent, hit_rect.height()),
        );
        let label_hit_rect = egui::Rect::from_min_max(
            egui::pos2(arrow_rect.right(), hit_rect.top()),
            hit_rect.right_bottom(),
        );
        let arrow_response = ui.interact(arrow_rect, section.id(), egui::Sense::click());
        let label_response = ui.interact(
            label_hit_rect,
            section.id().with("label"),
            egui::Sense::click(),
        );
        if arrow_response.clicked() || label_response.clicked() {
            section.toggle(ui);
        }

        let top_spacer = agent_tools_top_spacer(
            bounds.height(),
            ui.spacing().item_spacing.y,
            section.is_open(),
        );
        if top_spacer > 0.0 {
            ui.add_space(top_spacer);
        }

        let (header_rect, header_layout_response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), AGENT_TOOLS_HEADER_HEIGHT),
            egui::Sense::hover(),
        );
        if arrow_response.hovered() || label_response.hovered() {
            ui.painter()
                .rect_filled(header_rect, 4.0, ui.visuals().widgets.hovered.bg_fill);
        }
        egui::containers::collapsing_header::paint_default_icon(
            ui,
            section.openness(ui.ctx()),
            &arrow_response,
        );
        let label_rect = egui::Rect::from_min_max(
            egui::pos2(header_rect.left() + ui.spacing().indent, header_rect.top()),
            header_rect.right_bottom(),
        );
        let mut header_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(label_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        header_ui.add(
            egui::Label::new(
                RichText::new(format!("Agent Tools  ·  {count} enabled"))
                    .strong()
                    .color(PURPLE),
            )
            .selectable(false),
        );

        if section.is_open() {
            section.show_body_indented(&header_layout_response, ui, |ui| {
                let available_height = ui.available_height().max(1.0);
                egui::ScrollArea::vertical()
                    .id_salt("workspace_agent_tools_content")
                    .max_height(available_height)
                    .min_scrolled_height(available_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let limit = if self.ide.tools_expanded {
                            usize::MAX
                        } else {
                            8
                        };
                        let tools: Vec<_> = self.ide.tools.iter().take(limit).cloned().collect();
                        ui.columns(2, |columns| {
                            for (index, (tool, description)) in tools.iter().enumerate() {
                                let column = &mut columns[index % 2];
                                let active = enabled(tool);
                                let (label, _, glyph) = tool_label(tool, description);
                                column.push_id(tool, |ui| {
                                    let response = tool_row(ui, label, glyph, active)
                                        .on_hover_text(description);
                                    if response.clicked() {
                                        self.ide.tool_detail = if self.ide.tool_detail.as_deref()
                                            == Some(tool.as_str())
                                        {
                                            None
                                        } else {
                                            Some(tool.clone())
                                        };
                                    }
                                    if self.ide.tool_detail.as_deref() == Some(tool.as_str()) {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(description).size(11.0).color(MUTED),
                                            )
                                            .wrap(),
                                        );
                                    }
                                    ui.add_space(4.0);
                                });
                            }
                        });
                        if self.ide.tools.len() > 8
                            && ui
                                .add_sized(
                                    [ui.available_width(), 24.0],
                                    egui::Button::new(if self.ide.tools_expanded {
                                        "Show fewer tools  ▴"
                                    } else {
                                        "View all tools  ▾"
                                    }),
                                )
                                .clicked()
                        {
                            self.ide.tools_expanded = !self.ide.tools_expanded;
                        }
                    });
            });
        } else {
            section.store(ui.ctx());
        }
    }

    fn workspace_history(&mut self, ui: &mut egui::Ui) {
        ui.heading("History");
        if ui
            .add_enabled(!self.busy(), egui::Button::new("+  New conversation"))
            .clicked()
        {
            self.new_session();
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.history_search)
                .hint_text("Search conversations…")
                .desired_width(f32::INFINITY),
        );
        if !self.history_notice.is_empty() {
            ui.colored_label(RED, &self.history_notice);
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("history_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut action = None;
                let mut copy = None;
                let locked = self.busy() || self.rename.is_some() || self.delete.is_some() || self.wipe_project.is_some();
                let mut order: Vec<_> = (0..self.sessions.len()).collect();
                order.sort_by_key(|&i| {
                    (
                        !self.sessions[i].pinned,
                        std::cmp::Reverse(self.sessions[i].updated),
                    )
                });
                let query = self.history_search.trim().to_lowercase();
                for i in order {
                    let session = &self.sessions[i];
                    if !query.is_empty() && !session.title.to_lowercase().contains(&query) {
                        continue;
                    }
                    let title = if session.pinned {
                        format!("★  {}", session.title)
                    } else {
                        session.title.clone()
                    };
                    ui.push_id(&session.id, |ui| {
                        let response = ui.add_enabled(
                            !locked,
                            egui::Button::new(title)
                                .selected(i == self.selected)
                                .min_size(Vec2::new(ui.available_width(), 29.0)),
                        );
                        if response.clicked() {
                            action = Some(ConversationAction::Select(i));
                        }
                        response.context_menu(|ui| {
                            if ui.button("Rename").clicked() {
                                action = Some(ConversationAction::Rename(i));
                                ui.close();
                            }
                            if ui
                                .button(if session.pinned { "Unpin" } else { "Pin" })
                                .clicked()
                            {
                                action = Some(ConversationAction::Pin(i));
                                ui.close();
                            }
                            if ui.button("Duplicate").clicked() {
                                action = Some(ConversationAction::Duplicate(i));
                                ui.close();
                            }
                            if ui.button("Copy full chat").clicked() {
                                copy = Some(i);
                                ui.close();
                            }
                            if ui
                                .button(RichText::new("Delete conversation").color(RED))
                                .clicked()
                            {
                                action = Some(ConversationAction::Delete(
                                    i,
                                    response.rect.right_top() + egui::vec2(8.0, 0.0),
                                ));
                                ui.close();
                            }
                        });
                    });
                }
                if let Some(i) = copy {
                    self.copy_full_chat(ui.ctx(), i);
                }
                if let Some(action) = action {
                    self.conversation_action(action);
                }
            });
    }

    fn workspace_agents(&mut self, ui: &mut egui::Ui) {
        ui.heading("Agents");
        self.team_toggle(ui, self.busy());
        if self.config.team_mode {
            team_roster(ui, true);
        }
        if ui.button("Agent settings").clicked() {
            self.settings_tab = 2;
            self.settings = true;
        }
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.right_tab != 2, "Run log")
                .clicked()
            {
                self.right_tab = 1;
            }
            if ui
                .selectable_label(self.right_tab == 2, "Semantic")
                .clicked()
            {
                self.right_tab = 2;
            }
        });
        ui.separator();
        if self.right_tab == 2 {
            self.semantic.show(ui);
            return;
        }
        let elapsed = self
            .started
            .map(|t| t.elapsed())
            .unwrap_or(self.elapsed)
            .as_secs();
        ui.label(
            RichText::new(&self.status)
                .strong()
                .color(if self.failed { RED } else { GREEN }),
        );
        muted(
            ui,
            format!("Elapsed {}m {:02}s", elapsed / 60, elapsed % 60),
        );
        if self.inference_totals.requests > 0 {
            muted(ui, self.inference_totals.label());
        }
        if let Some(stats) = self.generation_stats {
            muted(ui, stats.label());
        }
        if self.busy() && ui.button("Stop task").clicked() {
            self.stop();
        }
        egui::ScrollArea::vertical()
            .id_salt("agent_run_log")
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.activities.is_empty() {
                    muted(ui, "Run logs appear when a task runs.");
                }
                for item in &self.activities {
                    ui.label(RichText::new(item).monospace().size(12.0));
                }
            });
    }

    fn workspace_models(&mut self, ui: &mut egui::Ui) {
        ui.heading("Models");
        self.composer_model(
            ui,
            !self.busy() && !self.semantic.active() && !self.inference_gate.load(Ordering::Acquire),
        );
        if ui.button("Model settings").clicked() {
            self.settings_tab = 0;
            self.settings = true;
        }
        ui.separator();
        muted(
            ui,
            if self.config.managed {
                &self.runtime.status
            } else {
                &self.config.model
            },
        );
        if self.config.managed
            && self.runtime.active()
            && ui.button("Unload model").clicked()
            && !self.busy()
        {
            self.runtime.unload();
        }
    }

    pub(super) fn workspace_status(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("workspace_status")
            .resizable(false)
            .frame(chrome())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    icon(ui, Glyph::Branch, 16.0, MUTED);
                    ui.label(self.ide.branch.as_deref().unwrap_or("No Git repository"));
                    ui.separator();
                    icon(ui, Glyph::File, 15.0, MUTED);
                    ui.label(format!("{} open tabs", self.ide.editor.tab_count()));
                    ui.separator();
                    ui.colored_label(GREEN, "●");
                    ui.label(if self.config.managed {
                        "Local inference"
                    } else {
                        "External inference"
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let pending = self.approval.is_some();
                        ui.label(
                            RichText::new(if pending {
                                "Approval pending"
                            } else {
                                "No pending approvals"
                            })
                            .color(if pending {
                                PURPLE
                            } else {
                                TEXT
                            }),
                        );
                        icon(ui, Glyph::Check, 16.0, if pending { PURPLE } else { GREEN });
                    });
                });
            });
    }

    pub(super) fn workspace_editor(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        let pending = self.approval.as_ref().and_then(|approval| approval.live_edit);
        let mut decision = None;
        let previous = self.ide.editor.selected_path().map(Path::to_path_buf);
        let width = if ui.ctx().content_rect().width() < 1250.0 {
            360.0
        } else {
            480.0
        };
        egui::Panel::right("workspace_editor")
            .resizable(true)
            .default_size(width)
            .size_range(320.0..=850.0)
            .frame(
                Frame::default()
                    .fill(BG)
                    .stroke(Stroke::new(1.0, BORDER))
                    .inner_margin(egui::Margin::same(7)),
            )
            .show(ui, |ui| {
                decision = self.ide.editor.show(ui, busy, pending);
            });
        if let Some(decision) = decision {
            if let Some(approval) = self.approval.take() { let _ = approval.reply.send(decision); }
        }
        if self.ide.editor.selected_path() != previous.as_deref() {
            if let Some(path) = self.ide.editor.selected_path() {
                self.files.reveal(path);
            }
        }
    }

    fn request_window_close(&mut self, ctx: &egui::Context) {
        if self.ide.editor.dirty() && !self.ide.allow_close {
            self.ide.close_pending = true;
        } else {
            self.ide.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(super) fn workspace_window_controls(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        if ctx.input(|i| i.viewport().close_requested())
            && self.ide.editor.dirty()
            && !self.ide.allow_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ide.close_pending = true;
        }
        if self.ide.close_pending {
            let mut cancel = false;
            let mut discard = false;
            let mut save = false;
            egui::Modal::new(egui::Id::unique("close_workspace"))
                .frame(
                    Frame::default()
                        .fill(SIDE)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(8)
                        .inner_margin(18),
                )
                .show(ctx, |ui| {
                    ui.heading("Unsaved files");
                    ui.label("Save your changes before closing Agenthera?");
                    if !self.ide.close_error.is_empty() {
                        ui.colored_label(RED, &self.ide.close_error);
                    }
                    ui.horizontal(|ui| {
                        cancel = ui.button("Cancel").clicked();
                        discard = ui.button("Discard and close").clicked();
                        save = ui
                            .add_enabled(!self.busy(), egui::Button::new("Save and close"))
                            .clicked();
                    });
                });
            if cancel {
                self.ide.close_pending = false;
                self.ide.close_error.clear();
            }
            if save {
                match self.ide.editor.save_all() {
                    Ok(()) => discard = true,
                    Err(error) => self.ide.close_error = error,
                }
            }
            if discard {
                self.ide.allow_close = true;
                self.ide.close_pending = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if ctx.input(|i| {
            i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
        }) {
            return;
        }
        let r = ctx.content_rect();
        let edge = 4.0;
        let corner = 8.0;
        let areas = [
            (
                egui::Rect::from_min_max(r.min, egui::pos2(r.left() + corner, r.top() + corner)),
                egui::ResizeDirection::NorthWest,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                egui::Rect::from_min_max(
                    egui::pos2(r.right() - corner, r.top()),
                    egui::pos2(r.right(), r.top() + corner),
                ),
                egui::ResizeDirection::NorthEast,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                egui::Rect::from_min_max(
                    egui::pos2(r.left(), r.bottom() - corner),
                    egui::pos2(r.left() + corner, r.bottom()),
                ),
                egui::ResizeDirection::SouthWest,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                egui::Rect::from_min_max(r.max - Vec2::splat(corner), r.max),
                egui::ResizeDirection::SouthEast,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                egui::Rect::from_min_max(
                    egui::pos2(r.left() + corner, r.top()),
                    egui::pos2(r.right() - corner, r.top() + edge),
                ),
                egui::ResizeDirection::North,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                egui::Rect::from_min_max(
                    egui::pos2(r.left() + corner, r.bottom() - edge),
                    egui::pos2(r.right() - corner, r.bottom()),
                ),
                egui::ResizeDirection::South,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                egui::Rect::from_min_max(
                    egui::pos2(r.left(), r.top() + corner),
                    egui::pos2(r.left() + edge, r.bottom() - corner),
                ),
                egui::ResizeDirection::West,
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                egui::Rect::from_min_max(
                    egui::pos2(r.right() - edge, r.top() + corner),
                    egui::pos2(r.right(), r.bottom() - corner),
                ),
                egui::ResizeDirection::East,
                egui::CursorIcon::ResizeHorizontal,
            ),
        ];
        for (i, (rect, direction, cursor)) in areas.into_iter().enumerate() {
            let response = ui
                .interact(
                    rect,
                    ui.scope_id().with(("window_resize", i)),
                    egui::Sense::drag(),
                )
                .on_hover_cursor(cursor);
            if response.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
        }
    }
}

fn tool_label<'a>(name: &'a str, description: &'a str) -> (&'a str, &'a str, Glyph) {
    match name {
        "read_file" => ("Read File", "View file contents", Glyph::File),
        "apply_anchored" => ("Edit File", "Change existing lines", Glyph::Edit),
        "search_files" => ("Search Files", "Find text in workspace", Glyph::Search),
        "run_command" => ("Run Command", "Execute a command", Glyph::Terminal),
        "list_files" => ("List Files", "Explore workspace entries", Glyph::Folder),
        "write_file" => ("Write File", "Create a file", Glyph::Edit),
        "live_edit" => ("Live Edit", "Preview changes for review", Glyph::Layers),
        "chat_history" => ("Chat History", "Read saved conversations", Glyph::History),
        "web_search" => ("Web Search", "Find public web pages", Glyph::Search),
        "web_open" => ("Open Web Page", "Read a public page", Glyph::File),
        "web_find" => ("Find in Page", "Search an open page", Glyph::Search),
        "search_repositories" => (
            "Search Repositories",
            "Find public repositories",
            Glyph::Search,
        ),
        "discover_tools" => ("Discover Tools", "Find installed programs", Glyph::Tools),
        "read_command_output" => (
            "Read Command Output",
            "Inspect retained output",
            Glyph::Terminal,
        ),
        "screenshot" => ("Screenshot", "Review rendered pages", Glyph::Layers),
        "computer" => ("Computer Use", "Control the desktop", Glyph::Tools),
        "current_time" => ("Current Time", "Read the current time", Glyph::History),
        "calculator" => ("Calculator", "Evaluate expressions", Glyph::Tools),
        "environment_info" => ("Environment Info", "Inspect host tools", Glyph::Cube),
        "discover_releases" => ("Discover Releases", "List public releases", Glyph::Search),
        "register_tool_path" => (
            "Register Tool Path",
            "Register a tool directory",
            Glyph::Folder,
        ),
        _ => (
            name,
            description.split('.').next().unwrap_or(description),
            Glyph::Tools,
        ),
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    use crate::ui::ui_test_support::{frame, pointer_button};

    fn agent_tools_layout_fixture(
        ui: &mut egui::Ui,
        open: bool,
    ) -> (egui::Rect, egui::Rect, Option<egui::Rect>) {
        let bounds = ui.available_rect_before_wrap();
        let spacer = agent_tools_top_spacer(bounds.height(), ui.spacing().item_spacing.y, open);
        if spacer > 0.0 {
            ui.add_space(spacer);
        }
        let (header, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), AGENT_TOOLS_HEADER_HEIGHT),
            egui::Sense::hover(),
        );
        let body = if open {
            let height = ui.available_height().max(1.0);
            Some(
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.allocate_space(Vec2::new(ui.available_width(), height * 2.0));
                    })
                    .response
                    .rect,
            )
        } else {
            None
        };
        (bounds, header, body)
    }

    fn title_bar_fixture(ui: &mut egui::Ui) -> (egui::Response, egui::Response) {
        egui::Panel::top("test_title_bar")
            .resizable(false)
            .frame(chrome())
            .show(ui, |ui| {
                let title = title_bar_interaction(ui);
                let button = ui.horizontal(|ui| {
                    ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                    ui.add(egui::Label::new("Agenthera").selectable(false));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.button("Settings")).inner
                }).inner;
                (title, button)
            }).inner
    }

    #[test]
    fn expanded_agent_tools_body_fills_remaining_section_height() {
        let ctx = egui::Context::default();
        let (bounds, header, body) = frame(&ctx, vec![], |ui| agent_tools_layout_fixture(ui, true));
        let body = body.expect("expanded Agent Tools should allocate a body");
        assert!((header.top() - bounds.top()).abs() < 1.0);
        assert!(body.top() >= header.bottom());
        assert!(
            (body.bottom() - bounds.bottom()).abs() < 2.0,
            "expanded body should reach the bottom of its section: body={body:?}, bounds={bounds:?}"
        );
    }

    #[test]
    fn collapsed_agent_tools_header_sits_at_section_bottom() {
        let ctx = egui::Context::default();
        let (bounds, header, body) =
            frame(&ctx, vec![], |ui| agent_tools_layout_fixture(ui, false));
        assert!(
            body.is_none(),
            "collapsed Agent Tools should not retain a body"
        );
        assert!(
            (header.bottom() - bounds.bottom()).abs() < 1.0,
            "collapsed header should sit at the bottom of its section: header={header:?}, bounds={bounds:?}"
        );
    }

    #[test]
    fn agent_tools_header_hit_region_tracks_open_and_closed_position() {
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(280.0, 320.0));
        let expanded = agent_tools_header_rect(bounds, true);
        let collapsed = agent_tools_header_rect(bounds, false);
        assert!((expanded.top() - bounds.top()).abs() < f32::EPSILON);
        assert!((collapsed.bottom() - bounds.bottom()).abs() < f32::EPSILON);
        assert_eq!(expanded.height(), AGENT_TOOLS_HEADER_HEIGHT);
        assert_eq!(collapsed.height(), AGENT_TOOLS_HEADER_HEIGHT);
    }

    #[test]
    fn title_bar_drags_across_its_width_including_buttons() {
        let ctx = egui::Context::default();
        let (title, button) = frame(&ctx, vec![], title_bar_fixture);
        let points = [
            egui::pos2(title.rect.left() + 3.0, title.rect.center().y),
            egui::pos2(title.rect.left() + 75.0, title.rect.center().y),
            title.rect.center(),
            button.rect.center(),
            egui::pos2(title.rect.right() - 3.0, title.rect.center().y),
        ];
        for point in points {
            frame(&ctx, pointer_button(point, true), title_bar_fixture);
            let moved = point + egui::vec2(if point.x > 200.0 { -30.0 } else { 30.0 }, 0.0);
            let (title, button) = frame(&ctx, vec![egui::Event::PointerMoved(moved)], title_bar_fixture);
            assert!(title.drag_started(), "Drag did not start at {point:?}");
            assert!(!button.clicked());
            frame(&ctx, pointer_button(moved, false), title_bar_fixture);
        }
    }

    #[test]
    fn title_bar_double_click_preserves_button_clicks() {
        for click_button in [false, true] {
            let ctx = egui::Context::default();
            let (title, button) = frame(&ctx, vec![], title_bar_fixture);
            let point = if click_button { button.rect.center() } else { title.rect.center() };
            for index in 0..2 {
                frame(&ctx, pointer_button(point, true), title_bar_fixture);
                let (title, button) = frame(&ctx, pointer_button(point, false), title_bar_fixture);
                if index == 1 {
                    assert_eq!(title.double_clicked(), !click_button);
                    assert_eq!(button.double_clicked(), click_button);
                } else {
                    assert!(!title.double_clicked() && !button.double_clicked());
                }
            }
        }
    }

    #[test]
    fn navigation_text_accepts_clicks() {
        let ctx = egui::Context::default();
        ctx.set_fonts(app_fonts());
        let draw = |ui: &mut egui::Ui| {
            ui.set_width(88.0);
            nav_item(ui, Glyph::Code, "Workspace", false)
        };
        let rect = frame(&ctx, vec![], draw).rect;
        let text = egui::pos2(rect.center().x, rect.bottom() - 12.0);
        assert!(!frame(&ctx, pointer_button(text, true), draw).clicked());
        assert!(frame(&ctx, pointer_button(text, false), draw).clicked());
    }

    #[test]
    fn compact_tool_tile_accepts_clicks() {
        let ctx = egui::Context::default();
        ctx.set_fonts(app_fonts());
        let draw = |ui: &mut egui::Ui| {
            ui.set_width(260.0);
            tool_row(ui, "Read File", Glyph::File, true)
        };
        let rect = frame(&ctx, vec![], draw).rect;
        let center = rect.center();
        assert!(!frame(&ctx, pointer_button(center, true), draw).clicked());
        assert!(frame(&ctx, pointer_button(center, false), draw).clicked());
    }
}
