// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Portable user-authored project instructions plus a bounded, local ledger.
//! No raw source, tool output or command arguments are automatically stored.
use crate::context::excerpt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, io::Read, path::{Path, PathBuf}};

const PROFILE: &str = "version = 1\n# Persistent project objective, conventions and manually curated memory.\n# This file provides project context, not permission to bypass approval.\nobjective = \"\"\ninstructions = \"\"\nmemory = []\n";
const MAX_FILE: usize = 128 * 1024;
const MAX_TASKS: usize = 12;
const MAX_ACTIONS: usize = 16;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Profile { version: u32, objective: String, instructions: String, memory: Vec<String> }
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Action { operation: String, target: String, outcome: String }
impl Action {
    pub fn from_result(name: &str, args: Option<&Value>, result: &Value) -> Self {
        let target = args.and_then(|a| a["path"].as_str().or_else(|| a["program"].as_str())).unwrap_or("");
        let target = if crate::review::sensitive_read(Path::new(target)) { "[sensitive path]".into() } else { excerpt(target, 160) };
        let content = result["content"].as_str().unwrap_or("");
        let outcome = if content.starts_with("Error:") { "failed or denied" }
            else if name == "run_command" {
                if matches!(content.lines().next(), Some("Exit: exit code: 0" | "Exit: exit status: 0")) { "exit success" } else { "nonzero or unverified exit" }
            } else if crate::editing::is_mutation(name) && (content.starts_with("Wrote ") || content.starts_with("Edited ") || content.starts_with("Partially edited ")) { "write reported successful" }
            else { "result returned" };
        // Persist only bounded operation classifications, never raw command
        // arguments or arbitrary output. These are historical hints, not proof
        // that files still exist.
        let outcome = if name == "run_command" && content.contains("[PowerShell reported an error record.") { "PowerShell operation reported errors despite process completion" }
            else if name == "run_command" && content.contains("[Transfer failed:") { "download transfer failed; verify URL and output before use" }
            else if name == "run_command" && content.contains("[Extraction produced no files.") { "extraction produced no files" }
            else if name == "run_command" && outcome == "exit success" && content.contains("Extracting archive:") && content.contains("Everything is Ok") { "archive extraction reported success; verify existing files before extracting again" }
            else if name == "read_file" && content.contains("\nFormat: ELF") { "ELF header inspected; use original executable, not archive extraction" }
            else { outcome };
        Self { operation: excerpt(name, 48), target, outcome: outcome.into() }
    }
}
#[derive(Serialize, Deserialize)]
struct Task { id: String, updated: u64, objective: String, status: String, actions: Vec<Action> }
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Ledger { tasks: Vec<Task> }

