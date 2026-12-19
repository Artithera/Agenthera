// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use crate::agent::Config;
mod automatic;
pub(crate) use automatic::Automatic;
use serde::{Deserialize, Serialize};
use std::{
    fs, io::{BufRead, BufReader, Read, Seek, SeekFrom}, net::TcpListener, path::{Path, PathBuf},
    process::{Child, Command, Stdio}, sync::mpsc, thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheType {
    F32,
    #[default]
    F16,
    Bf16,
    F8E4m3,
    Q8_0,
    Q5_0,
    Q5_1,
    Q4_0,
    Q4_1,
    Iq4Nl,
}

impl CacheType {
    pub const ALL: [Self; 10] = [
        Self::F32, Self::F16, Self::Bf16, Self::F8E4m3, Self::Q8_0,
        Self::Q5_0, Self::Q5_1, Self::Q4_0, Self::Q4_1, Self::Iq4Nl,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32", Self::F16 => "f16", Self::Bf16 => "bf16",
            Self::F8E4m3 => "f8_e4m3", Self::Q8_0 => "q8_0",
            Self::Q5_0 => "q5_0", Self::Q5_1 => "q5_1", Self::Q4_0 => "q4_0",
            Self::Q4_1 => "q4_1", Self::Iq4Nl => "iq4_nl",
        }
    }
    pub fn requires_flash(self) -> bool {
        !matches!(self, Self::F32 | Self::F16 | Self::Bf16)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpertPlacement { Default, FirstLayers, AllCpu }

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub auto_inference: bool,
    pub executable: String,
    /// Empty uses llama.cpp's automatic device selection; "none" is CPU-only.
    pub devices: String,
    pub model_dir: String,
    pub model_path: String,
    pub projector_path: String,
    pub auto_projector: bool,
    pub projector_cpu: bool,
    pub mtp: bool,
    pub mtp_draft: u32,
    pub context: u32,
    /// Optional context override while other inference settings remain automatic.
    pub auto_context: Option<u32>,
    pub gpu_layers: u32,
    pub auto_fit: bool,
    pub fit_margin: u32,
    pub experts: ExpertPlacement,
    pub cpu_expert_layers: u32,
    pub expert_cache_mib: u32,
    pub expert_cpu_percent: u32,
    pub cpu_kv: bool,
    pub micro_batch: u32,
    pub prompt_threads: u32,
    pub threads: u32,
    pub batch: u32,
    pub flash: bool,
    pub cache_type_k: CacheType,
    pub cache_type_v: CacheType,
}

const ROOT_MARKER: &str = ".agenthera-root";

fn server_name() -> &'static str {
    if cfg!(windows) { "llama-server.exe" } else { "llama-server" }
}

fn root_from(executable: &Path) -> PathBuf {
    let dir = executable.parent().unwrap_or(Path::new("."));
    dir.ancestors().find(|p| p.join(ROOT_MARKER).is_file())
        .unwrap_or(dir).to_path_buf()
}

/// Locate the project root for Cargo builds and the executable directory for portable builds.
pub fn app_root() -> PathBuf {
    std::env::current_exe().map(|p| root_from(&p))
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn resolve_from(root: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
}

pub fn resolve(value: &str) -> PathBuf { resolve_from(&app_root(), value) }

pub fn default_executable() -> String {
    format!("runtime/{}", server_name())
}

pub fn backend_executable(backend: &str) -> String {
    format!("runtime/{backend}/{}", server_name())
}

fn selected_devices(value: &str) -> Result<Vec<&str>, String> {
    if value.trim().is_empty() { return Ok(Vec::new()); }
    let ids: Vec<_> = value.split(',').map(str::trim).collect();
    if ids.len() > 16 || ids.iter().any(|id| id.is_empty() || id.len() > 64 ||
        !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'_'|b'-'|b'.'|b':'))) ||
        (ids.contains(&"none") && ids.len() != 1) ||
        ids.iter().enumerate().any(|(i,id)| ids[..i].contains(id)) {
        return Err("Use comma-separated device IDs from runtime logs, or none for CPU.".into());
    }
    Ok(ids)
}

fn configure_devices(cmd: &mut Command, ids: &[&str]) {
    if !ids.is_empty() { cmd.arg("--device").arg(ids.join(",")); }
}

