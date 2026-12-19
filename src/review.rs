// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Local policy review. Model output cannot change the user's approval settings.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub workspace_edits: bool,
    pub accept_reviewer: bool,
    pub rust_commands: bool,
    pub trusted_builds: bool,
    pub low_risk_commands: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, workspace_edits: false, accept_reviewer: false, rust_commands: false, trusted_builds: false, low_risk_commands: true }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allow(&'static str),
    Ask(&'static str),
}

pub(crate) fn sensitive_read(path: &Path) -> bool {
    path.components().any(|part| {
        let Component::Normal(name) = part else { return false; };
        let name = name.to_string_lossy().to_ascii_lowercase();
        name == ".env" || name.starts_with(".env.") ||
            matches!(name.as_str(), ".ssh" | ".gnupg" | ".aws" | ".agenthera" | ".netrc" | ".npmrc" | ".pypirc" | "credentials" | "secrets" | "keys" | "id_rsa" | "id_ed25519" | "id_ecdsa") ||
            ["credential", "password", "private_key", "api_key", "secret"].iter().any(|term| name.contains(term)) ||
            [".pem", ".key", ".pfx", ".p12", ".kdbx"].iter().any(|ext| name.ends_with(ext))
    })
}

// The workspace-local Agenthera state directory is readable without a prompt.
// The caller must pass the canonical path relative to the already validated
// workspace root so symlinks and traversal cannot use this exception to escape.
fn workspace_agenthera_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Normal(name)) if name.to_string_lossy().eq_ignore_ascii_case(".agenthera")
    )
}

pub(crate) fn sensitive_read_requires_approval(requested: &Path, canonical_relative: &Path) -> bool {
    !workspace_agenthera_path(canonical_relative)
        && (sensitive_read(requested) || sensitive_read(canonical_relative))
}

fn ordinary_source(path: &Path) -> bool {
    // Only ordinary source and documentation files. Config, scripts, hooks, secrets,
    // and hidden directories are deliberately excluded from automatic writes.
    if path.components().any(|part| match part {
        Component::Normal(name) => {
            let name = name.to_string_lossy().to_ascii_lowercase();
            name.starts_with('.') || name.contains(':') ||
                matches!(name.as_str(), "target" | "node_modules" | "vendor" | "runtime" | "models" |
                    "build.rs" | "secrets" | "credentials" | "keys")
        }
        Component::CurDir => false,
        _ => true,
    }) { return false; }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false; };
    let lower = name.to_ascii_lowercase();
    if ["secret", "credential", "password", "token", "private_key", "api_key"].iter().any(|s| lower.contains(s)) {
        return false;
    }
    matches!(path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some("rs" | "md" | "txt" | "html" | "css"))
}

pub fn write(settings: Settings, path: &Path) -> Decision {
    if !settings.enabled { return Decision::Ask("Manual approval mode"); }
    if !settings.workspace_edits { return Decision::Ask("Automatic workspace edits are disabled"); }
    if ordinary_source(path) { Decision::Allow("Ordinary workspace source or documentation edit") }
    else { Decision::Ask("Sensitive, configuration, executable or unclassified file") }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk { Low, Moderate, High, Critical, Unknown }
impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low", Self::Moderate => "Moderate", Self::High => "High",
            Self::Critical => "Critical", Self::Unknown => "Unknown",
        }
    }
}

#[derive(Debug)]
pub struct Assessment {
    pub risk: Risk,
    pub reason: &'static str,
    pub auto_approved: bool,
    pub executable: Option<String>,
}

fn name(program: &str) -> String {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    file.strip_suffix(".exe").unwrap_or(&file).to_owned()
}

fn bare(program: &str) -> bool {
    !program.is_empty() && program.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !program.starts_with('.') && !program.contains("..")
        && (program.rsplit_once('.').is_none() || program.to_ascii_lowercase().ends_with(".exe"))
}

// Do not automatically launch executables found through the current directory or
// a workspace-controlled PATH entry. Run the resolved absolute path instead.
pub(crate) fn installed_program(root: &Path, program: &str) -> Option<String> {
    installed_program_in(root, program, std::env::split_paths(&std::env::var_os("PATH")?))
}

