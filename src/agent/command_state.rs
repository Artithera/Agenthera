use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::time::SystemTime;

const MAX_ENTRIES: usize = 512;
const MAX_DIRECTORIES: usize = 64;
const MAX_DEPTH: usize = 4;
const NOTE_LIMIT: usize = 32;

#[derive(Clone, Debug)]
struct Entry {
    display: String,
    directory: bool,
    bytes: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    cwd: String,
    entries: BTreeMap<PathBuf, Entry>,
    truncated: bool,
}

impl Snapshot {
    pub(super) fn capture(root: &Path, cwd: &Path, cancel: &AtomicBool) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        let cwd = cwd.canonicalize().map_err(|error| error.to_string())?;
        if !cwd.starts_with(&root) || !cwd.is_dir() {
            return Err("Command snapshot cwd is outside the workspace or is not a directory.".into());
        }
        let cwd_relative = cwd.strip_prefix(&root).map_err(|_| "Command snapshot cwd escaped workspace.")?;
        let cwd_display = if cwd_relative.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            cwd_relative.to_string_lossy().replace('\\', "/")
        };
        let mut pending = VecDeque::from([(root.clone(), 0usize)]);
        let mut entries = BTreeMap::new();
        let mut directories = 0usize;
        let mut truncated = false;
        while let Some((directory, depth)) = pending.pop_front() {
            check_cancel(cancel)?;
            if directories >= MAX_DIRECTORIES {
                truncated = true;
                break;
            }
            directories += 1;
            let listing = match fs::read_dir(&directory) {
                Ok(listing) => listing,
                Err(_) => continue,
            };
            let mut children = Vec::new();
            for item in listing {
                check_cancel(cancel)?;
                let item = match item { Ok(item) => item, Err(_) => continue };
                let path = item.path();
                let metadata = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
                    continue;
                }
                let name = item.file_name().to_string_lossy().into_owned();
                if name.eq_ignore_ascii_case(".git") { continue; }
                let relative = match path.strip_prefix(&root) {
                    Ok(relative) => relative,
                    Err(_) => continue,
                };
                if review::sensitive_read(relative) { continue; }
                children.push((path, name, metadata));
            }
            children.sort_by(|a, b| a.1.cmp(&b.1));
            for (path, name, metadata) in children {
                check_cancel(cancel)?;
                if entries.len() >= MAX_ENTRIES {
                    truncated = true;
                    break;
                }
                let canonical = match path.canonicalize() {
                    Ok(canonical) if canonical.starts_with(&root) => canonical,
                    _ => continue,
                };
                let relative = canonical.strip_prefix(&root)
                    .map_err(|_| "Command snapshot path escaped workspace.")?;
                let display = relative.to_string_lossy().replace('\\', "/");
                let key = path_key(&canonical);
                let is_directory = metadata.is_dir();
                entries.insert(key, Entry {
                    display,
                    directory: is_directory,
                    bytes: metadata.len(),
                    modified: metadata.modified().ok(),
                });
                if is_directory && depth < MAX_DEPTH
                    && !matches!(name.to_ascii_lowercase().as_str(),
                        "target" | "node_modules" | "vendor" | "models" | "runtime" | "__pycache__" | ".cache")
                {
                    pending.push_back((canonical, depth + 1));
                }
            }
            if truncated { break; }
        }
        Ok(Self { cwd: cwd_display, entries, truncated })
    }

    fn delta_note(&self, after: &Self) -> Option<String> {
        let created: Vec<String> = after.entries.iter()
            .filter(|(key, _)| !self.entries.contains_key(*key))
            .map(|(_, entry)| entry.display.clone()).collect();
        let changed: Vec<String> = after.entries.iter()
            .filter_map(|(key, current)| {
                let previous = self.entries.get(key)?;
                (previous.directory != current.directory || previous.bytes != current.bytes
                    || previous.modified != current.modified).then(|| current.display.clone())
            }).collect();
        let removed: Vec<String> = self.entries.iter()
            .filter(|(key, _)| !after.entries.contains_key(*key))
            .map(|(_, entry)| entry.display.clone()).collect();
        let truncated = self.truncated || after.truncated;
        if created.is_empty() && changed.is_empty() && removed.is_empty() && !truncated { return None; }
        let compact = |items: Vec<String>| {
            let clipped = items.len() > NOTE_LIMIT;
            (items.into_iter().take(NOTE_LIMIT).collect::<Vec<_>>(), clipped)
        };
        let (created, created_clipped) = compact(created);
        let (changed, changed_clipped) = compact(changed);
        let (removed, removed_clipped) = compact(removed);
        let note = json!({
            "cwd": self.cwd,
            "created": created,
            "changed": changed,
            "removed": removed,
            "truncated": truncated || created_clipped || changed_clipped || removed_clipped,
            "metadata_only": true
        });
        Some(format!("[Agenthera command filesystem delta: {note}]"))
    }
}

pub(super) fn annotate(root: &Path, cwd: &Path, before: Option<Snapshot>, mut output: String, cancel: &AtomicBool) -> String {
    if !output.lines().next().is_some_and(|line|
        line == "Exit: exit code: 0" || line == "Exit: exit status: 0") { return output; }
    let Some(before) = before else { return output; };
    if let Ok(after) = Snapshot::capture(root, cwd, cancel) {
        if let Some(note) = before.delta_note(&after) {
            output.push('\n');
            output.push_str(&note);
        }
    }
    output
}

pub(super) fn path_key(path: &Path) -> PathBuf {
    let text = path.to_string_lossy().replace('\\', "/");
    PathBuf::from(if cfg!(windows) { text.to_lowercase() } else { text })
}

