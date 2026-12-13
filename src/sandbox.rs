// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Fail closed command isolation by default. Windows host execution is a
//! separate, explicitly approved mode.
use crate::agent::{self, Event};
use std::{
    fs, path::{Path, PathBuf}, process::{Child, Command, ExitStatus, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, mpsc}, thread, time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 100_000;
const OUTPUT_LIMIT: usize = 32_768;

pub fn backend_label() -> &'static str {
    if cfg!(windows) { "Windows Sandbox (isolated VM)" }
    else if cfg!(target_os = "linux") { "Linux Bubblewrap (isolated namespaces)" }
    else { "No supported sandbox backend; commands disabled" }
}
fn redirected(m: &fs::Metadata) -> bool {
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { m.file_type().is_symlink() }
}
pub(crate) fn single_link(path: &Path, metadata: &fs::Metadata) -> Result<bool, String> {
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok(metadata.nlink() == 1)
    }
    #[cfg(windows)] {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
        let _ = metadata;
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: file owns a valid handle throughout the call; info is a
        // writable, correctly sized C structure.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(info.nNumberOfLinks == 1)
    }
    #[cfg(not(any(unix, windows)))] { let _ = (path, metadata); Err("Unsupported platform.".into()) }
}
fn reject_broad_root(root: &Path) -> Result<(), String> {
    if root.parent().is_none() { return Err("Select a project directory, not a filesystem root.".into()); }
    for variable in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "SystemRoot", "ProgramFiles", "ProgramData", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
        if let Some(path) = std::env::var_os(variable).and_then(|p| fs::canonicalize(p).ok()) {
            if path.starts_with(root) || (variable != "HOME" && variable != "USERPROFILE" && root.starts_with(&path)) {
                return Err(format!("Workspace overlaps a protected host directory ({variable})."));
            }
        }
    }
    if let Some(data) = crate::runtime::preferences_path().parent().and_then(|p| p.canonicalize().ok()) {
        if data.starts_with(root) || root.starts_with(&data) { return Err("Workspace overlaps Agenthera's private application data.".into()); }
    }
    #[cfg(target_os = "linux")]
    for path in ["/usr", "/etc", "/proc", "/sys", "/dev", "/run", "/boot", "/var/lib", "/root"] {
        let protected = Path::new(path);
        if root.starts_with(protected) || protected.starts_with(root) { return Err("Workspace overlaps a protected system directory.".into()); }
    }
    Ok(())
}

