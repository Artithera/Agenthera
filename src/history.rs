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
        let lock = fs::OpenOptions::new().read(true).write(true).create(true).open(lock_path).map_err(|e| e.to_string())?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| "Another Agenthera instance owns conversation storage.")?;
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
    pub fn open() -> Result<(Self, Vec<Session>, Option<String>), String> {
        let path = runtime::preferences_path().parent().ok_or("Invalid application data directory.")?.join("conversations");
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
