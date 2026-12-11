// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Revision-aware, line-addressed source reads and edits. No fuzzy matching.
use serde_json::Value;
use std::{fmt::Write as _, fs, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}};

pub(crate) const READ_LIMIT: usize = 8 * 1024 * 1024;
const MAX_EDITS: usize = 32;
const MAX_NEW_BYTES: usize = 128 * 1024;

fn hash(text: &str, digits: usize) -> String {
    blake3::hash(text.as_bytes()).to_hex()[..digits].to_owned()
}
pub(crate) fn revision(text: &str) -> String { hash(text, 16) }
fn anchor(number: usize, line: &str) -> String { format!("{number}:{}", hash(line, 8)) }
fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() { vec![""] } else { text.split_inclusive('\n').collect() }
}
fn body(line: &str) -> &str { line.strip_suffix('\n').map_or(line, |s| s.strip_suffix('\r').unwrap_or(s)) }
fn number(args: &Value, field: &str, default: usize) -> Result<usize, String> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0)
            .ok_or_else(|| format!("{field} must be a positive integer.")),
    }
}
fn budget(capacity: u32) -> usize { (capacity as usize).clamp(512, 32_768) }

pub(crate) fn read_text(text: &str, args: &Value, capacity: u32) -> Result<String, String> {
    if args.get("offset").is_some() || args.get("max_bytes").is_some() {
        return Err("Byte reads are no longer supported; use start_line and end_line.".into());
    }
    let rows = lines(text);
    let start = number(args, "start_line", 1)?;
    if start > rows.len() { return Err(format!("start_line {start} exceeds {} addressable lines.", rows.len())); }
    let requested = number(args, "end_line", start.saturating_add(119))?;
    if requested < start { return Err("end_line precedes start_line.".into()); }
    let end = requested.min(rows.len()).min(start.saturating_add(499));
    let rev = revision(text);
    let mut out = format!("[Source revision: {rev}; {} lines; anchors are line:hash]\n", rows.len());
    let mut next = start;
    for (i, line) in rows.iter().enumerate().take(end).skip(start - 1) {
        let id = anchor(i + 1, line);
        if out.len() + id.len() + line.len() + 96 > budget(capacity) {
            if next == start {
                return Err(format!("Line {start} exceeds the source response budget. Increase context capacity or inspect a smaller source file; no partial line anchor was returned."));
            }
            break;
        }
        let _ = writeln!(out, "{id}|{}", body(line));
        next = i + 2;
    }
    if next <= rows.len() {
        let _ = write!(out, "[Next line: {next}; total lines: {}]", rows.len());
    } else { out.push_str("[End of file]"); }
    Ok(out)
}

pub(crate) fn read(path: &Path, args: &Value, capacity: u32) -> Result<String, String> {
    read_text(&crate::editing::read_source(path, READ_LIMIT)?, args, capacity)
}

fn resolve_anchor(rows: &[&str], id: &str) -> Result<usize, String> {
    let (num, _) = id.split_once(':').ok_or("Expected an exact line:hash anchor from read_file.")?;
    let n: usize = num.parse().map_err(|_| "Invalid anchor line number.")?;
    let line = n.checked_sub(1).and_then(|i| rows.get(i)).ok_or("Anchor line is outside the current file.")?;
    if anchor(n, line) != id {
        return Err(format!("Anchor {id} does not match line {n}. Read current source; never invent anchors."));
    }
    Ok(n)
}
fn validate_revision(text: &str, expected: &str) -> Result<(), String> {
    let current = revision(text);
    if current != expected {
        return Err(format!("Stale source revision {expected}; current revision is {current}. Read the affected lines again before editing. No changes saved."));
    }
    Ok(())
}
fn field<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().ok_or_else(|| format!("Missing string field {key}."))
}