// A writable shared inode could otherwise modify an external hard link.
// Reject links, reparse points, special files and nested mounts before mapping.
// This is deliberately conservative and is not a defense against concurrent
// hostile host processes replacing files during or after validation.
fn check_workspace(root: &Path, cancel: &AtomicBool) -> Result<(), String> {
    reject_broad_root(root)?;
    if root.canonicalize().ok().as_deref() != Some(root) { return Err("Workspace root changed.".into()); }
    #[cfg(target_os = "linux")]
    {
        // mountinfo escapes spaces, tabs, newlines and backslashes as octal.
        // Reject even same-device bind mounts nested under the selected root.
        let mounts = fs::read_to_string("/proc/self/mountinfo").map_err(|e| format!("Cannot verify workspace mounts: {e}"))?;
        for line in mounts.lines() {
            if let Some(field) = line.split_whitespace().nth(4) {
                let decoded = field.replace(r"\040", " ").replace(r"\011", "\t").replace(r"\012", "\n").replace(r"\134", "\\");
                let mount = Path::new(&decoded);
                if mount != root && mount.starts_with(root) { return Err("Nested host mounts are prohibited inside a sandbox workspace.".into()); }
            }
        }
    }
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0;
    while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Relaxed) { return Err("Command cancelled before sandbox launch.".into()); }
        let metadata = fs::symlink_metadata(&path).map_err(|e| format!("Workspace validation: {e}"))?;
        count += 1;
        if count > MAX_ENTRIES { return Err("Workspace exceeds sandbox preflight limit; select a smaller project.".into()); }
        if redirected(&metadata) { return Err(format!("Workspace contains a symlink or reparse point: {}", agent::display_path(&path))); }
        if metadata.is_dir() {
            for item in fs::read_dir(&path).map_err(|e| e.to_string())? {
                pending.push(item.map_err(|e| e.to_string())?.path());
                if pending.len() > MAX_ENTRIES { return Err("Workspace exceeds sandbox preflight limit.".into()); }
            }
        } else if !metadata.is_file() || !single_link(&path, &metadata)? {
            return Err(format!("Workspace contains a special file or multiply linked file: {}", agent::display_path(&path)));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    root: PathBuf, cwd: PathBuf, launcher: PathBuf, program: PathBuf, identity: Option<PathBuf>,
    args: Vec<String>, writable: bool,
}
impl Plan {
    pub fn new(root: &Path, cwd: &Path, program: &str, args: &[String], writable: bool) -> Result<Self, String> {
        reject_broad_root(root)?;
        if !cwd.starts_with(root) { return Err("Command cwd escapes workspace.".into()); }
        let (launcher, program, identity) = platform_plan(root, cwd, program)?;
        Ok(Self { root: root.to_path_buf(), cwd: cwd.to_path_buf(), launcher, program, identity, args: args.to_vec(), writable })
    }
    pub fn review_path(&self) -> &Path { &self.program }
    pub fn identity_verified(&self) -> bool { self.identity.is_some() }
    pub fn description(&self) -> String {
        format!("{}; workspace {}; network disabled", backend_label(), if self.writable { "read/write" } else { "read only" })
    }
    pub fn revalidate(&self, root: &Path, cwd: &Path, program: &str, args: &[String]) -> Result<bool, String> {
        Ok(*self == Self::new(root, cwd, program, args, self.writable)?)
    }
    pub fn run(&self, timeout: u64, cancel: &AtomicBool, tx: &mpsc::SyncSender<Event>, id: u64, show_desktop: bool) -> Result<String, String> {
        let _ = tx.send(Event::Activity(format!("Validating workspace for {}", self.description())));
        let started = Instant::now();
        check_workspace(&self.root, cancel)?;
        let _ = tx.send(Event::Activity(format!("Workspace validated in {:.1}s; launching sandbox", started.elapsed().as_secs_f64())));
        run_platform(self, Duration::from_secs(timeout.clamp(10, 3600)), cancel, tx, id, show_desktop)
    }
}
fn wait_child(child: &mut Child, timeout: Duration, cancel: &AtomicBool) -> Result<ExitStatus, String> {
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) || start.elapsed() >= timeout {
            let _ = child.kill(); let _ = child.wait();
            return Err(if cancel.load(Ordering::Relaxed) { "Sandbox command cancelled.".into() } else { "Sandbox command timed out.".into() });
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => { let _ = child.kill(); let _ = child.wait(); return Err(e.to_string()); }
        }
    }
}
#[cfg(target_os = "linux")]
fn system_program(path: &Path) -> bool {
    ["/usr/bin", "/usr/sbin", "/bin", "/sbin", "/usr/local/bin", "/usr/local/sbin"].iter().any(|base| path.starts_with(base))
}
#[cfg(target_os = "linux")]
fn platform_plan(root: &Path, cwd: &Path, program: &str) -> Result<(PathBuf, PathBuf, Option<PathBuf>), String> {
    // Never search a workspace or user-controlled PATH for the sandbox launcher.
    let launcher = ["/usr/bin/bwrap", "/bin/bwrap"].iter().map(PathBuf::from)
        .find(|p| p.is_file()).ok_or("Bubblewrap is required. Install the bubblewrap package. Commands are disabled until isolation is available.")?;
    let launcher = launcher.canonicalize().map_err(|e| e.to_string())?;
    if !system_program(&launcher) { return Err("Unexpected Bubblewrap location.".into()); }
    let resolved = agent::resolve_program(root, cwd, program)?;
    let identity = resolved.canonicalize().map_err(|e| e.to_string())?;
    if !identity.starts_with(root) && !(system_program(&identity) && system_program(&resolved)) {
        return Err("Executable is not in the workspace or an exposed system tool directory. Install a system tool or place a portable executable inside the workspace.".into());
    }
    Ok((launcher, resolved, Some(identity)))
}
#[cfg(target_os = "linux")]
fn guest_path(root: &Path, path: &Path) -> PathBuf {
    if let Ok(relative) = path.strip_prefix(root) { Path::new("/workspace").join(relative) } else { path.to_path_buf() }
}
#[cfg(target_os = "linux")]
fn linux_command(plan: &Plan) -> Command {
    let mut cmd = Command::new(&plan.launcher);
    cmd.env_clear().current_dir("/").args([
        "--unshare-user", "--unshare-pid", "--unshare-net", "--unshare-ipc", "--unshare-uts",
        "--disable-userns", "--cap-drop", "ALL", "--die-with-parent", "--new-session",
        "--clearenv", "--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin",
        "--setenv", "HOME", "/home/agenthera", "--setenv", "TMPDIR", "/tmp",
        "--setenv", "LANG", "C.UTF-8", "--proc", "/proc", "--dev", "/dev",
        "--tmpfs", "/tmp", "--dir", "/home/agenthera",
    ]);
    // The guest receives only standard system binaries/libraries, read only.
    // Host /etc, home, /run, sockets and devices are not shared wholesale.
    for dir in ["/usr", "/bin", "/sbin", "/lib", "/lib64"] {
        if Path::new(dir).exists() { cmd.args(["--ro-bind", dir, dir]); }
    }
    if Path::new("/etc/ld.so.cache").is_file() { cmd.args(["--ro-bind", "/etc/ld.so.cache", "/etc/ld.so.cache"]); }
    cmd.arg(if plan.writable { "--bind" } else { "--ro-bind" }).arg(&plan.root).arg("/workspace");
    cmd.arg("--chdir").arg(guest_path(&plan.root, &plan.cwd))
        .arg("--").arg(guest_path(&plan.root, &plan.program)).args(&plan.args);
    cmd
}
#[cfg(target_os = "linux")]
fn run_platform(plan: &Plan, timeout: Duration, cancel: &AtomicBool, tx: &mpsc::SyncSender<Event>, id: u64, _show_desktop: bool) -> Result<String, String> {
    let mut cmd = linux_command(plan);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|e| format!("Cannot launch Bubblewrap: {e}. No host command was executed."))?;
    let stdout = agent::capture(child.stdout.take().ok_or("Missing sandbox stdout.")?, tx.clone(), id, "stdout");
    let stderr = agent::capture(child.stderr.take().ok_or("Missing sandbox stderr.")?, tx.clone(), id, "stderr");
    let exit = wait_child(&mut child, timeout, cancel)?;
    Ok(format!("Exit: {exit}\nIsolation: {}\nWorking directory: {}\nstdout:\n{}\nstderr:\n{}",
        plan.description(), agent::display_path(&plan.cwd),
        stdout.recv_timeout(Duration::from_secs(1)).unwrap_or_else(|_| "[Pipe unavailable]".into()),
        stderr.recv_timeout(Duration::from_secs(1)).unwrap_or_else(|_| "[Pipe unavailable]".into())))
}

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HostPlan {
    root: PathBuf, cwd: PathBuf, program: PathBuf, identity: PathBuf, args: Vec<String>,
}

