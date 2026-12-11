use crate::agent::Config;
use serde::{Deserialize, Serialize};
use std::{
    fs, io::{BufRead, BufReader, Read}, net::TcpListener, path::{Path, PathBuf},
    process::{Child, Command, Stdio}, sync::mpsc, thread,
    time::{Duration, Instant},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub executable: String,
    pub model_dir: String,
    pub model_path: String,
    pub context: u32,
    pub gpu_layers: u32,
    pub threads: u32,
    pub batch: u32,
    pub flash: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let name = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
        let adjacent = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("runtime").join(name)));
        Self {
            executable: adjacent.filter(|p| p.is_file()).map(|p| p.display().to_string())
                .unwrap_or_else(|| name.into()),
            model_dir: "models".into(), model_path: String::new(),
            context: 4096, gpu_layers: 99,
            threads: std::thread::available_parallelism().map(|n| (n.get() / 2).max(1) as u32).unwrap_or(4),
            batch: 256, flash: false,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub agent: Config,
    pub runtime: Settings,
}

fn preferences_path() -> PathBuf {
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
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("Settings: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Preferences::default()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn save_preferences(agent: &Config, runtime: &Settings) -> Result<(), String> {
    let path = preferences_path();
    fs::create_dir_all(path.parent().ok_or("Invalid settings path")?).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(&Preferences { agent: agent.clone(), runtime: runtime.clone() })
        .map_err(|e| e.to_string())?;
    // Keep a recoverable previous copy if replacement is interrupted.
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    if path.exists() { fs::copy(&path, path.with_extension("bak")).map_err(|e| e.to_string())?; }
    fs::rename(&temp, &path).map_err(|e| e.to_string())
}

pub fn models(dir: &str) -> Result<Vec<String>, String> {
    let root = fs::canonicalize(dir).map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    let mut dirs = vec![(root, 0)];
    let mut visited = 0;
    while let Some((dir, depth)) = dirs.pop() {
        if visited >= 256 || results.len() >= 500 { break; }
        visited += 1;
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().take(2000) {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && depth < 3 { dirs.push((path, depth + 1)); }
            else if kind.is_file() && path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("gguf")) {
                results.push(path.display().to_string());
                if results.len() >= 500 { break; }
            }
        }
    }
    results.sort();
    Ok(results)
}

#[derive(Clone)]
pub struct Connection { pub endpoint: String, pub model: String, pub key: String }
enum Event { Ready(Connection), Finished(Result<(), String>) }

pub struct Runtime {
    stop: Option<mpsc::Sender<()>>,
    events: Option<mpsc::Receiver<Event>>,
    worker: Option<thread::JoinHandle<()>>,
    log_rx: Option<mpsc::Receiver<String>>,
    pub connection: Option<Connection>,
    pub status: String,
    pub logs: Vec<String>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self { stop: None, events: None, worker: None, log_rx: None, connection: None,
            status: "No model loaded".into(), logs: Vec::new() }
    }
}

impl Runtime {
    pub fn active(&self) -> bool { self.worker.is_some() }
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
        self.status = "Loading model…".into();
        self.worker = Some(thread::spawn(move || {
            let result = serve(settings, &stop_rx, &events, logs);
            let _ = events.send(Event::Finished(result));
        }));
    }
    pub fn unload(&mut self) {
        self.connection = None;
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
                Some(Ok(Event::Ready(connection))) => {
                    if self.stop.is_some() {
                        self.status = "Model ready".into();
                        self.connection = Some(connection);
                    }
                }
                Some(Ok(Event::Finished(result))) => {
                    self.connection = None;
                    self.stop = None;
                    self.events = None;
                    if let Some(worker) = self.worker.take() { let _ = worker.join(); }
                    self.status = match result { Ok(()) => "No model loaded".into(), Err(e) => e };
                    break;
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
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
    }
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

fn serve(settings: Settings, stop: &mpsc::Receiver<()>, events: &mpsc::Sender<Event>, logs: mpsc::SyncSender<String>) -> Result<(), String> {
    let model = fs::canonicalize(&settings.model_path).map_err(|e| format!("GGUF model: {e}"))?;
    if !model.is_file() || !model.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("gguf")) {
        return Err("Select a GGUF model file".into());
    }
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| format!("Random key: {e}"))?;
    let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = socket.local_addr().map_err(|e| e.to_string())?.port();
    let base = format!("http://127.0.0.1:{port}");
    let exe = Path::new(&settings.executable);
    let exe = if exe.components().count() > 1 {
        fs::canonicalize(exe).map_err(|e| format!("llama-server: {e}"))?
    } else { exe.to_path_buf() };
    let mut cmd = Command::new(&exe);
    cmd.arg("--model").arg(&model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string(),
            "--ctx-size", &settings.context.to_string(),
            "--n-gpu-layers", &settings.gpu_layers.to_string(),
            "--threads", &settings.threads.to_string(),
            "--batch-size", &settings.batch.to_string(),
            "--parallel", "1", "--jinja", "--alias", "agenthera-local"])
        .env("LLAMA_API_KEY", &key)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if settings.flash { cmd.args(["--flash-attn", "on"]); }
    // Do not inherit llama.cpp overrides from the environment.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("LLAMA_ARG_") { cmd.env_remove(name); }
    }
    if exe.is_absolute() { if let Some(parent) = exe.parent() { cmd.current_dir(parent); } }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    drop(socket);
    if stopped(stop) { return Ok(()); }
    let mut process = Process(cmd.spawn().map_err(|e| format!("Cannot start llama-server: {e}"))?);
    if let Some(pipe) = process.0.stdout.take() { capture(pipe, logs.clone(), key.clone()); }
    if let Some(pipe) = process.0.stderr.take() { capture(pipe, logs, key.clone()); }
    let http = ureq::AgentBuilder::new().timeout(Duration::from_secs(2)).redirects(0).build();
    let start = Instant::now();
    let mut ready = false;
    while !stopped(stop) {
        if let Some(code) = process.0.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("llama-server exited ({code}). See runtime logs."));
        }
        if !ready {
            if start.elapsed() > Duration::from_secs(300) { return Err("Model load timed out. See runtime logs.".into()); }
            if http.get(&format!("{base}/health")).call().is_ok() {
                // Check that the server requires our key before trusting the ephemeral port.
                let denied = matches!(http.get(&format!("{base}/v1/models")).call(), Err(ureq::Error::Status(401 | 403, _)));
                if denied {
                    if let Ok(response) = http.get(&format!("{base}/v1/models"))
                        .set("Authorization", &format!("Bearer {key}")).call() {
                        let body: serde_json::Value = serde_json::from_reader(response.into_reader().take(1024 * 1024))
                            .map_err(|e| format!("Model list: {e}"))?;
                        if body["data"][0]["id"].as_str() == Some("agenthera-local") {
                            events.send(Event::Ready(Connection { endpoint: format!("{base}/v1"), model: "agenthera-local".into(), key: key.clone() }))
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
    fn preferences_omit_runtime_secret() {
        let mut prefs = Preferences::default();
        prefs.agent.api_key = Some("private-test-key".into());
        let encoded = serde_json::to_string(&prefs).unwrap();
        assert!(!encoded.contains("private-test-key"));
        assert!(serde_json::from_str::<Preferences>(&encoded).unwrap().agent.api_key.is_none());
    }
}
