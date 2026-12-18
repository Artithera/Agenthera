// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Lazy workspace explorer. Never follows directory symlinks or junctions.
use eframe::egui;
use notify::{event::ModifyKind, Config, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use std::{collections::{HashMap, HashSet}, fs, path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}};

#[derive(Clone)]
struct Entry { path: PathBuf, name: String, directory: bool, link: bool }

#[derive(Default)]
pub struct WorkspaceTree {
    root: Option<PathBuf>,
    error: Option<String>,
    children: HashMap<PathBuf, Result<Arc<Vec<Entry>>, String>>,
    expand: HashSet<PathBuf>,
    watcher: Option<RecommendedWatcher>,
    changes: Option<mpsc::Receiver<notify::Result<notify::Event>>>,
    overflow: Arc<AtomicBool>,
    watch_error: Option<String>,
    semantic_selection: Option<(PathBuf, bool)>,
    expanded: HashSet<PathBuf>,
}

fn entries(path: &Path) -> Result<Arc<Vec<Entry>>, String> {
    let mut result = Vec::new();
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let link = ty.is_symlink();
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            link || fs::symlink_metadata(entry.path()).map(|m| m.file_attributes() & 0x400 != 0).unwrap_or(true)
        };
        result.push(Entry { path: entry.path(), name: entry.file_name().to_string_lossy().into_owned(),
            directory: ty.is_dir() && !link, link });
    }
    result.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase(), entry.name.clone()));
    Ok(Arc::new(result))
}

