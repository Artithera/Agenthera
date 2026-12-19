// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Persistent conversation history. Each conversation is independently
//! replaceable; the manifest commits ordering, selection and deletion.
use crate::{agent, runtime, ui::Session};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet, fs, io::BufReader, path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, mpsc},
    thread, time::{SystemTime, UNIX_EPOCH},
};

const VERSION: u32 = 1;
pub(crate) fn timestamp() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().min(u64::MAX as u128) as u64
}
pub(crate) fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        bytes[..8].copy_from_slice(&timestamp().to_le_bytes());
        bytes[8..12].copy_from_slice(&std::process::id().to_le_bytes());
        bytes[12..].copy_from_slice(&(NEXT.fetch_add(1, Ordering::Relaxed) as u32).to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn is_redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { metadata.file_type().is_symlink() }
}
fn regular_or_missing(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !is_redirected(&m) => Ok(true),
        Ok(_) => Err(format!("Invalid conversation storage path: {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    if !regular_or_missing(path)? { return Err(format!("Missing history file: {}", path.display())); }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    serde_json::from_reader(BufReader::new(file)).map_err(|e| format!("{}: {e}", path.display()))
}
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    regular_or_missing(path)?;
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    agent::write_private(path, &bytes)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Index { version: u32, ids: Vec<String>, selected: Option<String> }
impl Default for Index {
    fn default() -> Self { Self { version: VERSION, ids: Vec::new(), selected: None } }
}
impl Index {
    fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        if self.version != VERSION || self.ids.iter().any(|id| !valid_id(id) || !seen.insert(id)) ||
            self.selected.as_ref().is_some_and(|id| !seen.contains(id)) {
            return Err("Invalid conversation index or unsupported history version.".into());
        }
        Ok(())
    }
}

// Conversations live in independent application-private project directories.
// The canonical workspace path is hashed, never used as a storage path.
pub(crate) fn workspace_path(value: &str) -> Result<String, String> {
    if value.trim().is_empty() { return Err("Choose a workspace directory.".into()); }
    let path = Path::new(value).canonicalize().map_err(|e| format!("Cannot open workspace: {e}"))?;
    if !path.is_dir() || path.to_str().is_none() { return Err("Choose a directory with a valid UTF-8 path.".into()); }
    Ok(agent::display_path(&path))
}

fn verified_project_dir(root: &Path, id: &str, workspace: &str) -> Result<PathBuf, String> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("Invalid project ID.".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    directory(&root)?;
    let candidate = root.join(id);
    directory(&candidate)?;
    let dir = candidate.canonicalize().map_err(|e| e.to_string())?;
    if dir.parent() != Some(root.as_path()) || dir.file_name().and_then(|n| n.to_str()) != Some(id) {
        return Err("Project history path escaped its storage directory.".into());
    }
    let stored: String = read_json(&dir.join("workspace.json"))?;
    if stored != workspace || project_id(&stored) != id {
        return Err("Project identity mismatch; refusing to remove unrelated history.".into());
    }
    Ok(dir)
}

fn remove_project_history(root: &Path, workspace: &str) -> Result<(), String> {
    let workspace = workspace_path(workspace)?;
    let dir = verified_project_dir(root, &project_id(&workspace), &workspace)?;
    fs::remove_dir_all(dir).map_err(|e| format!("Cannot remove project chat history: {e}"))
}

pub(crate) fn validate_workspace_metadata(workspace: &str) -> Result<(), String> {
    let workspace = workspace_path(workspace)?;
    let path = Path::new(&workspace).join(".agenthera");
    match fs::symlink_metadata(&path) {
        Ok(meta) if is_redirected(&meta) => Err("Refusing to wipe redirected .agenthera metadata.".into()),
        Ok(meta) if meta.is_dir() || meta.is_file() => Ok(()),
        Ok(_) => Err("The workspace .agenthera entry is not a regular file or directory.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot inspect workspace metadata: {e}")),
    }
}

