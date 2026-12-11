// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Lazy workspace explorer. Never follows directory symlinks or junctions.
use eframe::egui;
use std::{collections::HashMap, fs, path::{Path, PathBuf}};

#[derive(Clone)]
struct Entry { path: PathBuf, name: String, directory: bool, link: bool }

#[derive(Default)]
pub struct WorkspaceTree {
    root: Option<PathBuf>,
    error: Option<String>,
    children: HashMap<PathBuf, Result<Vec<Entry>, String>>,
}

fn entries(path: &Path) -> Result<Vec<Entry>, String> {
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
    result.sort_by(|a,b| b.directory.cmp(&a.directory).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.name.cmp(&b.name)));
    Ok(result)
}

impl WorkspaceTree {
    pub fn refresh(&mut self, path: &Path) {
        self.children.clear();
        self.error = None;
        self.root = match path.canonicalize() {
            Ok(root) if root.is_dir() => Some(root),
            Ok(_) => { self.error = Some("Workspace is not a directory.".into()); None }
            Err(e) => { self.error = Some(format!("Cannot open workspace: {e}")); None }
        };
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.root.clone() else {
            ui.label(self.error.as_deref().unwrap_or("No workspace selected."));
            return;
        };
        let label = root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        self.directory(ui, &root, &root, &label, true);
    }

    fn directory(&mut self, ui: &mut egui::Ui, root: &Path, path: &Path, label: &str, open: bool) {
        egui::CollapsingHeader::new(label).id_salt(path).default_open(open).show(ui, |ui| {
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
                    for entry in children {
                        if entry.directory {
                            self.directory(ui, root, &entry.path, &entry.name, false);
                        } else {
                            let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
                            let label = if entry.link { format!("{} [link]", entry.name) } else { entry.name };
                            let response = ui.label(label).on_hover_text(relative.display().to_string());
                            response.context_menu(|ui| {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_entries_include_nested_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let list = entries(root).unwrap();
        assert!(list.iter().any(|e| e.name == "src" && e.directory));
        assert!(list.iter().any(|e| e.name == "Cargo.toml" && !e.directory));
        assert!(entries(&root.join("src")).unwrap().iter().any(|e| e.name == "main.rs"));
    }
}