fn installed_program_in(root: &Path, program: &str, dirs: impl IntoIterator<Item = std::path::PathBuf>) -> Option<String> {
    if !bare(program) { return None; }
    let executable = if cfg!(windows) && !program.to_ascii_lowercase().ends_with(".exe") {
        format!("{program}.exe")
    } else { program.to_owned() };
    for dir in dirs {
        if !dir.is_absolute() || dir.starts_with(root) { continue; }
        let Ok(dir) = dir.canonicalize() else { continue; };
        if dir.starts_with(root) { continue; }
        let invocation = dir.join(&executable);
        let Ok(path) = invocation.canonicalize() else { continue; };
        if path.starts_with(root) || !path.is_file() { continue; }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let Ok(metadata) = path.metadata() else { continue; };
            if metadata.permissions().mode() & 0o111 == 0 { continue; }
        }
        // Rustup proxies, BusyBox and other multicall tools dispatch by the
        // original executable name. Validate the canonical target but invoke
        // the original absolute filename, not the symlink's target.
        if let Some(path) = invocation.to_str() { return Some(path.to_owned()); }
    }
    None
}

fn outside_scope(root: &Path, cwd: &Path, arg: &str) -> bool {
    let value = if arg.starts_with('-') { arg.split_once('=').map(|(_, v)| v).unwrap_or(arg) } else { arg };
    let path = Path::new(value);
    if path.components().any(|c| c == Component::ParentDir) || value.split(['/', '\\']).any(|c| c == "..") { return true; }
    if path.is_absolute() || value.starts_with('\\') || value.as_bytes().get(1) == Some(&b':') {
        return !path.canonicalize().is_ok_and(|p| p.starts_with(root));
    }
    // Relative path symlinks/junctions must not resolve outside the workspace.
    // Check the closest existing ancestor as well, including new paths beneath a link.
    let candidate = cwd.join(path);
    candidate.ancestors().find_map(|p| p.canonicalize().ok()).is_some_and(|p| !p.starts_with(root))
}