pub(crate) fn apply(text: &str, args: &Value, maximum: usize) -> Result<crate::editing::Patch, String> {
    validate_revision(text, field(args, "revision")?)?;
    let edits = args["edits"].as_array().ok_or("edits must be an array.")?;
    if edits.is_empty() || edits.len() > MAX_EDITS { return Err("Provide 1 to 32 anchored edits.".into()); }
    let rows = lines(text);
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    offsets.push(0);
    for line in &rows { offsets.push(offsets.last().copied().unwrap_or(0) + line.len()); }
    let crlf = text.contains("\r\n") && !text.as_bytes().iter().enumerate().any(|(i,b)| *b == b'\n' && (i == 0 || text.as_bytes()[i-1] != b'\r'));
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut resolved = Vec::new();
    let mut rejected = Vec::new();
    let mut total = 0usize;
    for (i, edit) in edits.iter().enumerate() {
        let result = (|| -> Result<(usize, usize, String, usize), String> {
            let first = resolve_anchor(&rows, field(edit, "start")?)?;
            let last = match edit.get("end") {
                None | Some(Value::Null) => first,
                Some(_) => resolve_anchor(&rows, field(edit, "end")?)?,
            };
            if last < first { return Err("End anchor precedes start anchor.".into()); }
            let input = field(edit, "new_text")?;
            total = total.saturating_add(input.len());
            let mut new = if crlf { input.replace("\r\n", "\n").replace('\n', "\r\n") } else { input.to_owned() };
            let (start, end) = (offsets[first - 1], offsets[last]);
            let range = match edit["op"].as_str().unwrap_or("replace") {
                "replace" => {
                    if !new.is_empty() && text[start..end].ends_with('\n') && !new.ends_with('\n') { new.push_str(eol); }
                    (start, end)
                }
                "insert_before" if first == last && !new.is_empty() => {
                    if start < text.len() && !new.ends_with('\n') { new.push_str(eol); }
                    (start, start)
                }
                "insert_after" if first == last && !new.is_empty() => {
                    if end > 0 && !text[..end].ends_with('\n') { new.insert_str(0, eol); }
                    if end < text.len() && !new.ends_with('\n') { new.push_str(eol); }
                    (end, end)
                }
                _ => return Err("Use replace, or insert_before/insert_after with one anchor and nonempty new_text.".into()),
            };
            Ok((range.0, range.1, new, i + 1))
        })();
        match result { Ok(item) => resolved.push(item), Err(error) => rejected.push((i + 1, error)) }
    }
    if total > MAX_NEW_BYTES { return Err("New text exceeds 128 KiB; split the patch.".into()); }
    crate::editing::assemble(text, resolved, rejected, maximum, args["allow_partial"].as_bool() == Some(true))
}

// Provide the next revision and compact fresh anchors near the first change.
// Larger changes are inspected with normal line reads.
pub(crate) fn updated(text: &str, args: &Value, capacity: u32) -> String {
    let first = args["edits"].as_array().into_iter().flatten()
        .filter_map(|e| e["start"].as_str()?.split_once(':')?.0.parse::<usize>().ok()).min().unwrap_or(1);
    let start = first.saturating_sub(2).max(1).min(lines(text).len());
    let range = serde_json::json!({"start_line":start,"end_line":start.saturating_add(7)});
    match read_text(text, &range, capacity.min(2048)) {
        Ok(page) => format!("\nUpdated source anchors (first changed area):\n{page}"),
        Err(_) => format!("\nUpdated revision: {}. Read the changed lines for fresh anchors.", revision(text)),
    }
}

fn excluded(path: &Path) -> bool {
    crate::review::sensitive_read(path) || path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(s.as_str(), ".git" | ".agenthera" | "target" | "node_modules" | "vendor" | "runtime" | "models" | "dist" | "build" | "__pycache__")
    })
}
fn redirected(m: &fs::Metadata) -> bool {
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; m.file_type().is_symlink() || m.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { m.file_type().is_symlink() }
}