pub fn ensure_directories() -> Result<(), String> {
    let root = app_root();
    for dir in ["runtime", "models"] {
        let path = root.join(dir);
        fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_inference: false,
            executable: default_executable(), devices: String::new(),
            model_dir: "models".into(), model_path: String::new(), projector_path: String::new(),
            auto_projector: true, projector_cpu: false, mtp: true, mtp_draft: 3,
            context: 4096, auto_context: None, gpu_layers: 99,
            auto_fit: false, fit_margin: 1024, experts: ExpertPlacement::Default,
            cpu_expert_layers: 28, expert_cache_mib: 0, expert_cpu_percent: 0,
            cpu_kv: false, micro_batch: 0, prompt_threads: 0,
            threads: std::thread::available_parallelism().map(|n| (n.get() / 2).max(1) as u32).unwrap_or(4),
            batch: 256, flash: false,
            cache_type_k: CacheType::F16, cache_type_v: CacheType::F16,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamingStyle {
    #[default]
    Standard,
    Sequential,
    Convergence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatSettings {
    pub streaming_style: StreamingStyle,
    pub text_size: u8,
    pub width: u16,
    pub spacing: u8,
    pub avatars: bool,
    pub follow: bool,
    pub ctrl_enter: bool,
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            streaming_style: StreamingStyle::Standard,
            text_size: 14,
            width: 1200,
            spacing: 10,
            avatars: true,
            follow: true,
            ctrl_enter: false,
        }
    }
}

impl ChatSettings {
    pub fn bounded(mut self) -> Self {
        self.text_size = self.text_size.clamp(12, 22);
        self.width = self.width.clamp(560, 1440);
        self.spacing = self.spacing.clamp(2, 24);
        self
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub agent: Config,
    pub runtime: Settings,
    pub chat: ChatSettings,
}

pub(crate) fn preferences_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("Agenthera").join("settings.json")
}

pub fn load_preferences() -> Result<Preferences, String> {
    match fs::read(preferences_path()) {
        Ok(bytes) => {
            let mut prefs: Preferences = serde_json::from_slice(&bytes).map_err(|e| format!("Settings: {e}"))?;
            let old_exe = Path::new(&prefs.runtime.executable);
            let legacy_runtime = std::env::current_exe().ok()
                .and_then(|p| p.parent().map(|d| d.join("runtime").join(server_name())));
            if prefs.runtime.executable.trim().is_empty() || old_exe == Path::new(server_name())
                || legacy_runtime.as_deref().is_some_and(|p| old_exe == p && old_exe != resolve(&default_executable())) {
                prefs.runtime.executable = default_executable();
            }
            if prefs.runtime.model_dir.trim().is_empty() { prefs.runtime.model_dir = "models".into(); }
            prefs.chat = prefs.chat.bounded();
            Ok(prefs)
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Preferences::default()),
        Err(e) => Err(e.to_string()),
    }
}

// A permission decision must not persist unrelated edits in the settings panel.
pub fn remember_screenshots(root: &Path) -> Result<(), String> {
    let mut saved = load_preferences()?;
    if !saved.agent.screenshot_workspaces.iter().any(|p| p == root) {
        saved.agent.screenshot_workspaces.push(root.to_owned());
        save_preferences(&saved.agent, &saved.runtime, saved.chat)?;
    }
    Ok(())
}

pub fn save_preferences(agent: &Config, runtime: &Settings, chat: ChatSettings) -> Result<(), String> {
    let path = preferences_path();
    fs::create_dir_all(path.parent().ok_or("Invalid settings path")?).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(&Preferences { agent: agent.clone(), runtime: runtime.clone(), chat })
        .map_err(|e| e.to_string())?;
    // Keep a recoverable previous copy if replacement is interrupted.
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    if path.exists() { fs::copy(&path, path.with_extension("bak")).map_err(|e| e.to_string())?; }
    fs::rename(&temp, &path).map_err(|e| e.to_string())
}

#[derive(Default, Debug, Clone)]
pub(crate) struct GgufInfo {
    pub architecture: String,
    pub projector: bool,
    pub projector_type: String,
    pub nextn: u64,
    pub experts: u64,
    pub active_experts: u64,
    pub blocks: u64,
    pub context_length: u64,
    embedding_length: u64,
    projection_dim: u64,
    sampling: automatic::SamplingHints,
}

// Read metadata only, never map or allocate model weights. Bound header sizes,
// array counts and individual strings; skip large tokenizer tables.
fn gguf_info(path: &Path) -> Result<GgufInfo, String> { read_gguf_info(path, false) }

fn read_gguf_info(path: &Path, identify_only: bool) -> Result<GgufInfo, String> {
    let mut reader = BufReader::new(fs::File::open(path).map_err(|e| e.to_string())?);
    let limit = reader.get_ref().metadata().map_err(|e| e.to_string())?.len().min(256 * 1024 * 1024);
    fn u32le(r: &mut impl Read) -> std::io::Result<u32> { let mut b = [0;4]; r.read_exact(&mut b)?; Ok(u32::from_le_bytes(b)) }
    fn u64le(r: &mut impl Read) -> std::io::Result<u64> { let mut b = [0;8]; r.read_exact(&mut b)?; Ok(u64::from_le_bytes(b)) }
    fn skip(r: &mut (impl Read + Seek), n: u64, limit: u64) -> std::io::Result<()> {
        let end = r.stream_position()?.checked_add(n).filter(|p| *p <= limit).ok_or_else(|| std::io::Error::other("GGUF metadata exceeds bounds"))?;
        r.seek(SeekFrom::Start(end))?; Ok(())
    }
    fn string(r: &mut (impl Read + Seek), limit: u64, keep: bool) -> std::io::Result<String> {
        let n = u64le(r)?;
        if !keep { skip(r,n,limit)?; return Ok(String::new()); }
        if n > 65536 || r.stream_position()?.saturating_add(n) > limit { return Err(std::io::Error::other("GGUF string exceeds bounds")); }
        let mut b = vec![0;n as usize]; r.read_exact(&mut b)?;
        String::from_utf8(b).map_err(std::io::Error::other)
    }
    fn width(t: u32) -> Option<u64> { match t { 0|1|7 => Some(1), 2|3 => Some(2), 4..=6 => Some(4), 10..=12 => Some(8), _ => None } }
    let read = (|| -> std::io::Result<GgufInfo> {
        let mut magic = [0;4]; reader.read_exact(&mut magic)?;
        if &magic != b"GGUF" || !matches!(u32le(&mut reader)?, 2|3) { return Err(std::io::Error::other("Unsupported GGUF header")); }
        let _tensors = u64le(&mut reader)?;
        let count = u64le(&mut reader)?;
        if count > 65536 { return Err(std::io::Error::other("Too many GGUF metadata entries")); }
        let mut info = GgufInfo::default();
        let mut counts = Vec::new();
        for _ in 0..count {
            let key = string(&mut reader,limit,true)?;
            let ty = u32le(&mut reader)?;
            match ty {
                8 => {
                    let wanted = matches!(key.as_str(),"general.architecture"|"general.type"|"clip.projector_type"|"clip.vision.projector_type");
                    let value = string(&mut reader,limit,wanted)?;
                    match key.as_str() {
                        "general.architecture" => { info.projector |= value == "clip" || value == "mmproj"; info.architecture = value; }
                        "general.type" => info.projector |= value == "mmproj",
                        "clip.projector_type"|"clip.vision.projector_type" => { info.projector = true; info.projector_type = value; }
                        _ => {}
                    }
                }
                9 => {
                    let elem = u32le(&mut reader)?; let len = u64le(&mut reader)?;
                    if len > 4_000_000 { return Err(std::io::Error::other("GGUF array exceeds bounds")); }
                    if elem == 8 { for _ in 0..len { string(&mut reader,limit,false)?; } }
                    else { skip(&mut reader, len * width(elem).ok_or_else(|| std::io::Error::other("Unsupported GGUF array type"))?,limit)?; }
                }
                4|5 if key == "general.sampling.top_k" => {
                    info.sampling.top_k = Some(u32le(&mut reader)?);
                }
                6 if key.starts_with("general.sampling.") => {
                    let value = f32::from_bits(u32le(&mut reader)?);
                    match key.as_str() {
                        "general.sampling.temp" => info.sampling.temperature = Some(value),
                        "general.sampling.top_p" => info.sampling.top_p = Some(value),
                        "general.sampling.min_p" => info.sampling.min_p = Some(value),
                        "general.sampling.penalty_repeat" => info.sampling.repeat_penalty = Some(value),
                        _ => {}
                    }
                }
                4|10 if matches!(key.rsplit('.').next(), Some("nextn_predict_layers" | "expert_count" | "expert_used_count" | "block_count" | "context_length" | "embedding_length" | "projection_dim")) => {
                    let n = if ty == 4 { u32le(&mut reader)? as u64 } else { u64le(&mut reader)? };
                    counts.push((key,n));
                }
                _ => skip(&mut reader,width(ty).ok_or_else(|| std::io::Error::other("Unsupported GGUF metadata type"))?,limit)?,
            }
            if reader.stream_position()? > limit { return Err(std::io::Error::other("GGUF metadata exceeds bounds")); }
            if identify_only && (info.projector || !info.architecture.is_empty()) { return Ok(info); }
        }
        for (key, value) in counts {
            let Some((arch, field)) = key.split_once('.') else { continue };
            if arch != info.architecture { continue; }
            match field {
                "nextn_predict_layers" => info.nextn = value,
                "expert_count" => info.experts = value,
                "expert_used_count" => info.active_experts = value,
                "block_count" => info.blocks = value,
                "context_length" => info.context_length = value,
                "embedding_length" => info.embedding_length = value,
                "vision.projection_dim" => info.projection_dim = value,
                _ => {}
            }
        }
        Ok(info)
    })();
    read.map_err(|e| format!("GGUF metadata {}: {e}",path.display()))
}

fn projector_name(path: &Path) -> bool {
    path.file_name().and_then(|s|s.to_str()).is_some_and(|s| s.to_ascii_lowercase().contains("mmproj"))
}

fn gguf_file(path: &Path) -> bool { path.extension().is_some_and(|s| s.eq_ignore_ascii_case("gguf")) }

fn discover_projector(model: &Path, info: &GgufInfo) -> Result<Option<PathBuf>, String> {
    let Some(dir) = model.parent() else { return Ok(None); };
    let mut candidates = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())?.take(512).flatten() {
        let path = entry.path();
        if path == model || !gguf_file(&path) || !projector_name(&path) || !entry.file_type().is_ok_and(|t|t.is_file()) { continue; }
        let Ok(proj) = gguf_info(&path) else { continue; };
        if !proj.projector { continue; }
        // Reject known mismatches; actual tensor compatibility is checked by llama-server.
        if info.architecture.starts_with("qwen35") && !proj.projector_type.starts_with("qwen3") { continue; }
        if proj.projection_dim != 0 && info.embedding_length != 0 && proj.projection_dim != info.embedding_length { continue; }
        candidates.push(path);
    }
    match candidates.len() {
        0 => Ok(None),
        1 => Ok(candidates.pop()),
        _ => Err("Multiple vision projectors found beside model. Select the matching mmproj explicitly.".into()),
    }
}

