//! Local policy review. Model output cannot change the user's approval settings.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub workspace_edits: bool,
    pub rust_commands: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allow(&'static str),
    Ask(&'static str),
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

pub fn command(settings: Settings, program: &str, args: &[String]) -> Decision {
    if !settings.enabled { return Decision::Ask("Manual approval mode"); }
    // Only bare executable names and exact argument combinations. Never approve
    // arbitrary paths, shell interpreters, scripts, flags or user supplied executables.
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !settings.rust_commands { return Decision::Ask("Automatic Rust CLI commands are disabled"); }
    let name = program.to_ascii_lowercase();
    match (name.as_str(), args.as_slice()) {
        ("cargo" | "cargo.exe" | "rustc" | "rustc.exe" | "rustfmt" | "rustfmt.exe", ["--version"]) =>
            Decision::Allow("Rust tool version query"),
        ("cargo" | "cargo.exe", ["check" | "build" | "test" | "clippy"] |
            ["check" | "build" | "test" | "clippy", "--release"] |
            ["check" | "build" | "test" | "clippy", "--offline"] |
            ["check" | "build" | "test" | "clippy", "--release", "--offline"] |
            ["check" | "build" | "test" | "clippy", "--offline", "--release"] |
            ["fmt", "--", "--check"]) =>
            Decision::Allow("Trusted workspace Rust build or test operation"),
        _ => Decision::Ask("Command is outside the exact Rust CLI allowlist"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enabled() -> Settings { Settings { enabled: true, workspace_edits: true, rust_commands: true } }
    fn args(values: &[&str]) -> Vec<String> { values.iter().map(|s| s.to_string()).collect() }
    #[test]
    fn manual_by_default() {
        assert!(matches!(write(Settings::default(), Path::new("src/main.rs")), Decision::Ask(_)));
        assert!(matches!(command(Settings::default(), "cargo", &args(&["test"])), Decision::Ask(_)));
    }
    #[test]
    fn source_only() {
        assert!(matches!(write(enabled(), Path::new("src/main.rs")), Decision::Allow(_)));
        for path in ["../main.rs", ".git/hooks/pre-commit", ".cargo/config.toml", "build.rs",
            "nested/build.rs", "Cargo.toml", "install.ps1", "credentials.txt", ".env", "src/token.rs"] {
            assert!(matches!(write(enabled(), Path::new(path)), Decision::Ask(_)), "{path}");
        }
    }
    #[test]
    fn cli_exact_allowlist() {
        assert!(matches!(command(enabled(), "cargo", &args(&["test", "--release"])), Decision::Allow(_)));
        for (program, argv) in [
            ("cmd.exe", vec!["/c", "cargo test"]),
            ("powershell.exe", vec!["-Command", "cargo test"]),
            ("./cargo", vec!["test"]),
            ("cargo", vec!["run"]),
            ("cargo", vec!["test", "--config", "bad.toml"]),
            ("cargo", vec!["test", "--manifest-path", "../Cargo.toml"]),
            ("git", vec!["push"]),
        ] {
            assert!(matches!(command(enabled(), program, &args(&argv)), Decision::Ask(_)), "{program} {argv:?}");
        }
    }
}