fn classify(root: &Path, cwd: &Path, program: &str, args: &[String]) -> (Risk, &'static str, bool) {
    let name = name(program);
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let lower: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let has = |values: &[&str]| lower.iter().any(|a| values.contains(&a.as_str()));
    let first = lower.first().map(String::as_str).unwrap_or("");
    if matches!(name.as_str(), "sudo" | "runas" | "doas" | "su" | "diskpart" | "format" | "mkfs" | "shutdown" | "bcdedit" | "regedit" | "takeown" | "icacls" | "dd" | "reg" | "schtasks" | "sc" | "net" | "netsh" | "taskkill" | "mount" | "umount") {
        return (Risk::Critical, "Administrative, disk, permission or system configuration operation", false);
    }
    if matches!(name.as_str(), "rm" | "rmdir" | "del" | "erase" | "rd" | "shred" | "wipe" | "unlink" | "remove-item") ||
        (name == "git" && (has(&["clean", "reset", "rebase", "push"]) || has(&["--force", "--force-with-lease"]))) {
        return (Risk::High, "Potential deletion, history rewrite or remote repository mutation", false);
    }
    if matches!(name.as_str(), "cmd" | "powershell" | "pwsh" | "bash" | "sh" | "zsh" | "fish" | "wsl" | "python" | "python3" | "node" | "perl" | "ruby" | "cscript" | "wscript" | "mshta" | "rundll32" | "regsvr32" | "eval" | "xargs" | "env") ||
        program.to_ascii_lowercase().ends_with(".bat") || program.to_ascii_lowercase().ends_with(".cmd") || program.to_ascii_lowercase().ends_with(".ps1") {
        return (Risk::High, "Shell, interpreter or script can execute arbitrary code; side effects cannot be bounded by argument review", false);
    }
    if matches!(name.as_str(), "curl" | "wget" | "ssh" | "scp" | "sftp" | "ftp" | "rsync" | "nc" | "netcat" | "certutil" | "bitsadmin") ||
        (name == "git" && (matches!(first,"clone"|"fetch"|"pull"|"ls-remote") ||
            (first=="submodule" && !matches!(argv.as_slice(), ["submodule","status"] | ["submodule","status","--recursive"])))) ||
        lower.iter().any(|a| a.contains("://")) {
        return (Risk::High, "Network access, download, upload or remote execution may disclose data or change external state", false);
    }
    if lower.iter().any(|a| {
        a.split(['/', '\\', '=']).any(|part| matches!(part, ".env" | ".ssh" | ".gnupg" | "credentials" | "credentials.json" | "id_rsa" | "id_ed25519"))
            || a.ends_with(".pem") || a.ends_with(".key") || a.contains("password=") || a.contains("token=")
    }) {
        return (Risk::High, "Arguments reference credentials, private keys or secret material", false);
    }
    if args.iter().any(|a| outside_scope(root, cwd, a)) {
        return (Risk::High, "Argument refers to a parent or external filesystem location", false);
    }
    if !bare(program) {
        return (Risk::High, "Explicit executable path or nonstandard executable name", false);
    }
    if matches!(name.as_str(), "git" | "cargo" | "rustc" | "rustfmt" | "rg" | "ripgrep" | "cmake" | "ninja" | "go") &&
        matches!(argv.as_slice(), ["--version"] | ["-V"]) {
        return (Risk::Low, "Installed tool version query; no project mutation intended", false);
    }
    if name == "cargo" {
        let mut rest = argv.iter().skip(1).copied();
        let mut valid = matches!(first, "check" | "build" | "test" | "clippy" | "run");
        while let Some(arg) = rest.next() {
            if arg == "--manifest-path" {
                valid &= rest.next().is_some_and(|p| {
                    !p.starts_with('-') && Path::new(p).file_name().is_some_and(|n| n == "Cargo.toml")
                        && cwd.join(p).canonicalize().is_ok_and(|p| p.starts_with(root) && p.is_file())
                });
            } else {
                valid &= matches!(arg, "--release" | "--offline" | "--locked" | "--all-targets" | "--workspace" | "--all-features" | "--no-default-features");
            }
        }
        // Project creation is a bounded workspace mutation, but still requires the trusted Rust opt in.
        valid |= matches!(first, "new" | "init") && argv.len() >= 2 && argv[1..].iter().all(|a|
            matches!(*a, "--bin" | "--lib" | "--vcs=none") ||
            (!a.starts_with('-') && !outside_scope(root, cwd, a)));
        if valid || matches!(argv.as_slice(), ["fmt", "--", "--check"]) {
            return (Risk::Moderate, "Rust project operation can create files or execute build scripts, procedural macros, tests or dependency code", true);
        }
        if matches!(first, "install" | "publish" | "login" | "logout" | "owner" | "yank") {
            return (Risk::High, "Cargo installation, credentials or registry mutation", false);
        }
        return (Risk::Moderate, "Cargo command may modify files, execute project code or resolve dependencies", false);
    }
    if name == "git" {
        if matches!(argv.as_slice(), ["status"] | ["status", "--short"] | ["status", "--porcelain"] | ["branch"] | ["branch", "--list"] | ["rev-parse", "--show-toplevel"] | ["rev-parse", "HEAD"] | ["submodule", "status"] | ["submodule", "status", "--recursive"]) {
            return (Risk::Low, "Repository inspection; no intentional history or remote changes (repository configuration may influence behavior)", false);
        }
        if has(&["add", "commit", "checkout", "switch", "restore", "stash", "merge", "tag", "config", "apply"]) {
            return (Risk::Moderate, "Git working tree, index, history or configuration may change", false);
        }
        return (Risk::High, "Unclassified Git invocation can invoke helpers or modify repository state", false);
    }
    if matches!(name.as_str(), "npm" | "pnpm" | "yarn" | "pip" | "pip3" | "uv" | "make" | "cmake" | "ninja" | "go" | "dotnet" | "msbuild" | "gradle" | "mvn") {
        return (Risk::Moderate, "Build or package manager can execute project and dependency code or access the network", false);
    }
    if matches!(name.as_str(), "cp" | "mv" | "copy" | "move" | "mkdir" | "touch" | "chmod" | "chown" | "tee") {
        return (Risk::Moderate, "Filesystem mutation may overwrite files or change permissions", false);
    }
    (Risk::Unknown, "No deterministic local classification", false)
}