fn inference_options(cmd: &mut Command, settings: &Settings, info: &GgufInfo, projector: Option<&Path>) -> bool {
    if let Some(path) = projector {
        cmd.arg("--mmproj").arg(path);
        if settings.projector_cpu { cmd.arg("--no-mmproj-offload"); }
    }
    let mtp = settings.mtp && info.nextn > 0 && matches!(info.architecture.as_str(),"qwen35"|"qwen35moe");
    if mtp { cmd.args(["--spec-type","draft-mtp","--spec-draft-n-max"]).arg(settings.mtp_draft.clamp(1,16).to_string()); }
    mtp
}

pub fn models(dir: &str) -> Result<Vec<String>, String> {
    let root = fs::canonicalize(resolve(dir)).map_err(|e| e.to_string())?;
    let app = fs::canonicalize(app_root()).ok();
    let mut results = Vec::new();
    let mut dirs = vec![(root, 0)];
    let mut visited = 0;
    while let Some((dir, depth)) = dirs.pop() {
        if visited >= 256 || results.len() >= 500 { break; }
        visited += 1;
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().take(2000) {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && depth < 3 {
                // Bound pending directories as well as visited directories.
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if fs::symlink_metadata(&path).map_or(true, |m| m.file_attributes() & 0x400 != 0) { continue; }
                }
                if visited + dirs.len() < 256 { dirs.push((path, depth + 1)); }
            }
            else if kind.is_file() && path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("gguf")) {
                if projector_name(&path) || read_gguf_info(&path, true).is_ok_and(|info| info.projector) { continue; }
                let stored = app.as_ref().and_then(|root| path.strip_prefix(root).ok()).unwrap_or(&path);
                results.push(stored.display().to_string());
                if results.len() >= 500 { break; }
            }
        }
    }
    results.sort();
    Ok(results)
}