#[cfg(windows)]
impl HostPlan {
    pub fn new(root: &Path, cwd: &Path, program: &str, args: &[String]) -> Result<Self, String> {
        reject_broad_root(root)?;
        if !cwd.starts_with(root) || cwd.canonicalize().ok().as_deref() != Some(cwd) { return Err("Invalid host command cwd.".into()); }
        let name = program.to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        let mut candidates = Vec::new();
        for base in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].into_iter()
            .filter_map(std::env::var_os).map(PathBuf::from) {
            let paths: &[&str] = match name {
                "bash" | "sh" => &["Git/bin/bash.exe", "Programs/Git/bin/bash.exe"],
                "git" => &["Git/cmd/git.exe", "Programs/Git/cmd/git.exe"],
                "7z" => &["7-Zip/7z.exe"],
                "cmake" => &["CMake/bin/cmake.exe"],
                _ => &[],
            };
            candidates.extend(paths.iter().map(|path| base.join(path)));
        }
        if let Some(drive) = std::env::var_os("SystemDrive") {
            let msys = PathBuf::from(format!(r"{}\msys64", drive.to_string_lossy()));
            if matches!(name, "bash" | "sh") {
                candidates.push(msys.join("usr/bin/bash.exe"));
            } else if matches!(name, "objdump" | "readelf" | "llvm-objdump" | "llvm-readelf" | "nm" | "strings" | "ar" | "ld" | "gcc" | "g++" | "clang" | "cmake" | "ninja" | "make" | "file" | "xxd" | "hexdump" | "pacman") {
                for dir in ["ucrt64/bin", "mingw64/bin", "clang64/bin", "usr/bin"] {
                    candidates.push(msys.join(dir).join(format!("{name}.exe")));
                }
            }
        }
        if matches!(name,"tar"|"curl") {
            if let Some(system) = std::env::var_os("SystemRoot") {
                candidates.push(PathBuf::from(system).join("System32").join(format!("{name}.exe")));
            }
        }
        let executable = candidates.into_iter().find(|p| p.is_file())
            .or_else(|| agent::resolve_program(root, cwd, program).ok())
            .ok_or_else(|| format!("Host executable {program:?} not found. Try an installed alternative, explicit .exe path, or approved package-manager command."))?;
        let identity = executable.canonicalize().map_err(|e| e.to_string())?;
        if !identity.is_file() || !identity.extension().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("exe")) {
            return Err("Host execution requires a native Windows .exe; invoke scripts using Bash or PowerShell.".into());
        }
        Ok(Self { root:root.to_owned(), cwd: cwd.to_owned(), program: executable, identity, args: args.to_vec() })
    }
    pub fn executable_path(&self) -> String { agent::display_path(&self.identity) }
    pub fn description(&self) -> String {
        format!("UNSANDBOXED HOST COMMAND. Runs as your Windows user; may access files outside the workspace, credentials and the network. Approve only if you trust this exact command.\nExecutable: {}\nResolved: {}\nWorking directory: {}\nArguments: {:?}",
            agent::display_path(&self.program), agent::display_path(&self.identity), agent::display_path(&self.cwd), self.args)
    }
    pub fn run(&self, timeout: u64, cancel: &AtomicBool, tx: &mpsc::SyncSender<Event>, id: u64) -> Result<String, String> {
        use std::os::windows::process::CommandExt;
        if cancel.load(Ordering::Relaxed) { return Err("Host command cancelled.".into()); }
        let _ = tx.send(Event::Activity(format!("Running approved host executable {}", agent::display_path(&self.program))));
        let mut command = Command::new(&self.program);
        // Prevent accidental discovery of the application repository when
        // commands run in a nested workspace. This is a default, not a host
        // security boundary: explicitly approved scripts can override it.
        if let Some(parent)=self.root.parent() {
            command.env("GIT_CEILING_DIRECTORIES",agent::display_path(parent));
        }
        for variable in ["GIT_DIR","GIT_WORK_TREE","GIT_COMMON_DIR","GIT_INDEX_FILE"] { command.env_remove(variable); }
        // Git Bash/MSYS login profiles can otherwise change the current directory.
        command.env("CHERE_INVOKING","1");
        if self.program.file_name().is_some_and(|name|matches!(name.to_string_lossy().to_ascii_lowercase().as_str(),"bash.exe"|"sh.exe")) {
            command.env_remove("BASH_ENV").env_remove("ENV");
        }
        command.current_dir(agent::display_path(&self.cwd)).args(&self.args).stdin(Stdio::null())
            .stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(0x08000000);
        let mut child = command.spawn().map_err(|e| format!("Cannot launch host command: {e}"))?;
        let stdout = agent::capture(child.stdout.take().ok_or("Missing host stdout")?, tx.clone(), id, "stdout");
        let stderr = agent::capture(child.stderr.take().ok_or("Missing host stderr")?, tx.clone(), id, "stderr");
        let started = Instant::now();
        let timeout = Duration::from_secs(timeout.clamp(10, 3600));
        let exit = loop {
            if cancel.load(Ordering::Relaxed) || started.elapsed() >= timeout {
                // Best effort tree termination; detached processes may survive.
                if let Some(system) = std::env::var_os("SystemRoot") {
                    if let Ok(mut killer) = Command::new(PathBuf::from(system).join("System32/taskkill.exe"))
                        .args(["/PID", &child.id().to_string(), "/T", "/F"]).stdin(Stdio::null())
                        .stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x08000000).spawn() {
                        let _ = wait_child(&mut killer, Duration::from_secs(5), &AtomicBool::new(false));
                    }
                }
                let _ = child.kill(); let _ = child.wait();
                return Err("Host command cancelled or timed out; process-tree termination attempted. Detached children may remain.".into());
            }
            match child.try_wait() {
                Ok(Some(exit)) => break exit,
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(error) => { let _ = child.kill(); let _ = child.wait(); return Err(error.to_string()); }
            }
        };
        Ok(format!("Exit: {exit}\nIsolation: none (explicitly approved Windows host)\nWorking directory: {}\nstdout:\n{}\nstderr:\n{}",
            agent::display_path(&self.cwd), stdout.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| "[Output pipe still open]".into()),
            stderr.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| "[Output pipe still open]".into())))
    }
}