pub(crate) fn wipe_workspace_metadata(workspace: &str) -> Result<(), String> {
    let workspace = workspace_path(workspace)?;
    validate_workspace_metadata(&workspace)?;
    let path = Path::new(&workspace).join(".agenthera");
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
        Ok(meta) if meta.is_file() => fs::remove_file(&path),
        Ok(_) => return Err("The workspace .agenthera entry changed during cleanup.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Cannot inspect workspace metadata: {e}")),
    }.map_err(|e| format!("Cannot remove workspace .agenthera metadata: {e}"))
}
pub(crate) fn project_id(workspace: &str) -> String {
    blake3::hash(workspace.as_bytes()).to_hex().to_string()
}
fn data_dir() -> Result<PathBuf, String> {
    Ok(runtime::preferences_path().parent().ok_or("Invalid application data directory.")?.to_path_buf())
}
fn directory(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir() || is_redirected(&meta) { return Err("Invalid or redirected project storage.".into()); }
    Ok(())
}
fn projects_root() -> Result<PathBuf, String> {
    let path = data_dir()?.join("projects");
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    directory(&path)?;
    Ok(path)
}
fn project_by_id(id: &str) -> Result<(PathBuf, String), String> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("Invalid project ID. Use list_projects.".into());
    }
    let dir = projects_root()?.join(id);
    directory(&dir)?;
    let workspace: String = read_json(&dir.join("workspace.json"))?;
    if project_id(&workspace) != id { return Err("Project identity mismatch.".into()); }
    Ok((dir, workspace))
}
pub(crate) fn projects() -> Result<Vec<(String, String)>, String> {
    let mut result = Vec::new();
    for entry in fs::read_dir(projects_root()?).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if let Some(id) = entry.file_name().to_str() {
            if let Ok((_, workspace)) = project_by_id(id) { result.push((id.to_owned(), workspace)); }
        }
    }
    result.sort_by(|a,b| a.1.cmp(&b.1));
    Ok(result)
}
// The old store did not record a workspace per conversation. Move it intact
// into the previously configured project's directory, without deleting files.
pub(crate) fn migrate_legacy(workspace: &str) -> Result<(), String> {
    let old = data_dir()?.join("conversations");
    match fs::symlink_metadata(&old) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
        Ok(_) => directory(&old)?,
    }
    let (store, _) = Store::open(&old)?;
    let marker = old.join("workspace.json");
    let owner: String = if regular_or_missing(&marker)? { read_json(&marker)? } else {
        write_json(&marker, &workspace)?;
        workspace.to_owned()
    };
    let target = projects_root()?.join(project_id(&owner));
    if target.exists() { return Err("Legacy history and destination both exist; neither was overwritten.".into()); }
    drop(store);
    fs::rename(&old, &target).map_err(|e| format!("Cannot migrate legacy history: {e}"))
}