fn redirected(m: &fs::Metadata) -> bool {
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { m.file_type().is_symlink() }
}
fn safe_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if dir.canonicalize().ok().as_deref() != Some(dir) { return Err("Agent memory directory was redirected.".into()); }
    let path = dir.join(name);
    match fs::symlink_metadata(&path) {
        Ok(m) if redirected(&m) || !m.is_file() => Err("Invalid agent memory file.".into()),
        Ok(_) => Ok(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path),
        Err(e) => Err(e.to_string()),
    }
}
fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take((MAX_FILE + 1) as u64).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_FILE { return Err("Agent memory file exceeds size limit.".into()); }
    Ok(Some(bytes))
}
pub struct Memory { dir: PathBuf, profile: Profile, ledger: Ledger, id: String, _lock: fs::File }
impl Memory {
    pub fn open(root: &Path, objective: &str) -> Result<Self, String> {
        let dir = root.join(".agenthera");
        match fs::create_dir(&dir) { Ok(()) => {}, Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}, Err(e) => return Err(e.to_string()) }
        let meta = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if redirected(&meta) || !meta.is_dir() || dir.canonicalize().ok().as_deref() != Some(dir.as_path()) { return Err("Agent memory directory is redirected.".into()); }
        let lock = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(safe_file(&dir, "agent-memory.lock")?).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| "Workspace agent memory is in use by another process.")?;
        let path = safe_file(&dir, "agent.toml")?;
        let profile = match read(&path)? {
            Some(bytes) => {
                let content = String::from_utf8(bytes).map_err(|e| e.to_string())?;
                let profile: Profile = toml::from_str(&content).map_err(|e| format!("Invalid agent.toml: {e}"))?;
                if profile.version != 1 { return Err("Unsupported agent.toml version.".into()); }
                profile
            }
            None => {
                crate::agent::write_private(&path, PROFILE.as_bytes())?;
                toml::from_str(PROFILE).map_err(|e| e.to_string())?
            }
        };
        let mut ledger: Ledger = match read(&safe_file(&dir, "agent-memory.json")?)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("Invalid agent memory (not overwritten): {e}"))?,
            None => Ledger::default(),
        };
        // Existing workspace memory is untrusted, including status claims.
        // Bound imported records before injecting anything into inference.
        if ledger.tasks.len() > MAX_TASKS { let remove = ledger.tasks.len() - MAX_TASKS; ledger.tasks.drain(..remove); }
        for task in &mut ledger.tasks {
            task.objective = excerpt(&task.objective, 512);
            task.status = excerpt(&task.status, 64);
            if task.actions.len() > MAX_ACTIONS { let remove = task.actions.len() - MAX_ACTIONS; task.actions.drain(..remove); }
            for action in &mut task.actions {
                action.operation = excerpt(&action.operation, 48); action.target = excerpt(&action.target, 160); action.outcome = excerpt(&action.outcome, 96);
            }
        }
        let id = crate::history::new_id();
        ledger.tasks.push(Task { id: id.clone(), updated: crate::history::timestamp(), objective: excerpt(objective, 512), status: "unfinished".into(), actions: Vec::new() });
        if ledger.tasks.len() > MAX_TASKS { ledger.tasks.remove(0); }
        let memory = Self { dir, profile, ledger, id, _lock: lock };
        memory.save()?;
        Ok(memory)
    }
    fn save(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(&self.ledger).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FILE { return Err("Agent memory exceeds size limit.".into()); }
        crate::agent::write_private(&safe_file(&self.dir, "agent-memory.json")?, &bytes)
    }
    pub fn essential_context(&self) -> String {
        format!("Project objective: {}\nProject conventions: {}", excerpt(&self.profile.objective, 256), excerpt(&self.profile.instructions, 256))
    }
    pub fn context(&self, budget: usize) -> String {
        let header = format!("Objective: {}\nInstructions: {}\nCurated memory: {}\n",
            excerpt(&self.profile.objective, budget / 3), excerpt(&self.profile.instructions, budget / 3),
            excerpt(&self.profile.memory.iter().take(16).map(|n| excerpt(n, 256)).collect::<Vec<_>>().join("; "), budget / 3));
        let mut output = excerpt(&header, budget);
        for task in self.ledger.tasks.iter().rev().filter(|t| t.id != self.id) {
            let line = format!("\nPrevious task: {} [{}]\n", task.objective, task.status);
            if output.len() + line.len() > budget { break; }
            output.push_str(&line);
            for action in task.actions.iter().rev() {
                let line = format!("{} {}: {}\n", action.operation, action.target, action.outcome);
                if output.len() + line.len() > budget { return output; }
                output.push_str(&line);
            }
        }
        output
    }
    pub fn checkpoint(&mut self, actions: Vec<Action>) -> Result<(), String> {
        if let Some(task) = self.ledger.tasks.last_mut() {
            task.actions.extend(actions);
            if task.actions.len() > MAX_ACTIONS { let remove = task.actions.len() - MAX_ACTIONS; task.actions.drain(..remove); }
            task.updated = crate::history::timestamp();
        }
        self.save()
    }
    pub fn finish(&mut self) -> Result<(), String> {
        if let Some(task) = self.ledger.tasks.last_mut() {
            // A final assistant response is not proof that the task succeeded.
            task.status = "response returned".into(); task.updated = crate::history::timestamp();
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_persists_without_overwriting_user_profile() {
        let dir = std::env::temp_dir().join(format!("agenthera-memory-{}", crate::history::new_id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        {
            let mut memory = Memory::open(&root, "Fix a bug").unwrap();
            memory.checkpoint(vec![Action::from_result("write_file", Some(&serde_json::json!({"path":"src/main.rs","content":"private source"})), &serde_json::json!({"content":"Wrote 14 bytes"}))]).unwrap();
            memory.finish().unwrap();
        }
        let profile = root.join(".agenthera/agent.toml");
        let original = "version = 1\nobjective = \"Keep the app efficient\"\n";
        fs::write(&profile, original).unwrap();
        let memory = Memory::open(&root, "Continue").unwrap();
        let context = memory.context(4096);
        assert!(context.contains("Keep the app efficient"));
        assert!(context.contains("Fix a bug"));
        assert!(context.contains("src/main.rs"));
        assert!(!context.contains("private source"));
        assert_eq!(fs::read_to_string(&profile).unwrap(), original);
        drop(memory);
        fs::remove_dir_all(dir).unwrap();
    }
}