// Bounded literal search. Sensitive files and links are never traversed or
// disclosed by search; explicit reads continue to use existing approvals.
pub(crate) fn search(root: &Path, start: &Path, args: &Value, capacity: u32, cancel: &AtomicBool) -> Result<String, String> {
    let query = field(args, "query")?;
    if query.is_empty() || query.len() > 512 || query.contains(['\r','\n']) { return Err("Search requires a nonempty single-line literal of at most 512 bytes.".into()); }
    let case = args["case_sensitive"].as_bool().unwrap_or(true);
    let needle = if case { query.to_owned() } else { query.to_lowercase() };
    let max_hits = number(args, "max_results", 40)?.min(100);
    let ext = args["extension"].as_str().map(|s| s.trim_start_matches('.').to_ascii_lowercase());
    let mut pending = vec![PathBuf::from(start)];
    let (mut visited, mut hits, mut scanned_bytes) = (0usize, 0usize, 0usize);
    let mut out = String::new();
    let mut limited = false;
    while let Some(path) = pending.pop() {
        if cancel.load(Ordering::Relaxed) { return Err("Cancelled.".into()); }
        if visited >= 12_000 || scanned_bytes >= 64 * 1024 * 1024 { limited = true; break; }
        visited += 1;
        let Ok(rel) = path.strip_prefix(root) else { continue; };
        if excluded(rel) { continue; }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
        if redirected(&meta) || path.canonicalize().ok().as_deref() != Some(path.as_path()) { continue; }
        if meta.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                let mut children = Vec::new();
                for entry in entries.take(12_001).flatten() {
                    if children.len() + pending.len() + visited >= 12_000 { limited = true; break; }
                    children.push(entry.path());
                }
                children.sort();
                pending.extend(children.into_iter().rev());
            }
            continue;
        }
        if !meta.is_file() || meta.len() > 512 * 1024 { continue; }
        if ext.as_ref().is_some_and(|e| path.extension().and_then(|s|s.to_str()).is_none_or(|s| !s.eq_ignore_ascii_case(e))) { continue; }
        let Ok(text) = crate::editing::read_source(&path, 512 * 1024) else { continue; };
        scanned_bytes = scanned_bytes.saturating_add(text.len());
        if text.contains('\0') { continue; }
        let rev = revision(&text);
        let file = rel.to_string_lossy().replace('\\', "/");
        for (i, line) in text.split_inclusive('\n').enumerate() {
            if cancel.load(Ordering::Relaxed) { return Err("Cancelled.".into()); }
            let matches = if case { line.contains(&needle) } else { line.to_lowercase().contains(&needle) };
            if !matches { continue; }
            let snippet = crate::context::excerpt(body(line), 320);
            let row = format!("{file} revision={rev} {}|{snippet}\n", anchor(i+1,line));
            if hits >= max_hits || out.len() + row.len() + 150 > budget(capacity) { limited = true; break; }
            out.push_str(&row);
            hits += 1;
        }
        if limited && (hits >= max_hits || out.len() + 600 > budget(capacity)) { break; }
    }
    if hits == 0 { out.push_str("No matching lines in searched UTF-8 files.\n"); }
    if limited { out.push_str("[Search bounded; narrow path, extension or query for more results.]"); }
    else { out.push_str("[Search complete for eligible files; read matching lines before editing.]"); }
    Ok(out)
}