impl WorkspaceTree {
    pub fn refresh(&mut self, path: &Path) {
        self.children.clear();
        self.error = None;
        let next = match path.canonicalize() {
            Ok(root) if root.is_dir() => Some(root),
            Ok(_) => { self.error = Some("Workspace is not a directory.".into()); None }
            Err(e) => { self.error = Some(format!("Cannot open workspace: {e}")); None }
        };
        if self.root == next && self.watcher.is_some() { return; }
        self.watcher = None;
        self.changes = None;
        self.expand.clear();
        self.expanded.clear();
        self.semantic_selection = None;
        self.watch_error = None;
        self.root = next;
        let Some(root) = &self.root else { return; };
        let (tx, rx) = mpsc::sync_channel(2048);
        let overflow = Arc::new(AtomicBool::new(false));
        self.overflow = overflow.clone();
        let config = Config::default().with_follow_symlinks(false).with_event_kinds(EventKindMask::CORE);
        let watcher = RecommendedWatcher::new(move |event: notify::Result<notify::Event>| {
            // Content edits do not affect directory membership.
            if event.as_ref().is_ok_and(|e| !matches!(e.kind,
                EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) |
                EventKind::Any | EventKind::Other) && !e.need_rescan()) { return; }
            if let Err(mpsc::TrySendError::Full(_)) = tx.try_send(event) {
                overflow.store(true, Ordering::Relaxed);
            }
        }, config).and_then(|mut watcher| { watcher.watch(root, RecursiveMode::Recursive)?; Ok(watcher) });
        match watcher {
            Ok(watcher) => { self.watcher = Some(watcher); self.changes = Some(rx); }
            Err(e) => { self.watch_error = Some(format!("Live watch unavailable: {e}. Tool completion and manual refresh remain available.")); }
        }
    }

    fn expand_created(&mut self, root: &Path, path: &Path) {
        let Ok(actual) = path.canonicalize() else { return; };
        if !actual.starts_with(root) || actual != path { return; }
        let Ok(relative) = actual.strip_prefix(root) else { return; };
        // Keep build and dependency caches visible but avoid opening thousands of
        // generated paths automatically during a compilation or installation.
        if relative.components().any(|c| matches!(c.as_os_str().to_str(),
            Some("target" | "node_modules" | ".git" | ".venv" | "__pycache__"))) { return; }
        let first = if actual.is_dir() { Some(actual.as_path()) } else { actual.parent() };
        if let Some(first) = first {
            for ancestor in first.ancestors().take_while(|p| p.starts_with(root)) {
                self.expand.insert(ancestor.to_path_buf());
            }
        }
    }

    pub fn tool_changed(&mut self, path: Option<&Path>) {
        let Some(root) = self.root.clone() else { return; };
        if let Some(path) = path.filter(|p| p.starts_with(&root)) {
            for ancestor in path.ancestors().skip(1).take_while(|p| p.starts_with(&root)) {
                self.children.remove(ancestor);
            }
            self.expand_created(&root, path);
        } else if self.watcher.is_none() || self.watch_error.is_some() {
            self.children.clear();
        }
    }

    pub fn poll(&mut self) {
        let Some(root) = self.root.clone() else { return; };
        let events: Vec<_> = self.changes.as_ref().map(|rx| rx.try_iter().take(256).collect()).unwrap_or_default();
        if self.overflow.swap(false, Ordering::Relaxed) { self.children.clear(); }
        for event in events {
            let event = match event {
                Ok(event) => event,
                Err(e) => { self.watch_error = Some(format!("Filesystem notification error: {e}")); self.children.clear(); continue; }
            };
            if event.need_rescan() { self.children.clear(); }
            let reveal = matches!(event.kind, EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_)) | EventKind::Any);
            for path in event.paths {
                if !path.starts_with(&root) { continue; }
                if let Some(parent) = path.parent() { self.children.remove(parent); }
                self.children.retain(|cached, _| !cached.starts_with(&path));
                if reveal { self.expand_created(&root, &path); }
            }
        }
    }

    pub fn take_semantic_selection(&mut self) -> Option<(PathBuf, bool)> { self.semantic_selection.take() }

    pub fn reveal(&mut self, path: &Path) {
        if let Some(root) = self.root.clone() {
            if let Ok(path) = path.canonicalize() { self.expand_created(&root, &path); }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, selected: Option<&Path>) -> Option<PathBuf> {
        let Some(root) = self.root.clone() else {
            ui.label(self.error.as_deref().unwrap_or("No workspace selected."));
            return None;
        };
        self.expand.remove(&root);
        if let Some(error) = &self.watch_error { ui.weak(error); }
        let mut opened = None;
        self.ide_children(ui, &root, &root, selected, &mut opened);
        opened
    }

    fn ide_children(&mut self, ui: &mut egui::Ui, root: &Path, path: &Path, selected: Option<&Path>, opened: &mut Option<PathBuf>) {
        use crate::ui::ide::{icon, Glyph};
        let children = self.children.entry(path.to_path_buf()).or_insert_with(|| {
            match path.canonicalize() {
                Ok(actual) if actual == path && actual.starts_with(root) => entries(path),
                _ => Err("Directory moved or is unavailable. Refresh to retry.".into()),
            }
        }).clone();
        let children = match children {
            Ok(children) => children,
            Err(error) => { ui.weak(error); return; }
        };
        for entry in children.iter() {
            if self.expand.remove(&entry.path) && entry.directory { self.expanded.insert(entry.path.clone()); }
            let expanded = self.expanded.contains(&entry.path);
            let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
            let (rect, response) = ui.allocate_exact_size(egui::Vec2::new(ui.available_width(), 26.0), egui::Sense::click());
            let is_selected = selected == Some(entry.path.as_path());
            if is_selected || response.hovered() {
                ui.painter().rect_filled(rect, 4, if is_selected { egui::Color32::from_rgb(47, 36, 78) } else { crate::ui::CARD });
            }
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)));
            row.spacing_mut().item_spacing.x = 5.0;
            if entry.directory {
                let (arrow, _) = row.allocate_exact_size(egui::Vec2::splat(13.0), egui::Sense::hover());
                let c = arrow.center();
                let d = if expanded { egui::vec2(0.0, 2.5) } else { egui::vec2(2.5, 0.0) };
                let a = if expanded { egui::vec2(4.0, -2.0) } else { egui::vec2(-2.0, 4.0) };
                row.painter().line_segment([c - d - a, c + d], egui::Stroke::new(1.5, crate::ui::MUTED));
                row.painter().line_segment([c + d, c - d + a], egui::Stroke::new(1.5, crate::ui::MUTED));
            } else { row.add_space(18.0); }
            let glyph = if entry.directory { Glyph::Folder } else if entry.name.ends_with(".rs") { Glyph::Rust } else { Glyph::File };
            let color = if entry.directory { egui::Color32::from_rgb(155, 164, 186) }
                else if entry.name.ends_with(".rs") { egui::Color32::from_rgb(248, 145, 86) } else { crate::ui::MUTED };
            icon(&mut row, glyph, 17.0, color);
            row.add(egui::Label::new(if entry.link { format!("{} [link]", entry.name) } else { entry.name.clone() }).truncate().selectable(false));
            let response = response.on_hover_text(relative.display().to_string());
            if response.clicked() {
                if entry.directory {
                    if expanded { self.expanded.remove(&entry.path); } else { self.expanded.insert(entry.path.clone()); }
                } else if !entry.link { *opened = Some(entry.path.clone()); }
            }
            response.context_menu(|ui| {
                if !entry.link && ui.button("Semantic rules…").clicked() {
                    self.semantic_selection = Some((relative.to_path_buf(), entry.directory)); ui.close();
                }
                if ui.button("Copy relative path").clicked() {
                    ui.ctx().copy_text(relative.to_string_lossy().into_owned()); ui.close();
                }
                if ui.button("Copy absolute path").clicked() {
                    ui.ctx().copy_text(entry.path.to_string_lossy().into_owned()); ui.close();
                }
            });
            if entry.directory && self.expanded.contains(&entry.path) {
                ui.indent(&entry.path, |ui| self.ide_children(ui, root, &entry.path, selected, opened));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ui_test_support::{frame, pointer_button};

    #[test]
    fn file_and_folder_names_accept_clicks() {
        for directory in [false, true] {
            let root = PathBuf::from("workspace");
            let path = root.join(if directory { "example folder" } else { "example.rs" });
            let mut tree = WorkspaceTree::default();
            tree.children.insert(root.clone(), Ok(Arc::new(vec![Entry {
                path: path.clone(),
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                directory,
                link: false,
            }])));
            tree.children.insert(path.clone(), Ok(Arc::new(vec![])));
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::ui::app_fonts());
            let mut draw = |ui: &mut egui::Ui| {
                ui.set_width(260.0);
                let origin = ui.min_rect().min;
                let mut opened = None;
                tree.ide_children(ui, &root, &root, None, &mut opened);
                (origin, opened)
            };
            let (origin, _) = frame(&ctx, vec![], &mut draw);
            let text = origin + egui::vec2(75.0, 13.0);
            frame(&ctx, pointer_button(text, true), &mut draw);
            let (_, opened) = frame(&ctx, pointer_button(text, false), &mut draw);
            if directory {
                assert!(tree.expanded.contains(&path));
            } else {
                assert_eq!(opened.as_ref(), Some(&path));
            }
        }
    }
    #[test]
    fn reveals_file_ancestors() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
        let mut tree = WorkspaceTree::default();
        tree.expand_created(&root, &root.join("src/main.rs"));
        assert!(tree.expand.contains(&root));
        assert!(tree.expand.contains(&root.join("src")));
        assert!(!tree.expand.contains(&root.join("src/main.rs")));
    }

    #[test]
    fn workspace_entries_include_nested_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let list = entries(root).unwrap();
        assert!(list.iter().any(|e| e.name == "src" && e.directory));
        assert!(list.iter().any(|e| e.name == "Cargo.toml" && !e.directory));
        assert!(entries(&root.join("src")).unwrap().iter().any(|e| e.name == "main.rs"));
    }
}