pub(crate) fn chat_tool(workspace: &str, active: Option<&str>, args: &serde_json::Value, capacity: u32) -> Result<String, String> {
    use serde_json::json;
    let action = args["action"].as_str().ok_or("Specify list_projects, list or read.")?;
    let start = args["offset"].as_u64().unwrap_or(0).min(usize::MAX as u64) as usize;
    let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 25) as usize;
    let budget = (capacity as usize / 2).clamp(512, 8192);
    if action == "list_projects" {
        let projects = projects()?;
        let entries: Vec<_> = projects.iter().skip(start).take(limit).map(|(id, path)| json!({"project_id":id,"workspace":path})).collect();
        return Ok(json!({"projects":entries,"next_offset":(start.saturating_add(entries.len()) < projects.len()).then(|| start+entries.len())}).to_string());
    }
    let default_id = project_id(workspace);
    let id = args["project_id"].as_str().unwrap_or(&default_id);
    let (dir, _) = project_by_id(id)?;
    let path = dir.join("index.json");
    let index: Index = if regular_or_missing(&path)? { read_json(&path)? } else { Index::default() };
    index.validate()?;
    if action == "list" {
        let ids: Vec<_> = index.ids.iter().rev().filter(|id| active != Some(id.as_str())).collect();
        let mut entries = Vec::new();
        for id in ids.iter().skip(start).take(limit) {
            let chat: Session = read_json(&dir.join(format!("{id}.json")))?;
            if chat.id != **id { return Err("Conversation ID mismatch.".into()); }
            let summary = chat.history_summary();
            if !entries.is_empty() && serde_json::to_string(&entries).map_err(|e| e.to_string())?.len()+summary.to_string().len() > budget { break; }
            entries.push(summary);
        }
        return Ok(json!({"chats":entries,"next_offset":(start.saturating_add(entries.len()) < ids.len()).then(|| start+entries.len())}).to_string());
    }
    if action != "read" { return Err("Unknown chat history action.".into()); }
    let chat_id = args["chat_id"].as_str().ok_or("Specify a chat_id returned by list.")?;
    if !valid_id(chat_id) || !index.ids.iter().any(|id| id == chat_id) || active == Some(chat_id) {
        return Err("Choose another existing chat ID from this project's list.".into());
    }
    let chat: Session = read_json(&dir.join(format!("{chat_id}.json")))?;
    if chat.id != chat_id { return Err("Conversation ID mismatch.".into()); }
    Ok(chat.history_page(start, limit, budget).to_string())
}

pub(crate) struct Batch {
    pub ids: Vec<String>, pub selected: String, pub chats: Vec<Session>,
}
struct Store {
    dir: PathBuf, index: Index, stale: HashSet<String>, _lock: fs::File,
}
impl Store {
    fn open(path: &Path) -> Result<(Self, Vec<Session>), String> {
        fs::create_dir_all(path).map_err(|e| e.to_string())?;
        let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if is_redirected(&metadata) || !metadata.is_dir() { return Err("Conversation storage is redirected or invalid.".into()); }
        let dir = path.canonicalize().map_err(|e| e.to_string())?;
        let lock_path = dir.join("history.lock");
        regular_or_missing(&lock_path)?;
        let lock = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| "Another Agenthera instance owns conversation storage.")?;
        let index_path = dir.join("index.json");
        let index: Index = if regular_or_missing(&index_path)? { read_json(&index_path)? } else { Index::default() };
        index.validate()?;
        let mut chats = Vec::with_capacity(index.ids.len());
        for id in &index.ids {
            let chat: Session = read_json(&dir.join(format!("{id}.json")))?;
            if chat.id != *id { return Err(format!("Conversation ID mismatch: {id}")); }
            chats.push(chat);
        }
        Ok((Self { dir, index, stale: HashSet::new(), _lock: lock }, chats))
    }
    fn save(&mut self, batch: Batch) -> Result<(), String> {
        if self.dir.canonicalize().ok().as_deref() != Some(self.dir.as_path()) { return Err("Conversation storage moved.".into()); }
        let next = Index { version: VERSION, ids: batch.ids, selected: Some(batch.selected) };
        next.validate()?;
        let live: HashSet<&str> = next.ids.iter().map(String::as_str).collect();
        // Stage conversation contents first, then commit the index. No index
        // ever points at a newly created conversation that has not been saved.
        for chat in batch.chats {
            if !live.contains(chat.id.as_str()) { return Err("Conversation missing from save index.".into()); }
            write_json(&self.dir.join(format!("{}.json", chat.id)), &chat)?;
        }
        for id in &next.ids {
            if !regular_or_missing(&self.dir.join(format!("{id}.json")))? { return Err(format!("Missing conversation snapshot: {id}")); }
        }
        if self.index != next || !self.dir.join("index.json").exists() {
            write_json(&self.dir.join("index.json"), &next)?;
        }
        // Remove only files previously referenced by the index, after removal
        // has been committed. Never delete an unknown or redirected file.
        self.stale.extend(self.index.ids.iter().filter(|id| !live.contains(id.as_str())).cloned());
        self.stale.retain(|id| !live.contains(id.as_str()));
        self.index = next;
        let mut errors = Vec::new();
        self.stale.retain(|id| {
            let path = self.dir.join(format!("{id}.json"));
            match regular_or_missing(&path).and_then(|exists| if exists { fs::remove_file(&path).map_err(|e| e.to_string()) } else { Ok(()) }) {
                Ok(()) => false,
                Err(e) => { errors.push(format!("{id}: {e}")); true }
            }
        });
        if errors.is_empty() { Ok(()) } else { Err(format!("Conversation removed from index; file cleanup failed: {}", errors.join("; "))) }
    }
}