// Scan only completed JSON string tokens. This is a preflight hint, not the
// execution parser; the complete tool call is still independently validated.
#[derive(Default)]
pub(crate) struct Preflight {
    offset: usize, string_start: Option<usize>, escaped: bool,
    pending: Option<String>, key: Option<String>, path: Option<String>,
    expected: Option<String>, checked: Option<String>, anchors: Vec<String>,
    partial: bool,
    snapshot: Option<(String, Vec<String>)>,
}
impl Preflight {
    pub(crate) fn scan(&mut self, raw: &str, load: impl FnOnce(&str) -> Result<Option<String>, String>) -> Result<(), String> {
        for (i,c) in raw[self.offset..].char_indices() {
            let i = self.offset + i;
            if let Some(start) = self.string_start {
                if self.escaped { self.escaped = false; continue; }
                if c == '\\' { self.escaped = true; continue; }
                if c == '"' {
                    self.string_start = None;
                    if let Ok(value) = serde_json::from_str::<String>(&raw[start..i+1]) {
                        if let Some(key) = self.key.take() {
                            match key.as_str() {
                                "path" => self.path = Some(value),
                                "revision" => self.expected = Some(value),
                                "start" | "end" => self.anchors.push(value),
                                _ => {}
                            }
                        } else { self.pending = Some(value); }
                    }
                }
            } else {
                match c {
                    '"' => { self.string_start = Some(i); self.escaped = false; }
                    ':' => { self.key = self.pending.take(); }
                    // A true prefix only affects early rejection. Execution
                    // still requires a valid JSON boolean and validates all edits.
                    't' if self.key.as_deref() == Some("allow_partial") => { self.partial = true; }
                    'f' if self.key.as_deref() == Some("allow_partial") => { self.partial = false; }
                    ',' | '{' | '}' | '[' | ']' => { self.pending = None; self.key = None; }
                    _ => {}
                }
            }
        }
        self.offset = raw.len();
        if let (Some(path), Some(expected)) = (&self.path, &self.expected) {
            if self.checked.is_none() {
                self.checked = Some(path.clone());
                if let Some(text) = load(path)? {
                    validate_revision(&text, expected)?;
                    let ids = lines(&text).iter().enumerate().map(|(i,line)| anchor(i+1,line)).collect();
                    self.snapshot = Some((expected.clone(), ids));
                }
            }
        }
        if let Some((expected, ids)) = &self.snapshot {
            if self.expected.as_ref() != Some(expected) || self.path != self.checked {
                return Err("Path or revision changed during anchored edit generation; reread the source.".into());
            }
            for id in self.anchors.drain(..) {
                let valid = id.split_once(':').and_then(|(n,_)| n.parse::<usize>().ok()).and_then(|n|n.checked_sub(1)).and_then(|i|ids.get(i)).is_some_and(|a| a == &id);
                if !valid && !self.partial { return Err(format!("Invalid streamed anchor {id}. Read current source and copy the exact line:hash; no patch was executed.")); }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn numbered_reads_resume_at_complete_lines() {
        let text = "one\n".repeat(200);
        let page = read_text(&text, &json!({"start_line":2,"end_line":200}), 512).unwrap();
        assert!(page.contains(&format!("{}|one", anchor(2,"one\n"))));
        assert!(page.contains("[Next line:"));
        assert!(!page.contains("Output truncated"));
    }
    #[test]
    fn repeated_lines_are_addressed_without_reproducing_source() {
        let text = "same\r\nsame\r\nend\r\n";
        let args = json!({"revision":revision(text),"edits":[{"start":anchor(2,"same\r\n"),"new_text":"changed"}]});
        let patch = apply(text,&args,1024).unwrap();
        assert_eq!(patch.text,"same\r\nchanged\r\nend\r\n");
        assert!(apply("other\r\nsame\r\nend\r\n",&args,1024).is_err());
    }
    #[test]
    fn insert_delete_and_empty_file() {
        let text = "a\nb\nc";
        let args = json!({"revision":revision(text),"edits":[{"start":anchor(1,"a\n"),"op":"insert_before","new_text":"first"},{"start":anchor(2,"b\n"),"new_text":""},{"start":anchor(3,"c"),"op":"insert_after","new_text":"last"}]});
        assert_eq!(apply(text,&args,1024).unwrap().text,"first\na\nc\nlast");
        let args = json!({"revision":revision(""),"edits":[{"start":anchor(1,""),"new_text":"new"}]});
        assert_eq!(apply("",&args,1024).unwrap().text,"new");
    }
    #[test]
    fn partial_anchors_and_overlaps() {
        let text = "a\nb\nc\n";
        let args = json!({"revision":revision(text),"allow_partial":true,"edits":[{"start":anchor(1,"a\n"),"new_text":"A"},{"start":"2:bad","new_text":"B"},{"start":anchor(3,"c\n"),"new_text":"C"}]});
        let patch = apply(text,&args,1024).unwrap();
        assert_eq!(patch.text,"A\nb\nC\n");
        assert_eq!(patch.accepted,vec![1,3]);
    }
    #[test]
    fn preflight_rejects_anchor_before_new_text() {
        let text = "a\n";
        let raw = format!(r#"{{"path":"a.rs","revision":"{}","edits":[{{"start":"1:bad","new_text":"unfinished"#, revision(text));
        let mut check = Preflight::default();
        assert!(check.scan(&raw, |_|Ok(Some(text.to_owned()))).is_err());
    }
    #[test]
    fn preflight_keeps_independent_edits_for_partial_validation() {
        let text = "a\nb\n";
        let raw = format!(r#"{{"path":"a.rs","revision":"{}","allow_partial":true,"edits":[{{"start":"1:bad","new_text":"unfinished"#, revision(text));
        let mut check = Preflight::default();
        check.scan(&raw, |_|Ok(Some(text.to_owned()))).unwrap();
    }

    #[test]
    fn search_returns_anchors_and_skips_sensitive_paths() {
        let dir = std::env::temp_dir().join(format!("agenthera-search-{}", crate::history::new_id()));
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("visible.rs"), "fn needle() {}\n").unwrap();
        fs::write(dir.join(".env"), "needle=private\n").unwrap();
        fs::write(dir.join("target").join("generated.rs"), "needle generated\n").unwrap();
        let root = dir.canonicalize().unwrap();
        let result = search(&root, &root, &json!({"query":"needle"}), 4096, &AtomicBool::new(false)).unwrap();
        assert!(result.contains("visible.rs revision="));
        assert!(result.contains(&anchor(1,"fn needle() {}\n")));
        assert!(!result.contains("private"));
        assert!(!result.contains("generated.rs"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preflight_handles_characterwise_streaming() {
        let text = "hello\n";
        let raw = json!({"path":"a.rs","revision":revision(text),"edits":[{"start":anchor(1,text),"new_text":"quoted \" and 😀"}]}).to_string();
        let mut check = Preflight::default();
        for (i,c) in raw.char_indices() {
            check.scan(&raw[..i+c.len_utf8()], |_|Ok(Some(text.to_owned()))).unwrap();
        }
    }
}
