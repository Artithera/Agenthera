// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Linux command isolation and explicitly approved native Windows execution.
use crate::agent::{self, Event};
use std::{
    fs, path::{Path, PathBuf}, process::{Child, Command, ExitStatus, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, mpsc}, thread, time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 100_000;

pub fn backend_label() -> &'static str {
    if cfg!(windows) { "Native Windows commands (manual approval; no process isolation)" }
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
    tool_dirs: Vec<PathBuf>, cache_root: Option<PathBuf>,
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
                "wget" => &["Git/usr/bin/wget.exe", "Programs/Git/usr/bin/wget.exe"],
                "gh" => &["GitHub CLI/gh.exe"],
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
            } else if matches!(name, "objdump" | "readelf" | "llvm-objdump" | "llvm-readelf" | "nm" | "strings" | "ar" | "ld" | "gcc" | "g++" | "clang" | "cmake" | "ninja" | "make" | "file" | "xxd" | "hexdump" | "pacman" | "wget") {
                for dir in ["ucrt64/bin", "mingw64/bin", "clang64/bin", "usr/bin"] {
                    candidates.push(msys.join(dir).join(format!("{name}.exe")));
                }
            }
        }
        if let Some(system)=std::env::var_os("SystemRoot") {
            let system32=PathBuf::from(system).join("System32");
            match name {
                "powershell"=>candidates.push(system32.join("WindowsPowerShell/v1.0/powershell.exe")),
                "cmd"|"where"|"tar"|"curl"|"msiexec"=>candidates.push(system32.join(format!("{name}.exe"))),
                _=>{}
            }
        }
        if name=="choco" {
            for base in ["ChocolateyInstall","ProgramData"].into_iter().filter_map(std::env::var_os).map(PathBuf::from) {
                candidates.push(base.join("bin/choco.exe"));
                candidates.push(base.join("chocolatey/bin/choco.exe"));
            }
        }
        if name=="vswhere" {
            if let Some(base)=std::env::var_os("ProgramFiles(x86)") {
                candidates.push(PathBuf::from(base).join("Microsoft Visual Studio/Installer/vswhere.exe"));
            }
        }
        if matches!(name,"cmake"|"ninja") {
            for base in ["ProgramFiles","ProgramFiles(x86)"].into_iter().filter_map(std::env::var_os).map(PathBuf::from) {
                let vs=base.join("Microsoft Visual Studio");
                for version in ["2022","18","2019"] {
                    for edition in ["BuildTools","Community","Professional","Enterprise","Preview"] {
                        let bin=vs.join(version).join(edition).join("Common7/IDE/CommonExtensions/Microsoft/CMake");
                        candidates.push(if name=="cmake" {bin.join("CMake/bin/cmake.exe")} else {bin.join("Ninja/ninja.exe")});
                    }
                }
            }
        }
        let executable = if Path::new(program).is_absolute() || program.contains(['/', '\\']) || program.starts_with('.') {
            // Preserve the exact searched path and cwd diagnostic.
            agent::resolve_program(root,cwd,program)?
        } else {
            candidates.into_iter().find(|p| p.is_file())
                .or_else(|| agent::resolve_program(root, cwd, program).ok())
                .or_else(|| crate::dependencies::cached_program(program))
                .ok_or_else(|| format!("Host executable {program:?} not found. Use discover_tools; project binaries require an explicit path relative to cwd."))?
        };
        let identity = executable.canonicalize().map_err(|e| e.to_string())?;
        if !identity.is_file() || !identity.extension().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("exe")) {
            return Err("Host execution requires a native Windows .exe; invoke scripts using Bash or PowerShell.".into());
        }
        Ok(Self { root:root.to_owned(), cwd: cwd.to_owned(), program: executable, identity, args: args.to_vec(),
            tool_dirs:crate::dependencies::cached_dirs(), cache_root:crate::dependencies::cache_root().ok() })
    }
    pub fn executable_path(&self) -> String { agent::display_path(&self.identity) }
    pub fn description(&self) -> String {
        format!("UNSANDBOXED HOST COMMAND. Runs as your Windows user; may access files outside the workspace, credentials and the network. Approve only if you trust this exact command.\nExecutable: {}\nResolved: {}\nWorking directory: {}\nArguments: {:?}\nAdditional PATH directories: {:?}\nChild Git configuration: core.longpaths=true (process scope only, when environment permits).",
            agent::display_path(&self.program), agent::display_path(&self.identity), agent::display_path(&self.cwd), self.args,self.tool_dirs)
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
        // Windows nested builds can exceed MAX_PATH in Git checkout. Apply
        // Git's supported long-path setting only to this child process tree,
        // preserving existing environment configuration and user Git files.
        if let Ok(count)=std::env::var("GIT_CONFIG_COUNT").unwrap_or_else(|_|"0".into()).parse::<usize>() {
            if count<1024 {
                command.env("GIT_CONFIG_COUNT",(count+1).to_string())
                    .env(format!("GIT_CONFIG_KEY_{count}"),"core.longpaths")
                    .env(format!("GIT_CONFIG_VALUE_{count}"),"true");
            }
        }
        // Git Bash/MSYS login profiles can otherwise change the current directory.
        command.env("CHERE_INVOKING","1");
        let mut paths=std::env::var_os("PATH").map(|p|std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
        for dir in &self.tool_dirs {
            let dir=PathBuf::from(agent::display_path(dir));
            if !paths.contains(&dir) {paths.push(dir);}
        }
        if let Some(root)=&self.cache_root {command.env("AGENTHERA_TOOL_CACHE",agent::display_path(root));}
        if let Ok(path)=std::env::join_paths(paths) {command.env("PATH",path);}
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

#[cfg(not(target_os = "linux"))]
fn platform_plan(_: &Path, _: &Path, _: &str) -> Result<(PathBuf, PathBuf, Option<PathBuf>), String> {
    Err("No isolated command backend on this platform. Windows commands use explicit native approval.".into())
}
#[cfg(not(target_os = "linux"))]
fn run_platform(_: &Plan, _: Duration, _: &AtomicBool, _: &mpsc::SyncSender<Event>, _: u64, _: bool) -> Result<String, String> {
    Err("No supported sandbox backend.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn native_powershell_reports_actual_workspace_and_exit() {
        let dir=std::env::current_dir().unwrap().join(format!("agenthera-native-smoke-{}",crate::history::new_id()));
        fs::create_dir(&dir).unwrap();
        let root=dir.canonicalize().unwrap();
        fs::write(root.join("native-marker.txt"),b"workspace marker").unwrap();
        let args=["-NoProfile","-NonInteractive","-Command","Get-Content -LiteralPath native-marker.txt; exit 7"].map(String::from);
        let plan=HostPlan::new(&root,&root,"powershell",&args).unwrap();
        let (tx,_rx)=mpsc::sync_channel(64);
        let output=plan.run(30,&AtomicBool::new(false),&tx,1).unwrap();
        assert!(output.starts_with("Exit: exit code: 7\n") && output.contains("workspace marker"),"{output}");
        assert!(platform_plan(&root,&root,"powershell").is_err());
        fs::remove_dir_all(dir).unwrap();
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