#[cfg(windows)]
fn platform_plan(root: &Path, cwd: &Path, program: &str) -> Result<(PathBuf, PathBuf, Option<PathBuf>), String> {
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable.")?;
    let system32 = PathBuf::from(system).join("System32").join("wsb.exe");
    let alias = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Microsoft/WindowsApps/wsb.exe"));
    let launcher = std::iter::once(system32).chain(alias).find(|p| p.is_file())
        .ok_or("Windows Sandbox CLI (wsb.exe) is required. Enable Windows Sandbox on Windows 11 24H2 or newer and update its client. No host execution fallback exists.")?;
    if program.is_empty() { return Err("Executable is empty.".into()); }
    // Never execute a host installation by name. Bare names resolve only to
    // a fixed guest system directory; project binaries must be explicit.
    let guest = if program.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) && !program.starts_with('.') && !program.contains("..") {
        let name = if program.to_ascii_lowercase().ends_with(".exe") { program.to_owned() }
            else if program.contains('.') { return Err("Use an explicit workspace-relative .exe path.".into()); }
            else { format!("{program}.exe") };
        agent::validate_path_components(Path::new(&name))?;
        let system = Path::new(r"C:\Windows\System32");
        if name.eq_ignore_ascii_case("powershell.exe") {
            system.join(r"WindowsPowerShell\v1.0\powershell.exe")
        } else {
            system.join(name)
        }
    } else {
        let resolved = agent::resolve_program(root, cwd, program)?;
        let rel = resolved.strip_prefix(root).map_err(|_| "Only explicit executables inside the workspace are allowed in Windows Sandbox.")?;
        if !resolved.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("exe")) {
            return Err("Windows Sandbox requires a native .exe executable; invoke scripts using a guest interpreter.".into());
        }
        Path::new(r"C:\AgentheraWorkspace").join(rel)
    };
    // Guest identity cannot be attested from host PATH. Require manual approval.
    Ok((launcher, guest, None))
}
#[cfg(windows)]
mod windows {
    use super::*;
    use std::{io::{Read, Seek, SeekFrom}, os::windows::process::CommandExt};
    const CONTROL: &str = r"C:\AgentheraControl";
    const RESULTS: &str = r"C:\AgentheraResults";
    fn xml(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
    }
    fn mapping(host: &Path, guest: &str, readonly: bool) -> Result<String, String> {
        let host = agent::display_path(host);
        if host.contains('%') || host.chars().any(char::is_control) {
            return Err("Sandbox host path contains unsupported environment or control characters.".into());
        }
        Ok(format!("<MappedFolder><HostFolder>{}</HostFolder><SandboxFolder>{}</SandboxFolder><ReadOnly>{readonly}</ReadOnly></MappedFolder>", xml(&host), xml(guest)))
    }
    fn config(plan: &Plan, control: &Path, results: &Path) -> Result<String, String> {
        Ok(format!("<Configuration><Networking>Disable</Networking><vGPU>Disable</vGPU><AudioInput>Disable</AudioInput><VideoInput>Disable</VideoInput><ClipboardRedirection>Disable</ClipboardRedirection><PrinterRedirection>Disable</PrinterRedirection><ProtectedClient>Enable</ProtectedClient><MemoryInMB>2048</MemoryInMB><MappedFolders>{}{}{}</MappedFolders></Configuration>",
            mapping(&plan.root, r"C:\AgentheraWorkspace", !plan.writable)?, mapping(control, CONTROL, true)?, mapping(results, RESULTS, false)?))
    }
    // Standard Windows command-line argument quoting for CreateProcess.
    fn quote(arg: &str) -> String {
        let mut result = String::from("\"");
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '\\' { slashes += 1; continue; }
            result.extend(std::iter::repeat_n('\\', slashes * if c == '"' { 2 } else { 1 } + usize::from(c == '"')));
            result.push(c); slashes = 0;
        }
        result.extend(std::iter::repeat_n('\\', slashes * 2)); result.push('"'); result
    }
    fn control_command(launcher: &Path) -> Command {
        let mut command = Command::new(launcher);
        // Keep host working directory away from model-controlled project DLLs.
        command.current_dir(launcher.parent().unwrap_or(Path::new(r"C:\Windows\System32")))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x08000000);
        command
    }
    struct Vm { launcher: PathBuf, id: String, stopped: bool }
    impl Vm {
        fn stop(&mut self) -> Result<(), String> {
            if self.stopped { return Ok(()); }
            let mut child = control_command(&self.launcher).args(["stop", "--id", &self.id]).spawn().map_err(|e| e.to_string())?;
            let status = wait_child(&mut child, Duration::from_secs(30), &AtomicBool::new(false))?;
            if !status.success() { return Err(format!("Windows Sandbox stop failed for session {}: {status}. Stop that session manually using wsb.", self.id)); }
            self.stopped = true; Ok(())
        }
    }
    impl Drop for Vm { fn drop(&mut self) { if !self.stopped { let _ = self.stop(); } } }
    fn session_id() -> String {
        let s = crate::history::new_id();
        format!("{}-{}-{}-{}-{}", &s[..8], &s[8..12], &s[12..16], &s[16..20], &s[20..])
    }
    // Pin the output file handles before giving the guest access to the relay.
    // Never reopen guest-selected paths. A renamed/replaced relay file cannot
    // redirect reads to unrelated host files. Limit retained output per stream.
    fn relay_read(file: &mut fs::File, bytes: &mut Vec<u8>) -> Result<(), String> {
        file.seek(SeekFrom::Start(bytes.len() as u64)).map_err(|e| e.to_string())?;
        let limit = OUTPUT_LIMIT.saturating_sub(bytes.len());
        file.take(limit as u64).read_to_end(bytes).map_err(|e| e.to_string())?;
        Ok(())
    }
    fn guest_exit(file: &mut fs::File) -> Result<Option<i32>, String> {
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(32).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.is_empty() { return Ok(None); }
        if !bytes.ends_with(b"\n") {
            if bytes.len() < 32 { return Ok(None); }
            return Err("Invalid guest completion record.".into());
        }
        let value = std::str::from_utf8(&bytes[..bytes.len()-1]).map_err(|_| "Invalid guest completion encoding.")?;
        let code = value.parse::<i32>().map_err(|_| "Invalid guest exit code.")?;
        if code.to_string() != value { return Err("Invalid guest completion record.".into()); }
        Ok(Some(code))
    }
    // Fixed guest bootstrap. It never interprets model arguments as PowerShell
    // source. The VM writes only bounded output into a dedicated relay folder.
    const SCRIPT: &str = include_str!("sandbox_guest.ps1");
    pub(super) fn run(plan: &Plan, timeout: Duration, cancel: &AtomicBool, tx: &mpsc::SyncSender<Event>, id: u64, show_desktop: bool) -> Result<String, String> {
        let temp = std::env::temp_dir().canonicalize().map_err(|e| e.to_string())?;
        let relay = temp.join(format!("agenthera-sandbox-{}", crate::history::new_id()));
        if relay.starts_with(&plan.root) { return Err("Sandbox control directory overlaps the workspace.".into()); }
        fs::create_dir(&relay).map_err(|e| e.to_string())?;
        let control = relay.join("control"); let results = relay.join("results");
        fs::create_dir(&control).map_err(|e| e.to_string())?;
        fs::create_dir(&results).map_err(|e| e.to_string())?;
        let cwd = Path::new(r"C:\AgentheraWorkspace").join(plan.cwd.strip_prefix(&plan.root).map_err(|_| "Invalid sandbox cwd.")?);
        let request = serde_json::json!({"program": plan.program, "cwd": cwd, "arguments": plan.args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")});
        fs::write(control.join("run.ps1"), SCRIPT).map_err(|e| e.to_string())?;
        fs::write(control.join("request.json"), serde_json::to_vec(&request).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut output_files = [
            fs::OpenOptions::new().read(true).write(true).create_new(true).open(results.join("stdout.bin")).map_err(|e| e.to_string())?,
            fs::OpenOptions::new().read(true).write(true).create_new(true).open(results.join("stderr.bin")).map_err(|e| e.to_string())?,
        ];
        let mut status_file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(results.join("status.bin")).map_err(|e| e.to_string())?;
        let mut output = [Vec::new(), Vec::new()];
        let xml = config(plan, &control, &results)?;
        let mut vm = Vm { launcher: plan.launcher.clone(), id: session_id(), stopped: false };
        let _ = tx.send(Event::Activity(format!("Starting isolated Windows Sandbox session {}", vm.id)));
        let _ = tx.send(Event::ToolOutput { id, text: format!("[sandbox startup] Session: {}\nLauncher: {}\nGuest executable: {}\nWorkspace: {}\nMemory: 2048 MiB; network disabled; timeout: {}s\n", vm.id, agent::display_path(&vm.launcher), agent::display_path(&plan.program), agent::display_path(&plan.root), timeout.as_secs()), at: Instant::now() });
        let start = Instant::now();
        let operation = (|| {
            let mut launch = control_command(&vm.launcher).args(["start", "--id", &vm.id, "--config", &xml])
                .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
                .map_err(|e| format!("Cannot start Windows Sandbox: {e}"))?;
            let startup_out = agent::capture(launch.stdout.take().ok_or("Missing launcher stdout")?, tx.clone(), id, "sandbox start stdout");
            let startup_err = agent::capture(launch.stderr.take().ok_or("Missing launcher stderr")?, tx.clone(), id, "sandbox start stderr");
            let mut heartbeat = Instant::now();
            let boot = loop {
                if cancel.load(Ordering::Relaxed) || start.elapsed() >= timeout {
                    let _ = launch.kill(); let _ = launch.wait();
                    let diagnostic = startup_err.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
                    return Err(format!("Windows Sandbox startup {} after {:.1}s. Session: {}. Launcher diagnostics: {diagnostic}",
                        if cancel.load(Ordering::Relaxed) { "cancelled" } else { "timed out" }, start.elapsed().as_secs_f64(), vm.id));
                }
                match launch.try_wait() {
                    Ok(Some(exit)) => break exit,
                    Ok(None) => {},
                    Err(e) => { let _ = launch.kill(); let _ = launch.wait(); return Err(format!("Cannot poll sandbox launcher: {e}")); }
                }
                if heartbeat.elapsed() >= Duration::from_secs(5) {
                    let text = format!("Sandbox startup: {:.0}/{}s elapsed; waiting for wsb start (PID {})", start.elapsed().as_secs_f64(), timeout.as_secs(), launch.id());
                    let _ = tx.send(Event::Activity(text.clone()));
                    let _ = tx.send(Event::ToolOutput { id, text: format!("[sandbox] {text}\n"), at: Instant::now() });
                    heartbeat = Instant::now();
                }
                thread::sleep(Duration::from_millis(100));
            };
            let out = startup_out.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
            let err = startup_err.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
            if !boot.success() { return Err(format!("Windows Sandbox initialization failed: {boot}. Session: {}. stdout: {out} stderr: {err}", vm.id)); }
            let ready = format!("Sandbox ready in {:.1}s; session {}", start.elapsed().as_secs_f64(), vm.id);
            let _ = tx.send(Event::Activity(ready.clone()));
            let _ = tx.send(Event::ToolOutput { id, text: format!("[sandbox] {ready}\n"), at: Instant::now() });
            if cancel.load(Ordering::Relaxed) { return Err("Sandbox command cancelled.".into()); }
            if show_desktop {
                // Only the trusted controller receives the runtime-generated ID.
                // This opens the actual remote desktop, not a host screen capture.
                match control_command(&vm.launcher).args(["connect", "--id", &vm.id]).spawn() {
                    Ok(mut viewer) => {
                        let _ = tx.send(Event::ToolOutput { id, text: "[sandbox] Opening live desktop window. System commands remain headless; see streamed output below.\n".into(), at: Instant::now() });
                        thread::spawn(move || { let _ = viewer.wait(); });
                    }
                    Err(error) => { let _ = tx.send(Event::ToolOutput { id, text: format!("[sandbox] Cannot open live desktop: {error}\n"), at: Instant::now() }); }
                }
            }
            let remaining = timeout.checked_sub(start.elapsed()).ok_or("Sandbox startup exceeded the command timeout.")?;
            let _ = tx.send(Event::Activity(format!("Running guest command: {}", agent::display_path(&plan.program))));
            let mut child = control_command(&vm.launcher).args(["exec", "--id", &vm.id, "--run-as", "System", "--command",
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File C:\AgentheraControl\run.ps1"]).spawn()
                .map_err(|e| format!("Cannot execute inside Windows Sandbox: {e}"))?;
            let began = Instant::now();
            let mut heartbeat = Instant::now();
            let mut launcher_exit = None;
            let exit = loop {
                if cancel.load(Ordering::Relaxed) || began.elapsed() >= remaining {
                    let _ = child.kill(); let _ = child.wait();
                    return Err(if cancel.load(Ordering::Relaxed) { "Sandbox command cancelled.".into() }
                        else { format!("Sandbox timed out waiting for guest completion (launcher: {}). No successful exit was verified.",
                            launcher_exit.map_or_else(|| "still running".into(), |s: ExitStatus| s.to_string())) });
                }
                for i in 0..2 {
                    let before = output[i].len();
                    if relay_read(&mut output_files[i], &mut output[i]).is_ok() && output[i].len() > before {
                        let _ = tx.send(Event::ToolOutput { id, text: String::from_utf8_lossy(&output[i][before..]).into_owned(), at: Instant::now() });
                    }
                }
                // wsb exec can finish before the actual guest process. Its
                // status alone is never evidence that the command succeeded.
                if launcher_exit.is_none() {
                    match child.try_wait() {
                        Ok(exit) => launcher_exit = exit,
                        Err(e) => { let _ = child.kill(); let _ = child.wait(); return Err(e.to_string()); }
                    }
                }
                match guest_exit(&mut status_file) {
                    Ok(Some(code)) => {
                        if launcher_exit.is_none() { let _ = child.kill(); let _ = child.wait(); }
                        break code;
                    }
                    Ok(None) => {}
                    Err(e) => { let _ = child.kill(); let _ = child.wait(); return Err(e); }
                }
                if launcher_exit.is_some_and(|s| !s.success()) {
                    return Err(format!("Windows Sandbox exec failed ({}); no guest completion record was received.", launcher_exit.unwrap()));
                }
                if heartbeat.elapsed() >= Duration::from_secs(5) {
                    let _ = tx.send(Event::Activity(format!("Guest running: {:.0}/{}s; stdout {} B, stderr {} B; awaiting exit record", began.elapsed().as_secs_f64(), remaining.as_secs(), output[0].len(), output[1].len())));
                    heartbeat = Instant::now();
                }
                thread::sleep(Duration::from_millis(150));
            };
            Ok(exit)
        })();
        let _ = tx.send(Event::Activity(format!("Stopping sandbox session {}", vm.id)));
        let stopped = vm.stop();
        if let Err(error) = stopped { return Err(format!("{error}\nThe sandbox relay is retained at {}. No further host command was executed.", agent::display_path(&relay))); }
        let _ = tx.send(Event::ToolOutput { id, text: format!("[sandbox] Session stopped; total {:.1}s\n", start.elapsed().as_secs_f64()), at: Instant::now() });
        let result = operation.and_then(|exit| {
            // Read the final pinned streams from their start. A guest error
            // may have replaced earlier partial stderr with its diagnostic.
            for i in 0..2 {
                output[i].clear();
                relay_read(&mut output_files[i], &mut output[i])?;
            }
            let stdout = &output[0];
            let stderr = &output[1];
            Ok(format!("Exit: exit code: {exit}\nIsolation: {}\nWorking directory: {}\nGuest executable: {}\nstdout:\n{}\nstderr:\n{}", plan.description(),
                agent::display_path(&plan.cwd), agent::display_path(&plan.program), String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr)))
        });
        drop(output_files);
        drop(status_file);
        // Do not recurse over guest-controlled output directories. Delete only
        // known regular files; leave unexpected contents for inspection.
        for (dir, names) in [(&control, &["run.ps1", "request.json"][..]), (&results, &["stdout.bin", "stderr.bin", "status.bin"][..])] {
            if dir.canonicalize().ok().as_deref() == Some(dir.as_path()) {
                for name in names {
                    let path = dir.join(name);
                    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !redirected(&m)) { let _ = fs::remove_file(path); }
                }
                let _ = fs::remove_dir(dir);
            }
        }
        let _ = fs::remove_dir(&relay);
        result
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn guest_completion_requires_a_complete_exit_record() {
            let path = std::env::temp_dir().join(format!("agenthera-status-{}", crate::history::new_id()));
            let mut file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
            assert_eq!(guest_exit(&mut file).unwrap(), None);
            fs::write(&path, b"7").unwrap();
            assert_eq!(guest_exit(&mut file).unwrap(), None);
            fs::write(&path, b"7\n").unwrap();
            assert_eq!(guest_exit(&mut file).unwrap(), Some(7));
            fs::write(&path, b"0\n").unwrap();
            assert_eq!(guest_exit(&mut file).unwrap(), Some(0));
            fs::write(&path, b"fake\n").unwrap();
            assert!(guest_exit(&mut file).is_err());
            drop(file);
            fs::remove_file(path).unwrap();
        }
        #[test]
        fn argument_quoting_and_xml_escaping() {
            assert_eq!(quote(""), "\"\"");
            assert_eq!(quote("a b"), "\"a b\"");
            assert_eq!(quote("a\"b"), "\"a\\\"b\"");
            assert_eq!(quote("a\\"), "\"a\\\\\"");
            assert_eq!(xml("a<&\""), "a&lt;&amp;&quot;");
        }
    }
}
#[cfg(windows)]
fn run_platform(plan: &Plan, timeout: Duration, cancel: &AtomicBool, tx: &mpsc::SyncSender<Event>, id: u64, show_desktop: bool) -> Result<String, String> {
    windows::run(plan, timeout, cancel, tx, id, show_desktop)
}
#[cfg(not(any(windows, target_os = "linux")))]
fn platform_plan(_: &Path, _: &Path, _: &str) -> Result<(PathBuf, PathBuf, Option<PathBuf>), String> {
    Err("No operating system sandbox backend on this platform. Commands are disabled.".into())
}
#[cfg(not(any(windows, target_os = "linux")))]
fn run_platform(_: &Plan, _: Duration, _: &AtomicBool, _: &mpsc::SyncSender<Event>, _: u64, _: bool) -> Result<String, String> {
    Err("No supported sandbox backend.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    #[ignore = "Requires Windows Sandbox and its CLI"]
    fn guest_powershell_smoke() {
        let dir = std::env::current_dir().unwrap().join(format!("agenthera-guest-{}", crate::history::new_id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let args = ["-NoProfile", "-NonInteractive", "-Command", "Write-Output 'guest ready'"].map(String::from);
        let plan = Plan::new(&root, &root, "powershell", &args, false).unwrap();
        let (tx, _rx) = mpsc::sync_channel(32);
        let result = plan.run(90, &AtomicBool::new(false), &tx, 1, false);
        fs::remove_dir(&root).unwrap();
        let output = result.unwrap();
        assert!(output.starts_with("Exit: exit code: 0\n") && output.contains("guest ready"), "{output}");
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "Requires Windows Sandbox and its CLI"]
    fn guest_nonzero_exit_is_not_reported_as_success() {
        let dir = std::env::current_dir().unwrap().join(format!("agenthera-guest-{}", crate::history::new_id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let args = [ "-NoProfile", "-NonInteractive", "-Command", "exit 7" ].map(String::from);
        let plan = Plan::new(&root, &root, "powershell", &args, false).unwrap();
        let (tx, _rx) = mpsc::sync_channel(32);
        let result = plan.run(90, &AtomicBool::new(false), &tx, 1, false);
        fs::remove_dir(&root).unwrap();
        let output = result.unwrap();
        assert!(output.starts_with("Exit: exit code: 7\n"), "{output}");
    }

    #[test]
    fn workspace_preflight_rejects_hard_links() {
        let dir = std::env::current_dir().unwrap().join(format!("agenthera-sandbox-test-{}", crate::history::new_id()));
        let root = dir.join("workspace");
        fs::create_dir_all(&root).unwrap();
        fs::write(dir.join("external"), b"untouched").unwrap();
        let root = root.canonicalize().unwrap();
        fs::hard_link(dir.join("external"), root.join("linked")).unwrap();
        assert!(check_workspace(&root, &AtomicBool::new(false)).is_err());
        fs::remove_file(root.join("linked")).unwrap();
        fs::write(root.join("regular"), b"ok").unwrap();
        assert!(check_workspace(&root, &AtomicBool::new(false)).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_plan_has_no_host_root_or_network_share() {
        let plan = Plan { root: "/tmp/project".into(), cwd: "/tmp/project/src".into(), launcher: "/usr/bin/bwrap".into(),
            program: "/usr/bin/printf".into(), identity: Some("/usr/bin/printf".into()), args: vec!["ok".into()], writable: true };
        let command = linux_command(&plan);
        let args: Vec<_> = command.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert!(args.contains(&"--unshare-net".into()));
        assert!(args.contains(&"--die-with-parent".into()));
        assert!(args.windows(3).any(|a| a[0] == "--bind" && a[1] == "/tmp/project" && a[2] == "/workspace"));
        assert!(args.windows(2).any(|a| a[0] == "--chdir" && a[1] == "/workspace/src"));
        assert!(!args.iter().any(|a| a == "--share-net" || a == "--unshare-user-try"));
    }
}