#[derive(Clone)]
pub struct Connection {
    pub endpoint: String, pub model: String, pub key: String, pub context: u32, pub vision: bool, pub mtp: bool,
    pub(crate) automatic: Option<Automatic>,
}
const LOADING_PHASES: usize = 8;

#[derive(Clone)]
struct LoadingProgress {
    step: usize,
    total: usize,
    detail: String,
}

enum Event {
    Ready(Connection),
    Progress(LoadingProgress),
    Finished(Result<(), String>),
}

pub struct Runtime {
    stop: Option<mpsc::Sender<()>>,
    events: Option<mpsc::Receiver<Event>>,
    worker: Option<thread::JoinHandle<()>>,
    log_rx: Option<mpsc::Receiver<String>>,
    pub connection: Option<Connection>,
    pub status: String,
    pub logs: Vec<String>,
    loading: Option<LoadingProgress>,
    loading_started: Option<Instant>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self { stop: None, events: None, worker: None, log_rx: None, connection: None,
            status: "No model loaded".into(), logs: Vec::new(), loading: None, loading_started: None }
    }
}

impl Runtime {
    pub fn active(&self) -> bool { self.worker.is_some() }
    pub fn stopping(&self) -> bool { self.active() && self.stop.is_none() }
    pub fn load(&mut self, settings: Settings) {
        if self.active() { return; }
        let (stop, stop_rx) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let (logs, log_rx) = mpsc::sync_channel(256);
        self.stop = Some(stop);
        self.events = Some(rx);
        self.log_rx = Some(log_rx);
        self.logs.clear();
        self.connection = None;
        self.loading_started = Some(Instant::now());
        self.loading = Some(LoadingProgress {
            step: 1,
            total: LOADING_PHASES,
            detail: "Resolving the selected GGUF file and validating the local runtime executable.".into(),
        });
        self.status = "Loading model…".into();
        self.worker = Some(thread::spawn(move || {
            let result = serve(settings, &stop_rx, &events, logs);
            let _ = events.send(Event::Finished(result));
        }));
    }
    pub fn unload(&mut self) {
        self.connection = None;
        self.loading = None;
        self.loading_started = None;
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            self.status = "Unloading model…".into();
        }
    }
    pub fn poll(&mut self) {
        if let Some(rx) = &self.log_rx {
            for line in rx.try_iter().take(128) { self.logs.push(line); }
            if self.logs.len() > 500 { self.logs.drain(..self.logs.len() - 500); }
        }
        loop {
            match self.events.as_ref().map(|r| r.try_recv()) {
                Some(Ok(Event::Progress(progress))) => {
                    self.loading = Some(progress);
                }
                Some(Ok(Event::Ready(connection))) => {
                    if self.stop.is_some() {
                        self.loading = None;
                        self.loading_started = None;
                        self.status = format!("Model ready · Vision {} · MTP {}", if connection.vision {"on"} else {"off"}, if connection.mtp {"on"} else {"off"});
                        self.connection = Some(connection);
                    }
                }
                Some(Ok(Event::Finished(result))) => {
                    self.loading = None;
                    self.loading_started = None;
                    self.connection = None;
                    self.stop = None;
                    self.events = None;
                    if let Some(worker) = self.worker.take() { let _ = worker.join(); }
                    self.status = match result { Ok(()) => "No model loaded".into(), Err(e) => e };
                    break;
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.loading = None;
                    self.loading_started = None;
                    self.connection = None;
                    self.stop = None;
                    self.events = None;
                    if let Some(worker) = self.worker.take() { let _ = worker.join(); }
                    self.status = "Runtime worker disconnected".into();
                    break;
                }
                _ => break,
            }
        }
        if let Some(status) = self.loading_status() {
            self.status = status;
        }
    }

    fn loading_status(&self) -> Option<String> {
        let progress = self.loading.as_ref()?;
        let percent = progress.step.saturating_mul(100)
            .checked_div(progress.total.max(1)).unwrap_or(0).min(99);
        let elapsed = self.loading_started.map_or(0, |started| started.elapsed().as_secs());
        let elapsed = if elapsed >= 3600 {
            format!("{}h {:02}m {:02}s", elapsed / 3600, (elapsed / 60) % 60, elapsed % 60)
        } else {
            format!("{:02}:{:02}", elapsed / 60, elapsed % 60)
        };
        let mut status = format!(
            "Loading local model · Phase {}/{} · about {}% of startup phases\n{}\nElapsed: {}\nProgress is phase based; llama.cpp does not expose a reliable tensor byte percentage.",
            progress.step, progress.total, percent, progress.detail, elapsed
        );
        if progress.step >= 7 {
            if let Some(line) = self.logs.iter().rev().find(|line| is_loading_log(line)) {
                let mut chars = line.chars();
                let mut detail: String = chars.by_ref().take(180).collect();
                if chars.next().is_some() { detail.push('…'); }
                status.push_str(&format!("\nLatest runtime detail: {detail}"));
            }
        }
        Some(status)
    }
}

fn is_loading_log(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "load_tensors", "loading model", "model loader", "offload",
        "buffer size", "kv cache", "llama_context", "ggml_backend",
    ].iter().any(|needle| lower.contains(needle))
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.unload();
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}