pub fn command(settings: Settings, root: &Path, cwd: &Path, program: &str, args: &[String]) -> Assessment {
    let (risk, mut reason, rust_build) = classify(root, cwd, program, args);
    let mut executable = None;
    let allowed = settings.enabled && ((risk == Risk::Low && settings.low_risk_commands)
        || (risk == Risk::Moderate && rust_build && settings.rust_commands));
    if allowed {
        executable = installed_program(root, program);
        if executable.is_none() { reason = "Executable could not be resolved to an installed binary outside the workspace"; }
    }
    Assessment { risk: if allowed && executable.is_none() { Risk::Unknown } else { risk },
        reason, auto_approved: allowed && executable.is_some(), executable }
}

// Command approval is independent of automatic file approval. Bind review
// eligibility to the resolved execution plan, not a model-supplied name.
pub(crate) fn resolved_command(mut settings: Settings, root: &Path,cwd: &Path,program: &str,args: &[String],resolved: &Path,verified: bool) -> Assessment {
    settings.enabled=true;
    let mut a=command(settings,root,cwd,program,args);
    let (risk,reason,rust_build)=classify(root,cwd,program,args);
    let same_name=name(program)==name(&resolved.to_string_lossy());
    let trusted=verified && bare(program) && same_name &&
        resolved.canonicalize().is_ok_and(|p|p.is_file()&&!p.starts_with(root));
    let known_build=matches!(name(program).as_str(),"cmake"|"ninja"|"make"|"msbuild"|"dotnet"|"go"|"cargo"|"rustc"|"npm"|"pnpm"|"yarn"|"gradle"|"mvn");
    // Compute local eligibility even when the user treats it as advisory.
    let eligible=trusted && ((risk==Risk::Low && settings.low_risk_commands) ||
        (risk==Risk::Moderate && ((rust_build&&settings.rust_commands)||(known_build&&settings.trusted_builds))));
    a.risk=risk;
    a.reason=if !trusted {"Executable is not a verified installed tool with the requested name"}else{reason};
    a.auto_approved=eligible;
    a.executable=Some(resolved.to_string_lossy().into_owned());
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enabled() -> Settings { Settings { enabled: true, workspace_edits: true, rust_commands: true, trusted_builds: true, ..Settings::default() } }
    fn args(values: &[&str]) -> Vec<String> { values.iter().map(|s| s.to_string()).collect() }
    #[test]
    fn manual_by_default() {
        assert!(matches!(write(Settings::default(), Path::new("src/main.rs")), Decision::Ask(_)));
        assert!(!command(Settings::default(), Path::new("."), Path::new("."), "cargo", &args(&["test"])).auto_approved);
    }
    #[test]
    fn sensitive_reads_require_explicit_confirmation() {
        for name in [".env.local", "src/credentials.json", ".agenthera/semantic-state.json", "keys/id_rsa", "cert.p12"] {
            assert!(sensitive_read(Path::new(name)), "{name}");
        }
        assert!(!sensitive_read(Path::new("src/main.rs")));
    }

    #[test]
    fn workspace_agenthera_reads_are_autoallowed_without_relaxing_other_sensitive_paths() {
        for path in [
            ".agenthera/semantic-state.json",
            ".agenthera/credentials.json",
            ".Agenthera/nested/secrets/key.pem",
        ] {
            assert!(
                !sensitive_read_requires_approval(Path::new(path), Path::new(path)),
                "{path} should be autoallowed inside the workspace Agenthera directory"
            );
        }

        for (requested, canonical) in [
            (".agenthera/../.env", ".env"),
            (".agenthera-link/credentials.json", ".agenthera-link/credentials.json"),
            ("C:/outside/.agenthera/credentials.json", "credentials.json"),
            (".env.local", ".env.local"),
        ] {
            assert!(
                sensitive_read_requires_approval(Path::new(requested), Path::new(canonical)),
                "{requested} resolving to {canonical} must still require approval"
            );
        }

        // Keep the global sensitive classification intact for write policies
        // and every caller that does not explicitly opt into workspace reads.
        assert!(sensitive_read(Path::new(".agenthera/credentials.json")));
    }
    #[test]
    fn source_only() {
        assert!(matches!(write(enabled(), Path::new("src/main.rs")), Decision::Allow(_)));
        for path in ["../main.rs", ".git/hooks/pre-commit", ".cargo/config.toml", "build.rs",
            "nested/build.rs", "Cargo.toml", "install.ps1", "credentials.txt", ".env", "src/token.rs"] {
            assert!(matches!(write(enabled(), Path::new(path)), Decision::Ask(_)), "{path}");
        }
    }
    #[cfg(unix)]
    #[test]
    fn installed_tool_keeps_proxy_invocation_name() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = std::env::temp_dir().join(format!("agenthera-proxy-test-{}", std::process::id()));
        let workspace = temp.join("workspace");
        let bin = temp.join("bin");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let target = bin.join("rustup");
        std::fs::write(&target, b"proxy target").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let alias = bin.join("cargo");
        symlink(&target, &alias).unwrap();
        let root = workspace.canonicalize().unwrap();
        let installed = installed_program_in(&root, "cargo", [bin.clone()]).unwrap();
        assert_eq!(Path::new(&installed), bin.canonicalize().unwrap().join("cargo"));
        assert_eq!(Path::new(&installed).canonicalize().unwrap(), target.canonicalize().unwrap());
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn resolved_policy_requires_verified_identity_and_explicit_build_trust(){
        let dir=std::env::temp_dir().join(format!("agenthera-policy-{}",crate::history::new_id()));
        std::fs::create_dir_all(dir.join("workspace")).unwrap();
        let root=dir.join("workspace").canonicalize().unwrap();
        let binary=dir.join(if cfg!(windows){"cmake.exe"}else{"cmake"});
        std::fs::write(&binary,b"fixture").unwrap();
        let settings=Settings::default();
        assert!(resolved_command(settings,&root,&root,"cmake",&args(&["--version"]),&binary,true).auto_approved);
        assert!(!resolved_command(settings,&root,&root,"cmake",&args(&["--version"]),&binary,false).auto_approved);
        assert!(!resolved_command(settings,&root,&root,"cmake",&args(&["--build","."]),&binary,true).auto_approved);
        assert!(resolved_command(enabled(),&root,&root,"cmake",&args(&["--build","."]),&binary,true).auto_approved);
        assert!(!resolved_command(enabled(),&root,&root,"cmake",&args(&["--build","../outside"]),&binary,true).auto_approved);
        assert!(!resolved_command(enabled(),&root,&root,"bash",&args(&["-c","anything"]),&binary,true).auto_approved);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn assesses_command_risk() {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        for (program, argv, risk) in [
            ("git", vec!["status", "--short"], Risk::Low),
            ("git", vec!["submodule", "status"], Risk::Low),
            ("git", vec!["submodule", "status", "--recursive"], Risk::Low),
            ("git", vec!["submodule", "update", "--init"], Risk::High),
            ("cargo", vec!["test", "--release"], Risk::Moderate),
            ("cargo", vec!["test", "--manifest-path", "../Cargo.toml"], Risk::High),
            ("powershell.exe", vec!["-Command", "cargo test"], Risk::High),
            ("curl", vec!["https://example.com"], Risk::High),
            ("git", vec!["push"], Risk::High),
            ("rm", vec!["file"], Risk::High),
            ("diskpart", vec![], Risk::Critical),
            ("unknown-tool", vec![], Risk::Unknown),
        ] {
            assert_eq!(classify(&root, &root, program, &args(&argv)).0, risk, "{program} {argv:?}");
            if matches!(risk, Risk::High | Risk::Critical | Risk::Unknown) {
                assert!(!command(enabled(), &root, &root, program, &args(&argv)).auto_approved);
            }
        }
    }
}