pub(super) fn parse_delta(output: &str) -> Option<Value> {
    const MARKER: &str = "[Agenthera command filesystem delta: ";
    let line = output.lines().find(|line| line.starts_with(MARKER))?;
    let json = line.strip_prefix(MARKER)?.strip_suffix(']')?;
    serde_json::from_str(json).ok()
}

pub(super) fn apply_project_cwd(args: &mut Value, root: &Path, project: &Path) -> bool {
    if args.get("cwd").is_some_and(|value| !value.is_null()) || project == root || !project.is_dir() {
        return false;
    }
    let Ok(relative) = project.strip_prefix(root) else { return false; };
    args["cwd"] = json!(if relative.as_os_str().is_empty() {
        ".".to_owned()
    } else { relative.to_string_lossy().replace('\\', "/") });
    true
}

pub(super) fn cargo_target_path(cwd: &Path, argv: &[String]) -> Option<PathBuf> {
    let command = argv.first()?.as_str();
    if !matches!(command, "new" | "init") { return None; }
    let mut positional = None;
    let mut needs_value = false;
    for argument in argv.iter().skip(1) {
        if needs_value { needs_value = false; continue; }
        if matches!(argument.as_str(), "--name" | "--edition" | "--vcs" | "--registry" | "--color" | "--template") {
            needs_value = true;
            continue;
        }
        if argument == "--" || argument.starts_with('-') { continue; }
        positional = Some(argument.as_str());
        break;
    }
    match (command, positional) {
        ("new", Some(path)) | ("init", Some(path)) => {
            let path = Path::new(path);
            Some(if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) })
        }
        ("init", None) => Some(cwd.to_path_buf()),
        _ => None,
    }
}

pub(super) fn cargo_project_root(root: &Path, cwd: &Path, argv: &[String]) -> Option<PathBuf> {
    let target = cargo_target_path(cwd, argv)?.canonicalize().ok()?;
    if !target.starts_with(root) || !target.is_dir() || !target.join("Cargo.toml").is_file() { return None; }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_snapshot_reports_created_changed_and_removed_paths() {
        let dir = std::env::temp_dir().join(format!("agenthera-command-state-{}", crate::history::new_id()));
        fs::create_dir_all(dir.join("project/src")).unwrap();
        let root = dir.canonicalize().unwrap();
        let cwd = root.join("project");
        fs::write(cwd.join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(cwd.join("src/lib.rs"), "fn old() {}\n").unwrap();
        let cancel = AtomicBool::new(false);
        let before = Snapshot::capture(&root, &cwd, &cancel).unwrap();
        fs::write(cwd.join("src/lib.rs"), "pub fn updated_value() -> u32 { 7 }\n").unwrap();
        fs::write(cwd.join("README.md"), "# Project\n").unwrap();
        fs::remove_file(cwd.join("Cargo.toml")).unwrap();
        let after = Snapshot::capture(&root, &cwd, &cancel).unwrap();
        let note = before.delta_note(&after).unwrap();
        let delta = parse_delta(&format!("Exit: exit code: 0\n{note}\nAdditional command diagnostic")).unwrap();
        assert!(delta["created"].as_array().unwrap().iter().any(|path| path == "project/README.md"));
        assert!(delta["changed"].as_array().unwrap().iter().any(|path| path == "project/src/lib.rs"));
        assert!(delta["removed"].as_array().unwrap().iter().any(|path| path == "project/Cargo.toml"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cargo_scaffolding_resolves_exact_nested_project_root() {
        let dir = std::env::temp_dir().join(format!("agenthera-cargo-root-{}", crate::history::new_id()));
        fs::create_dir_all(dir.join("workspace")).unwrap();
        let root = dir.join("workspace").canonicalize().unwrap();
        let target = root.join("rust_game_engine");
        let argv = vec!["new".into(), "--lib".into(), "rust_game_engine".into()];
        fs::create_dir_all(target.join("src")).unwrap();
        fs::write(target.join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(target.join("src/lib.rs"), "").unwrap();
        assert_eq!(cargo_project_root(&root, &root, &argv), Some(target.canonicalize().unwrap()));
        let init = vec!["init".into(), "--lib".into()];
        assert_eq!(cargo_target_path(&target, &init), Some(target.clone()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cargo_init_defaults_to_cwd_and_honors_value_options() {
        let cwd = PathBuf::from("workspace");
        assert_eq!(cargo_target_path(&cwd, &["init".into(), "--name".into(), "engine".into(), "--lib".into()]), Some(cwd.clone()));
        assert_eq!(cargo_target_path(&cwd, &["new".into(), "--name".into(), "engine".into(), "crate".into()]), Some(cwd.join("crate")));
        assert_eq!(cargo_target_path(&cwd, &["new".into(), "--lib".into(), "crate".into()]), Some(cwd.join("crate")));
    }

    #[test]
    fn active_root_default_respects_explicit_workspace_cwd() {
        let dir = std::env::temp_dir().join(format!("agenthera-active-root-{}", crate::history::new_id()));
        fs::create_dir_all(dir.join("engine")).unwrap();
        let root = dir.canonicalize().unwrap();
        let project = root.join("engine");
        let mut args = json!({"program":"cargo","args":["test"]});
        assert!(apply_project_cwd(&mut args, &root, &project));
        assert_eq!(args["cwd"], "engine");
        let mut explicit = json!({"program":"cargo","args":["metadata"],"cwd":"."});
        assert!(!apply_project_cwd(&mut explicit, &root, &project));
        assert_eq!(explicit["cwd"], ".");
        fs::remove_dir_all(dir).unwrap();
    }
}