fn capture(pipe: impl Read + Send + 'static, logs: mpsc::SyncSender<String>, key: String) {
    thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            // Limit each chunk, even if the server emits an enormous line.
            match reader.by_ref().take(8192).read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf).trim().replace(&key, "[redacted]");
                    if !line.is_empty() { let _ = logs.try_send(line); }
                }
            }
        }
    });
}

fn stopped(rx: &mpsc::Receiver<()>) -> bool {
    !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))
}

impl Settings {
    pub fn ornith_8gb(&mut self) {
        self.context = 8192;
        self.auto_fit = false;
        self.gpu_layers = 99;
        self.experts = ExpertPlacement::FirstLayers;
        self.cpu_expert_layers = 28;
        self.expert_cache_mib = 0;
        self.batch = 256;
        self.micro_batch = 128;
        self.prompt_threads = 0;
        self.cpu_kv = false;
        self.cache_type_k = CacheType::F16;
        self.cache_type_v = CacheType::F16;
        self.flash = false;
        self.mtp = true;
        self.mtp_draft = 3;
        self.auto_projector = false;
        self.projector_path.clear();
    }
}

fn configure_placement(cmd: &mut Command, s: &Settings, info: &GgufInfo) {
    if s.auto_fit {
        cmd.args(["--fit", "on", "--fit-target"]).arg(s.fit_margin.min(65536).to_string());
    } else {
        cmd.arg("--n-gpu-layers").arg(s.gpu_layers.to_string());
    }
    if s.micro_batch > 0 {
        cmd.arg("--ubatch-size").arg(s.micro_batch.min(s.batch).to_string());
    }
    if s.prompt_threads > 0 {
        cmd.arg("--threads-batch").arg(s.prompt_threads.min(256).to_string());
    }
    if s.cpu_kv { cmd.arg("--no-kv-offload"); }
    if info.experts == 0 || (!s.auto_fit && s.gpu_layers == 0) { return; }
    match s.experts {
        ExpertPlacement::Default => return,
        ExpertPlacement::AllCpu => { cmd.arg("--cpu-moe"); }
        ExpertPlacement::FirstLayers => {
            let mut layers = u64::from(s.cpu_expert_layers.clamp(1, 999));
            if info.blocks > 0 { layers = layers.min(info.blocks); }
            cmd.arg("--n-cpu-moe").arg(layers.to_string());
        }
    }
    if s.expert_cache_mib > 0 {
        cmd.arg("--moe-cache-mib").arg(s.expert_cache_mib.min(65536).to_string());
        if s.expert_cpu_percent > 0 {
            cmd.arg("--moe-cache-cpu-share").arg((s.expert_cpu_percent.min(100) as f64 / 100.).to_string());
        }
    }
}

fn configure_cache(cmd: &mut Command, settings: &Settings) {
    cmd.args(["--cache-type-k", settings.cache_type_k.as_str(),
        "--cache-type-v", settings.cache_type_v.as_str()]);
    if settings.flash || settings.cache_type_v.requires_flash() {
        cmd.args(["--flash-attn", "on"]);
    }
}

fn server_command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped());
    // Device discovery and model loading must use the same runtime environment.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("LLAMA_ARG_") { cmd.env_remove(name); }
    }
    if let Some(parent) = exe.parent() { cmd.current_dir(parent); }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn report_progress(events: &mpsc::Sender<Event>, step: usize, detail: &str) {
    let _ = events.send(Event::Progress(LoadingProgress {
        step,
        total: LOADING_PHASES,
        detail: detail.into(),
    }));
}

