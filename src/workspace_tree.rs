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

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.root.clone() else {
            ui.label(self.error.as_deref().unwrap_or("No workspace selected."));
            return;
        };
        if let Some(error) = &self.watch_error { ui.weak(error); }
        let label = root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        self.directory(ui, &root, &root, &label, true);
    }

    fn directory(&mut self, ui: &mut egui::Ui, root: &Path, path: &Path, label: &str, open: bool) {
        let reveal = self.expand.remove(path);
        let response = egui::CollapsingHeader::new(label).id_salt(path).default_open(open).open(reveal.then_some(true)).show(ui, |ui| {
            // Load only expanded directories. Canonical validation prevents traversal
            // of a path that has been replaced by an external symlink since refresh.
            let children = self.children.entry(path.to_path_buf()).or_insert_with(|| {
                match path.canonicalize() {
                    Ok(actual) if actual == path && actual.starts_with(root) => entries(path),
                    _ => Err("Directory moved or resolves outside the workspace. Refresh to retry.".into()),
                }
            }).clone();
            match children {
                Ok(children) if children.is_empty() => { ui.weak("Empty folder"); }
                Ok(children) => {
                    for entry in children.iter() {
                        if entry.directory {
                            self.directory(ui, root, &entry.path, &entry.name, false);
                        } else {
                            let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
                            let label = if entry.link { format!("{} [link]", entry.name) } else { entry.name.clone() };
                            let response = ui.label(label).on_hover_text(relative.display().to_string());
                            response.context_menu(|ui| {
                                if !entry.link && ui.button("Semantic rules…").clicked() {
                                    self.semantic_selection = Some((relative.to_path_buf(), false)); ui.close();
                                }
                                if ui.button("Copy relative path").clicked() {
                                    ui.ctx().copy_text(relative.to_string_lossy().into_owned()); ui.close();
                                }
                                if ui.button("Copy absolute path").clicked() {
                                    ui.ctx().copy_text(entry.path.to_string_lossy().into_owned()); ui.close();
                                }
                            });
                        }
                    }
                }
                Err(e) => { ui.weak(e); }
            }
        });
        response.header_response.context_menu(|ui| {
            if ui.button("Semantic rules…").clicked() {
                let relative = path.strip_prefix(root).unwrap_or(path);
                self.semantic_selection = Some((if relative.as_os_str().is_empty() { PathBuf::from(".") } else { relative.to_path_buf() }, true));
                ui.close();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