pub(crate) struct History {
    tx: mpsc::SyncSender<Batch>, rx: mpsc::Receiver<Result<(), String>>,
    worker: thread::JoinHandle<()>, busy: bool,
}
impl History {
    pub fn open(workspace: &str) -> Result<(Self, Vec<Session>, Option<String>), String> {
        let path = projects_root()?.join(project_id(workspace));
        fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        directory(&path)?;
        let marker = path.join("workspace.json");
        if regular_or_missing(&marker)? {
            let stored: String = read_json(&marker)?;
            if stored != workspace { return Err("Project identity mismatch.".into()); }
        } else { write_json(&marker, &workspace)?; }
        Self::open_at(&path)
    }
    fn open_at(path: &Path) -> Result<(Self, Vec<Session>, Option<String>), String> {
        let (mut store, chats) = Store::open(path)?;
        let selected = store.index.selected.clone();
        let (tx, commands) = mpsc::sync_channel::<Batch>(1);
        let (results, rx) = mpsc::channel();
        let worker = thread::Builder::new().name("agenthera-history".into()).spawn(move || {
            while let Ok(batch) = commands.recv() {
                let result = store.save(batch);
                if results.send(result).is_err() { break; }
            }
        }).map_err(|e| format!("Cannot start conversation storage worker: {e}"))?;
        Ok((Self { tx, rx, worker, busy: false }, chats, selected))
    }
    pub fn busy(&self) -> bool { self.busy }
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        if !self.busy { return None; }
        match self.rx.try_recv() {
            Ok(result) => { self.busy = false; Some(result) }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.busy = false; Some(Err("Conversation storage worker disconnected.".into()))
            }
        }
    }
    pub fn submit(&mut self, batch: Batch) -> Result<(), String> {
        if self.busy { return Err("Previous conversation checkpoint is still saving.".into()); }
        self.tx.try_send(batch).map_err(|e| e.to_string())?;
        self.busy = true; Ok(())
    }

    pub fn close(self, final_batch: Batch) -> Result<(), String> {
        let Self { tx, rx, worker, .. } = self;
        let submitted = tx.send(final_batch).map_err(|_| "Conversation storage worker disconnected.".to_owned());
        drop(tx);
        worker.join().map_err(|_| "Conversation storage worker panicked.".to_owned())?;
        submitted?;
        rx.try_iter().last().ok_or_else(|| "Final conversation checkpoint was not acknowledged.".to_owned())?
    }

    pub fn wipe(self, workspace: &str) -> Result<(), String> {
        if self.busy { return Err("Wait for the current conversation checkpoint before wiping this project.".into()); }
        let workspace = workspace_path(workspace)?;
        let root = projects_root()?.canonicalize().map_err(|e| e.to_string())?;
        let dir = verified_project_dir(&root, &project_id(&workspace), &workspace)?;
        let Self { tx, rx, worker, .. } = self;
        drop(tx);
        worker.join().map_err(|_| "Conversation storage worker panicked while stopping.".to_owned())?;
        drop(rx);
        fs::remove_dir_all(dir).map_err(|e| format!("Cannot remove project chat history: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_rejects_path_traversal_duplicates_and_missing_selection() {
        let id = new_id();
        assert!(Index { version: VERSION, ids: vec![id.clone()], selected: Some(id.clone()) }.validate().is_ok());
        assert!(Index { version: VERSION, ids: vec![id.clone(), id.clone()], selected: Some(id) }.validate().is_err());
        assert!(Index { version: VERSION, ids: vec!["../settings".into()], selected: None }.validate().is_err());
        assert!(Index { version: VERSION, ids: vec![], selected: Some(new_id()) }.validate().is_err());
    }
    #[test]
    fn independent_snapshots_restore_and_delete() {
        let dir = std::env::temp_dir().join(format!("agenthera-history-{}", new_id()));
        let (store, chats, _) = History::open_at(&dir).unwrap();
        assert!(chats.is_empty());
        assert!(History::open_at(&dir).is_err());
        let a = crate::ui::session();
        let b = crate::ui::session();
        let a_id = a.id.clone(); let b_id = b.id.clone();
        store.close(Batch { ids: vec![a_id.clone(), b_id.clone()], selected: b_id.clone(), chats: vec![a, b] }).unwrap();
        let (store, chats, selected) = History::open_at(&dir).unwrap();
        assert_eq!(chats.len(), 2); assert_eq!(selected.as_deref(), Some(b_id.as_str()));
        store.close(Batch { ids: vec![b_id.clone()], selected: b_id.clone(), chats: Vec::new() }).unwrap();
        assert!(!dir.join(format!("{a_id}.json")).exists());
        let (store, chats, selected) = History::open_at(&dir).unwrap();
        assert_eq!(chats.len(), 1); assert_eq!(selected.as_deref(), Some(b_id.as_str()));
        store.close(Batch { ids: vec![b_id.clone()], selected: b_id, chats: Vec::new() }).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn retained_conversations_survive_sidebar_removal_and_restart() {
        let dir = std::env::temp_dir().join(format!("agenthera-archive-{}", new_id()));
        let (store, _, _) = History::open_at(&dir).unwrap();
        let mut archived = crate::ui::session();
        let visible = crate::ui::session();
        let archived_id = archived.id.clone();
        let visible_id = visible.id.clone();
        archived.archived = true;
        store.close(Batch { ids: vec![visible_id.clone(), archived_id.clone()], selected: visible_id.clone(), chats: vec![visible, archived] }).unwrap();
        let (store, chats, selected) = History::open_at(&dir).unwrap();
        let (visible, archived): (Vec<_>,Vec<_>) = chats.into_iter().partition(|chat| !chat.archived);
        assert_eq!(visible.len(), 1);
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].id, archived_id);
        assert_eq!(archived[0].history_summary()["archived"], true);
        assert_eq!(selected.as_deref(), Some(visible_id.as_str()));
        assert!(dir.join(format!("{archived_id}.json")).exists());
        store.close(Batch { ids: vec![visible_id.clone()], selected: visible_id, chats: Vec::new() }).unwrap();
        assert!(!dir.join(format!("{archived_id}.json")).exists());
        fs::remove_dir_all(dir).unwrap();
    }


    #[test]
    fn wipe_removes_only_the_selected_project_history() {
        let root = std::env::temp_dir().join(format!("agenthera-wipe-history-{}", new_id()));
        let projects = root.join("projects");
        let a_workspace = root.join("workspace-a");
        let b_workspace = root.join("workspace-b");
        fs::create_dir_all(&projects).unwrap();
        fs::create_dir_all(&a_workspace).unwrap();
        fs::create_dir_all(&b_workspace).unwrap();
        let a = workspace_path(a_workspace.to_str().unwrap()).unwrap();
        let b = workspace_path(b_workspace.to_str().unwrap()).unwrap();
        let a_dir = projects.join(project_id(&a));
        let b_dir = projects.join(project_id(&b));
        for (dir, workspace) in [(&a_dir, &a), (&b_dir, &b)] {
            fs::create_dir_all(dir).unwrap();
            write_json(&dir.join("workspace.json"), workspace).unwrap();
            fs::write(dir.join("index.json"), b"{}").unwrap();
        }
        remove_project_history(&projects, &a).unwrap();
        assert!(!a_dir.exists());
        assert!(b_dir.join("workspace.json").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_metadata_wipe_preserves_source_files_and_siblings() {
        let root = std::env::temp_dir().join(format!("agenthera-wipe-metadata-{}", new_id()));
        fs::create_dir_all(root.join(".agenthera/nested")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(".agenthera/agent.toml"), "objective = \"private\"").unwrap();
        fs::write(root.join(".agenthera/nested/state.json"), "{}").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("README.md"), "keep").unwrap();
        let workspace = workspace_path(root.to_str().unwrap()).unwrap();
        wipe_workspace_metadata(&workspace).unwrap();
        assert!(!root.join(".agenthera").exists());
        assert_eq!(fs::read_to_string(root.join("src/main.rs")).unwrap(), "fn main() {}");
        assert_eq!(fs::read_to_string(root.join("README.md")).unwrap(), "keep");
        wipe_workspace_metadata(&workspace).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn metadata_wipe_refuses_a_redirected_agenthera_entry() {
        #[cfg(unix)] {
            use std::os::unix::fs::symlink;
            let root = std::env::temp_dir().join(format!("agenthera-wipe-link-{}", new_id()));
            let outside = std::env::temp_dir().join(format!("agenthera-wipe-outside-{}", new_id()));
            fs::create_dir_all(&root).unwrap();
            fs::create_dir_all(&outside).unwrap();
            fs::write(outside.join("keep.txt"), "keep").unwrap();
            symlink(&outside, root.join(".agenthera")).unwrap();
            let workspace = workspace_path(root.to_str().unwrap()).unwrap();
            assert!(wipe_workspace_metadata(&workspace).is_err());
            assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "keep");
            fs::remove_file(root.join(".agenthera")).unwrap();
            fs::remove_dir_all(root).unwrap();
            fs::remove_dir_all(outside).unwrap();
        }
    }

    #[test]
    fn project_identity_and_independent_stores() {
        let root = std::env::temp_dir().join(format!("agenthera-projects-{}", new_id()));
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        let a = workspace_path(root.join("a").to_str().unwrap()).unwrap();
        let alias = workspace_path(root.join("a/../a").to_str().unwrap()).unwrap();
        let b = workspace_path(root.join("b").to_str().unwrap()).unwrap();
        assert_eq!(project_id(&a), project_id(&alias));
        assert_ne!(project_id(&a), project_id(&b));
        let first = root.join(project_id(&a));
        let second = root.join(project_id(&b));
        let (store, _, _) = History::open_at(&first).unwrap();
        let chat = crate::ui::session();
        let id = chat.id.clone();
        store.close(Batch { ids: vec![id.clone()], selected: id.clone(), chats: vec![chat] }).unwrap();
        let (other, chats, _) = History::open_at(&second).unwrap();
        assert!(chats.is_empty());
        let empty = crate::ui::session();
        other.close(Batch { ids: vec![empty.id.clone()], selected: empty.id.clone(), chats: vec![empty] }).unwrap();
        let (store, chats, selected) = History::open_at(&first).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(selected, Some(id.clone()));
        store.close(Batch { ids: vec![id.clone()], selected: id, chats: Vec::new() }).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn corrupt_index_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("agenthera-history-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("index.json");
        fs::write(&path, b"corrupt").unwrap();
        assert!(History::open_at(&dir).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"corrupt");
        fs::remove_dir_all(dir).unwrap();
    }
}