fn serve(mut settings: Settings, stop: &mpsc::Receiver<()>, events: &mpsc::Sender<Event>, logs: mpsc::SyncSender<String>) -> Result<(), String> {
    report_progress(events, 1, "Resolving the selected GGUF file and validating the local runtime executable.");
    let model_path = resolve(&settings.model_path);
    let model = fs::canonicalize(&model_path).map_err(|e| format!("GGUF model {}: {e}", model_path.display()))?;
    if !model.is_file() || !model.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("gguf")) {
        return Err("Select a GGUF model file".into());
    }
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| format!("Random key: {e}"))?;
    let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = socket.local_addr().map_err(|e| e.to_string())?.port();
    let base = format!("http://127.0.0.1:{port}");
    let exe_path = resolve(&settings.executable);
    let exe = fs::canonicalize(&exe_path).map_err(|e| format!(
        "llama-server not found at {}: {e}. Install the runtime into the root runtime directory.", exe_path.display()))?;
    report_progress(events, 2, "Reading GGUF metadata for architecture, dimensions, quantization, expert layout and model capabilities.");
    let info = gguf_info(&model)?;
    if info.projector { return Err("Select the language model GGUF, not its vision projector.".into()); }
    report_progress(events, 3, "Checking the optional vision projector and validating that its dimensions match the language model.");
    let projector = if !settings.projector_path.trim().is_empty() {
        let path = resolve(&settings.projector_path).canonicalize().map_err(|e| format!("Vision projector: {e}"))?;
        let proj = gguf_info(&path)?;
        if !proj.projector { return Err("Selected vision file is not a projector GGUF.".into()); }
        if proj.projection_dim != 0 && info.embedding_length != 0 && proj.projection_dim != info.embedding_length {
            return Err(format!("Vision projector outputs {} dimensions, but the model needs {}. Clear the manual projector or select a matching file.", proj.projection_dim, info.embedding_length));
        }
        Some(path)
    } else if settings.auto_projector { discover_projector(&model, &info)? } else { None };
    let vision = projector.is_some();
    let device_input = settings.devices.clone();
    let ids = selected_devices(&device_input)?;
    let cpu_only = ids.as_slice() == ["none"];
    let _ = logs.try_send(format!("Runtime executable: {}", exe.display()));
    report_progress(events, 4, "Querying the selected llama.cpp backend for GPU devices and free VRAM, then validating configured device IDs.");
    let devices = match automatic::probe_devices(&exe, stop) {
        Ok(Some(devices)) => Some(devices),
        Ok(None) => return Ok(()), // cancelled during discovery
        Err(error) => {
            let _ = logs.try_send(format!("Device discovery unavailable: {error}"));
            None
        }
    };
    if let Some(devices) = &devices {
        if devices.is_empty() { let _ = logs.try_send("No GPU devices reported by this runtime. Check the installed backend and drivers.".into()); }
        for device in devices {
            let _ = logs.try_send(format!("Device {}: {} ({} MiB free)", device.id, device.name, device.free_mib));
        }
        if !cpu_only && ids.iter().any(|id| !devices.iter().any(|d| d.id == *id)) {
            return Err("Selected GPU not reported by this runtime. See Runtime logs; clear or correct the device IDs in Inference.".into());
        }
    }
    let free = devices.as_ref().and_then(|devices| automatic::selected_memory(devices, &ids));
    report_progress(events, 5, "Planning inference settings and CPU/GPU placement, including layers, experts, KV cache and batch sizes.");
    let automatic = if settings.auto_inference {
        let bytes = model.metadata().map_err(|e| e.to_string())?.len();
        Some(Automatic::local(&mut settings, &info, bytes, free, vision)?)
    } else { None };
    // Explicit CPU selection must override saved/automatic GPU placement.
    if cpu_only {
        settings.auto_fit = false;
        settings.gpu_layers = 0;
        settings.cpu_kv = true;
        settings.projector_cpu = true;
    }
    report_progress(events, 6, "Preparing the local inference server, selected device placement, context, cache and attention settings.");
    let mut cmd = server_command(&exe);
    configure_devices(&mut cmd, &ids);
    let _ = logs.try_send(format!("Device selection: {}", if ids.is_empty() { "runtime automatic".into() } else { ids.join(",") }));
    let mtp = inference_options(&mut cmd, &settings, &info, projector.as_deref());
    configure_placement(&mut cmd, &settings, &info);
    if let Some(auto) = &automatic {
        let _ = logs.try_send(format!("Auto inference: {} | {} | MTP {mtp}", auto.hardware, auto.summary(true)));
    }
    if info.experts > 0 {
        let _ = logs.try_send(format!("MoE: {} experts, {} active per token, {} blocks", info.experts, info.active_experts, info.blocks));
    }
    let _ = logs.try_send(format!("Detected architecture: {}; MTP metadata layers: {}; MTP requested: {mtp}", info.architecture, info.nextn));
    if let Some(path) = &projector {
        let _ = logs.try_send(format!("Vision projector: {} ({})", path.display(), if settings.projector_cpu {"CPU"} else {"GPU default"}));
    }
    cmd.arg("--model").arg(&model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string(),
            "--ctx-size", &settings.context.to_string(),
            "--threads", &settings.threads.to_string(),
            "--batch-size", &settings.batch.to_string(),
            "--parallel", "1", "--jinja", "--alias", "agenthera-local"])
        .env("LLAMA_API_KEY", &key)
        .stderr(Stdio::piped());
    configure_cache(&mut cmd, &settings);
    drop(socket);
    if stopped(stop) { return Ok(()); }
    let mut process = Process(cmd.spawn().map_err(|e| format!("Cannot start llama-server: {e}"))?);
    report_progress(events, 7, "llama.cpp is loading model tensors and allocating CPU/GPU buffers. This phase depends on model size, storage speed and available memory.");
    if let Some(pipe) = process.0.stdout.take() { capture(pipe, logs.clone(), key.clone()); }
    if let Some(pipe) = process.0.stderr.take() { capture(pipe, logs, key.clone()); }
    let http = ureq::AgentBuilder::new().timeout(Duration::from_secs(2)).redirects(0).build();
    let start = Instant::now();
    let mut ready = false;
    let mut verifying_model = false;
    while !stopped(stop) {
        if let Some(code) = process.0.try_wait().map_err(|e| e.to_string())? {
            let hint = if mtp && !ready { " If the runtime does not support draft-mtp, update llama.cpp or disable MTP in Inference." } else { "" };
            return Err(format!("llama-server exited ({code}). See runtime logs.{hint}"));
        }
        if !ready {
            if start.elapsed() > Duration::from_secs(300) { return Err("Model load timed out. See runtime logs.".into()); }
            if http.get(&format!("{base}/health")).call().is_ok() {
                if !verifying_model {
                    report_progress(events, 8, "The server is responding. Checking its authenticated model endpoint and confirming the selected model is ready for requests.");
                    verifying_model = true;
                }
                // Check that the server requires our key before trusting the ephemeral port.
                let denied = matches!(http.get(&format!("{base}/v1/models")).call(), Err(ureq::Error::Status(401 | 403, _)));
                if denied {
                    if let Ok(response) = http.get(&format!("{base}/v1/models"))
                        .set("Authorization", &format!("Bearer {key}")).call() {
                        let body: serde_json::Value = serde_json::from_reader(response.into_reader().take(1024 * 1024))
                            .map_err(|e| format!("Model list: {e}"))?;
                        if body["data"][0]["id"].as_str() == Some("agenthera-local") {
                            events.send(Event::Ready(Connection { endpoint: format!("{base}/v1"), model: "agenthera-local".into(), key: key.clone(), context: settings.context, vision, mtp, automatic: automatic.clone() }))
                                .map_err(|_| "UI disconnected")?;
                            ready = true;
                        }
                    }
                }
            }
        }
        match stop.recv_timeout(Duration::from_millis(if ready { 250 } else { 350 })) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gpu_device_selection_is_backend_agnostic() {
        for value in ["Vulkan0", "CUDA0", "ROCm0", "SYCL0", "none", "Vulkan0, Vulkan1"] {
            let ids = selected_devices(value).unwrap();
            let mut cmd = Command::new("llama-server");
            configure_devices(&mut cmd, &ids);
            assert_eq!(cmd.get_args().map(|x| x.to_string_lossy().into_owned()).collect::<Vec<_>>(), vec!["--device".to_owned(), ids.join(",")]);
        }
        assert!(selected_devices("").unwrap().is_empty());
        for value in ["none,Vulkan0", "Vulkan0,Vulkan0", "--device Vulkan0", "Vulkan0,"] {
            assert!(selected_devices(value).is_err());
        }
    }
    #[test]
    fn root_resolution_and_portable_paths() {
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!("agenthera-path-test-{}", u64::from_le_bytes(nonce)));
        let release = root.join("target").join("release");
        fs::create_dir_all(&release).unwrap();
        let exe = release.join("agenthera.exe");
        assert_eq!(root_from(&exe), release);
        fs::write(root.join(ROOT_MARKER), "").unwrap();
        assert_eq!(root_from(&exe), root);
        assert_eq!(resolve_from(&root, "models/test.gguf"), root.join("models/test.gguf"));
        let absolute = root.join("elsewhere.gguf");
        assert_eq!(resolve_from(&release, absolute.to_str().unwrap()), absolute);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ornith_preset_and_expert_placement() {
        let dir = std::env::temp_dir().join(format!("agenthera-moe-{}", crate::history::new_id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("model.gguf");
        let mut data = b"GGUF".to_vec();
        data.extend(3u32.to_le_bytes());
        data.extend(0u64.to_le_bytes());
        data.extend(6u64.to_le_bytes());
        fn string(data: &mut Vec<u8>, value: &str) {
            data.extend((value.len() as u64).to_le_bytes());
            data.extend(value.as_bytes());
        }
        for (key, value) in [("expert_count",256u32), ("expert_used_count",8), ("block_count",41), ("nextn_predict_layers",1)] {
            string(&mut data, &format!("qwen35moe.{key}"));
            data.extend(4u32.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        string(&mut data, "other.expert_count");
        data.extend(10u32.to_le_bytes());
        data.extend(99u64.to_le_bytes());
        string(&mut data, "general.architecture");
        data.extend(8u32.to_le_bytes());
        string(&mut data, "qwen35moe");
        fs::write(&path, data).unwrap();
        let info = gguf_info(&path).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!((info.experts, info.active_experts, info.blocks, info.nextn), (256,8,41,1));
        let args = |s: &Settings, model: &GgufInfo| {
            let mut cmd = Command::new("llama-server");
            configure_placement(&mut cmd, s, model);
            cmd.get_args().map(|v| v.to_str().unwrap().to_owned()).collect::<Vec<_>>()
        };
        let mut s: Settings = serde_json::from_str(r#"{"gpu_layers":17,"model_path":"keep.gguf","projector_path":"old.gguf"}"#).unwrap();
        assert_eq!(args(&s, &info), ["--n-gpu-layers", "17"]);
        s.ornith_8gb();
        assert_eq!(s.model_path,"keep.gguf");
        assert!(!s.auto_projector && s.projector_path.is_empty());
        assert!(inference_options(&mut Command::new("llama-server"), &s, &info, None));
        assert_eq!(args(&s, &info), ["--n-gpu-layers","99","--ubatch-size","128","--n-cpu-moe","28"]);
        assert_eq!(args(&s, &GgufInfo::default()), ["--n-gpu-layers","99","--ubatch-size","128"]);
        s.cpu_expert_layers = 65;
        assert_eq!(args(&s, &info).last().unwrap(),"41");
        s.gpu_layers = 0;
        assert_eq!(args(&s, &info), ["--n-gpu-layers","0","--ubatch-size","128"]);
        s.auto_fit = true;
        s.experts = ExpertPlacement::AllCpu;
        s.expert_cache_mib = 512;
        s.expert_cpu_percent = 25;
        s.micro_batch = 512;
        s.prompt_threads = 6;
        s.cpu_kv = true;
        let loaded: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(args(&loaded, &info), ["--fit","on","--fit-target","1024","--ubatch-size","256",
            "--threads-batch","6","--no-kv-offload","--cpu-moe","--moe-cache-mib","512","--moe-cache-cpu-share","0.25"]);
    }

    #[test]
    fn gguf_metadata_and_inference_flags() {
        let root = std::env::temp_dir().join(format!("agenthera-gguf-{}", crate::history::new_id()));
        fs::create_dir(&root).unwrap();
        fn put_string(b: &mut Vec<u8>, s: &str) { b.extend((s.len() as u64).to_le_bytes()); b.extend(s.as_bytes()); }
        let model = root.join("model.gguf");
        let mut b = b"GGUF".to_vec(); b.extend(3u32.to_le_bytes()); b.extend(0u64.to_le_bytes()); b.extend(6u64.to_le_bytes());
        put_string(&mut b,"general.architecture"); b.extend(8u32.to_le_bytes()); put_string(&mut b,"qwen35");
        put_string(&mut b,"qwen35.embedding_length"); b.extend(4u32.to_le_bytes()); b.extend(4096u32.to_le_bytes());
        put_string(&mut b,"qwen35.context_length"); b.extend(4u32.to_le_bytes()); b.extend(16384u32.to_le_bytes());
        put_string(&mut b,"general.sampling.temp"); b.extend(6u32.to_le_bytes()); b.extend(0.55f32.to_le_bytes());
        put_string(&mut b,"general.sampling.top_k"); b.extend(4u32.to_le_bytes()); b.extend(20u32.to_le_bytes());
        put_string(&mut b,"qwen35.nextn_predict_layers"); b.extend(4u32.to_le_bytes()); b.extend(1u32.to_le_bytes());
        fs::write(&model,b).unwrap();
        let info = gguf_info(&model).unwrap();
        assert_eq!(info.nextn,1);
        assert_eq!((info.embedding_length,info.context_length),(4096,16384));
        assert_eq!((info.sampling.temperature,info.sampling.top_k),(Some(0.55),Some(20)));
        assert_eq!(read_gguf_info(&model,true).unwrap().architecture,"qwen35");
        let mut normal = Command::new("llama-server");
        assert!(!inference_options(&mut normal,&Settings::default(),&GgufInfo {architecture:"qwen35".into(),..Default::default()},None));
        assert!(!inference_options(&mut normal,&Settings {mtp:false,..Default::default()},&info,None));
        assert_eq!(normal.get_args().count(),0);
        let proj = root.join("mmproj-F16.gguf");
        let mut b = b"GGUF".to_vec(); b.extend(3u32.to_le_bytes()); b.extend(0u64.to_le_bytes()); b.extend(3u64.to_le_bytes());
        put_string(&mut b,"general.architecture"); b.extend(8u32.to_le_bytes()); put_string(&mut b,"clip");
        put_string(&mut b,"clip.vision.projection_dim"); b.extend(4u32.to_le_bytes()); b.extend(4096u32.to_le_bytes());
        put_string(&mut b,"clip.projector_type"); b.extend(8u32.to_le_bytes()); put_string(&mut b,"qwen3vl_merger");
        fs::write(&proj,b).unwrap();
        assert_eq!(discover_projector(&model,&info).unwrap(),Some(proj.clone()));
        let incompatible = GgufInfo {embedding_length:2048,..info.clone()};
        assert!(discover_projector(&model,&incompatible).unwrap().is_none());
        let mut cmd = Command::new("llama-server");
        assert!(inference_options(&mut cmd,&Settings {projector_cpu:true,..Default::default()},&info,Some(&proj)));
        let args: Vec<_> = cmd.get_args().map(|a|a.to_string_lossy().into_owned()).collect();
        assert!(args.iter().any(|a|a=="--no-mmproj-offload"));
        assert!(args.windows(2).any(|a|a[0]=="--spec-type" && a[1]=="draft-mtp"));
        fs::copy(&proj,root.join("mmproj-Q8.gguf")).unwrap();
        assert!(discover_projector(&model,&info).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_paths_are_relative() {
        let settings = Settings::default();
        assert_eq!(settings.executable, format!("runtime/{}", server_name()));
        assert_eq!(settings.model_dir, "models");
    }

    #[test]
    fn cache_settings_default_and_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.cache_type_k, CacheType::F16);
        assert_eq!(old.cache_type_v, CacheType::F16);
        let settings = Settings { cache_type_k: CacheType::Q8_0,
            cache_type_v: CacheType::Q4_0, ..Settings::default() };
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.cache_type_k, CacheType::Q8_0);
        assert_eq!(loaded.cache_type_v, CacheType::Q4_0);
        for kind in CacheType::ALL {
            assert_eq!(serde_json::from_str::<CacheType>(&serde_json::to_string(&kind).unwrap()).unwrap(), kind);
        }
    }

    #[test]
    fn cache_flags_keep_independent_types_and_enable_required_flash() {
        let settings = Settings { cache_type_k: CacheType::Q8_0,
            cache_type_v: CacheType::Q4_0, ..Settings::default() };
        let mut cmd = Command::new("llama-server");
        configure_cache(&mut cmd, &settings);
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(args, ["--cache-type-k", "q8_0", "--cache-type-v", "q4_0", "--flash-attn", "on"]);
        let mut cmd = Command::new("llama-server");
        configure_cache(&mut cmd, &Settings::default());
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(args, ["--cache-type-k", "f16", "--cache-type-v", "f16"]);
    }

    #[test]
    fn chat_preferences_preserve_legacy_defaults_and_round_trip() {
        let mut prefs: Preferences = serde_json::from_str(r#"{"agent":{"auto_approve_workspace":false}}"#).unwrap();
        assert_eq!(prefs.chat, ChatSettings::default());
        prefs.chat = ChatSettings { streaming_style: StreamingStyle::Convergence, text_size: 18, width: 1120, spacing: 5, avatars: false, follow: false, ctrl_enter: true };
        let saved: Preferences = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert!(!saved.agent.auto_approve_workspace);
        assert_eq!(saved.chat.bounded(), prefs.chat);
        let partial: ChatSettings = serde_json::from_str(r#"{"width":0,"text_size":250}"#).unwrap();
        assert_eq!(partial.bounded(), ChatSettings { width: 560, text_size: 22, ..Default::default() });
    }

    #[test]
    fn preferences_omit_runtime_secret() {
        let mut prefs = Preferences::default();
        prefs.agent.api_key = Some("private-test-key".into());
        let encoded = serde_json::to_string(&prefs).unwrap();
        assert!(!encoded.contains("private-test-key"));
        assert!(serde_json::from_str::<Preferences>(&encoded).unwrap().agent.api_key.is_none());
    }
}
