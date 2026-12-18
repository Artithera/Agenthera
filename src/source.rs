// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Revision-aware, line-addressed source reads and edits. No fuzzy matching.
use serde_json::Value;
use std::{fmt::Write as _, fs, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}};

pub(crate) const READ_LIMIT: usize = 8 * 1024 * 1024;
const SINGLE_PATCH: &str = "Exactly one patch per tool call: provide one exact old_text and one replacement text (or one legacy range). No changes saved.";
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

fn line_count(text: &str) -> usize {
    // Match split_inclusive and keep one addressable line in an empty file.
    text.bytes().filter(|&b| b == b'\n').count()
        + usize::from(text.is_empty() || !text.ends_with('\n'))
}

pub(crate) fn read_text(text: &str, args: &Value, capacity: u32) -> Result<String, String> {
    if args.get("offset").is_some() || args.get("max_bytes").is_some() {
        return Err("Byte reads are no longer supported; use start_line and end_line.".into());
    }
    let whole = match args.get("whole_file") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or("whole_file must be a boolean.")?,
    };
    if whole && (args.get("start_line").is_some_and(|v| !v.is_null()) || args.get("end_line").is_some_and(|v| !v.is_null())) {
        return Err("Use whole_file=true without line bounds, or request a line range.".into());
    }
    let count = line_count(text);
    let start = number(args, "start_line", 1)?;
    if start > count { return Err(format!("start_line {start} exceeds {} addressable lines.", count)); }
    // An explicit starting line normally indicates a local inspection.
    // Whole-file and initial unbounded reads retain their byte-budget behavior.
    let default_end = if args.get("start_line").is_some_and(|v| !v.is_null()) { start.saturating_add(47).min(count) } else { count };
    let requested = number(args, "end_line", default_end)?;
    if requested < start { return Err("end_line precedes start_line.".into()); }
    let end = if whole { count } else { requested.min(count) };
    // Explicit whole reads may exceed the normal page budget, but still leave
    // context for instructions and generation. Never label a partial read full.
    let limit = if whole { (capacity as usize).saturating_mul(2).clamp(512, READ_LIMIT) } else { budget(capacity) };
    let rev = revision(text);
    let anchored = args["anchors"].as_bool().unwrap_or(false);
    let format = if anchored { "anchors are line:hash" } else { "integer line numbers" };
    let mut out = format!("[Source revision: {rev}; {count} lines; {format}]\n");
    let mut next = start;
    let rows = text.split_inclusive('\n').chain(text.is_empty().then_some(""));
    for (i, line) in rows.enumerate().take(end).skip(start - 1) {
        let id = if anchored { anchor(i + 1, line) } else { (i + 1).to_string() };
        if out.len() + id.len() + line.len() + 96 > limit {
            if whole {
                return Err(format!("Whole file ({count} lines) exceeds the context read budget of {limit} bytes including line labels. Use line ranges or increase context capacity; no partial file returned."));
            }
            if next == start {
                return Err(format!("Line {start} exceeds the source response budget. Increase context capacity or inspect a smaller source file; no partial line anchor was returned."));
            }
            break;
        }
        let _ = writeln!(out, "{id}|{}", body(line));
        next = i + 2;
    }
    if next <= count {
        let _ = write!(out, "[Next line: {next}; total lines: {}]", count);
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

fn range_lines(range: &Value, resolve: impl Fn(&Value) -> Result<usize, String>) -> Result<(usize, usize, &str), String> {
    let first = resolve(&range["start"])?;
    let last = match range.get("end") {
        None | Some(Value::Null) => first,
        Some(v) => resolve(v)?,
    };
    if last < first { return Err("End anchor precedes start anchor.".into()); }
    let op = match range.get("op") {
        None | Some(Value::Null) => "replace",
        Some(v) => v.as_str().ok_or("op must be a string.")?,
    };
    if op != "replace" && !(first == last && matches!(op, "insert_before" | "insert_after")) {
        return Err("Use replace, or insert_before/insert_after with one anchor.".into());
    }
    Ok((first, last, op))
}

fn target_number(value: &Value) -> Result<usize, String> {
    if let Some(n) = value.as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0) {
        return Ok(n);
    }
    anchor_number(value.as_str().ok_or("Expected a positive line number or exact line:hash anchor.")?)
}

fn resolve_target(rows: &[&str], value: &Value) -> Result<usize, String> {
    if let Some(id) = value.as_str() {
        return resolve_anchor(rows, id);
    }
    let n = target_number(value)?;
    if n > rows.len() { return Err(format!("Line {n} exceeds {} addressable lines.", rows.len())); }
    Ok(n)
}

fn anchor_number(id: &str) -> Result<usize, String> {
    let (number, hash) = id.split_once(':').ok_or("Expected line:hash anchor.")?;
    if hash.len() != 8 || !hash.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
        return Err(format!("Invalid anchor hash {id}. Copy the exact anchor from read_file."));
    }
    let n = number.parse::<usize>().map_err(|_| "Invalid anchor line number.")?;
    if n == 0 || n.to_string() != number { return Err("Invalid anchor line number.".into()); }
    Ok(n)
}

// All targets are known before any replacement text is generated. Validate
// geometry without a snapshot, and exact hashes when a safe snapshot exists.
fn validate_plan(ranges: &[Value], source: Option<&str>) -> Result<(), String> {
    if ranges.len() != 1 { return Err(SINGLE_PATCH.into()); }
    let rows = source.map(lines);
    if ranges[0].get("old_text").is_some() {
        let mut args = ranges[0].clone();
        args["text"] = Value::String(String::new());
        validate_patch_count(&args)?;
        if let Some(rows) = &rows { exact_lines(&ranges[0], rows)?; }
        return Ok(());
    }
    range_lines(&ranges[0], |id| match &rows {
        Some(rows) => resolve_target(rows, id),
        None => target_number(id),
    }).map_err(|e| format!("{e} No changes saved."))?;
    Ok(())
}

// The public format is flat. Accept the previous single-patch array form
// for older clients, but reject mixed forms and multiple replacements.
fn patch_parts(args: &Value) -> Result<(&Value, &Value), String> {
    let legacy = args.get("ranges").is_some() || args.get("texts").is_some();
    let flat = ["start", "end", "op", "old_text", "text"].iter().any(|key| args.get(*key).is_some());
    let (range, text) = if legacy && !flat {
        let ranges = args["ranges"].as_array().filter(|a| a.len() == 1).ok_or(SINGLE_PATCH)?;
        let texts = args["texts"].as_array().filter(|a| a.len() == 1).ok_or(SINGLE_PATCH)?;
        (&ranges[0], &texts[0])
    } else if !legacy && flat {
        (args, args.get("text").ok_or(SINGLE_PATCH)?)
    } else { return Err(SINGLE_PATCH.into()); };
    if !text.is_string() { return Err(SINGLE_PATCH.into()); }
    Ok((range, text))
}

// The preferred target is the exact text of one or more complete lines,
// without displayed line labels. An optional start disambiguates identical
// blocks; it is never silently adjusted. Compare logical lines so a model
// can use LF even when the original file uses CRLF.
fn exact_lines<'a>(range: &'a Value, rows: &[&str]) -> Result<(usize, usize, &'a str), String> {
    let old = field(range, "old_text")?;
    if old.is_empty() {
        if rows == [""] && range.get("end").is_none() && range.get("op").is_none() && range.get("start").filter(|v| !v.is_null()).is_none_or(|v| v.as_u64() == Some(1)) { return Ok((1,1,"replace")); }
        return Err("Empty old_text is permitted only for an empty file.".into());
    }
    if range.get("end").is_some() || range.get("op").is_some() {
        return Err("Use old_text and text with optional start; do not supply end or op with exact text patches.".into());
    }
    let normalized = old.replace("\r\n", "\n");
    let needle: Vec<&str> = normalized.split_terminator('\n').collect();
    if needle.is_empty() || needle.len() > rows.len() { return Err("old_text does not match a complete source block. Copy exact lines without line labels.".into()); }
    let matches = |at: usize| rows.get(at..at.saturating_add(needle.len()))
        .is_some_and(|slice| slice.iter().zip(&needle).all(|(line, expected)| body(line) == *expected));
    if let Some(start) = range.get("start").filter(|v| !v.is_null()) {
        let first = resolve_target(rows, start)?;
        if !matches(first - 1) { return Err(format!("old_text does not match at line {first}. Use the latest numbered source and copy the complete intended block; no changes saved.")); }
        return Ok((first, first + needle.len() - 1, "replace"));
    }
    let mut found = (0..=rows.len()-needle.len()).filter(|&at| matches(at));
    let first = found.next().ok_or("old_text not found. Copy the exact existing complete lines (including indentation) from current source, without line labels.")?;
    if let Some(second) = found.next() {
        return Err(format!("old_text is ambiguous at lines {} and {} (possibly more). Supply start for the intended occurrence or include more surrounding lines.", first+1, second+1));
    }
    Ok((first + 1, first + needle.len(), "replace"))
}

// A whitespace-insensitive lookup is diagnostic only. Never use it to
// select a write target or to infer replacement indentation.
pub(crate) fn patch_recovery(text: &str, args: &Value) -> Option<String> {
    let (range, _) = patch_parts(args).ok()?;
    let old = range["old_text"].as_str()?;
    if old.is_empty() || old.len() > 2048 { return None; }
    let normalized = old.replace("\r\n", "\n");
    let needle: Vec<_> = normalized.split_terminator('\n').collect();
    let rows = lines(text);
    if needle.is_empty() || needle.len() > 16 || needle.len() > rows.len()
        || needle.iter().all(|line| line.trim().is_empty()) { return None; }
    fn without_indent(line: &str) -> &str { line.trim_start_matches([' ', '\t']) }
    let start = range.get("start").filter(|v| !v.is_null());
    let candidates = 0..=rows.len() - needle.len();
    let mut found = candidates.filter(|&at| {
        start.is_none_or(|v| v.as_u64() == Some((at + 1) as u64))
            && rows[at..at + needle.len()].iter().zip(&needle)
                .all(|(line, expected)| without_indent(body(line)) == without_indent(expected))
    });
    let first = found.next()?;
    if let Some(second) = found.next() {
        return Some(format!("Source recovery: matching text ignoring leading indentation is ambiguous at lines {} and {} (possibly more). Read a small current range with refresh=true and choose the intended occurrence; no automatic match was applied.", first+1, second+1));
    }
    let exact = rows[first..first + needle.len()].iter().map(|line| body(line)).collect::<Vec<_>>().join("\n");
    if exact.len() > 2048 { return None; }
    let value = serde_json::json!({"revision":revision(text),"start":first+1,"old_text":exact});
    Some(format!("Source recovery: one candidate at lines {}-{}. Copy these exact JSON fields into a corrected patch; preserve the actual leading indentation in replacement text too. Confirm the intended target. No automatic match was applied. {value}", first+1, first+needle.len()))
}

fn resolve_patch<'a>(range: &'a Value, rows: &[&str]) -> Result<(usize, usize, &'a str), String> {
    if range.get("old_text").is_some() { exact_lines(range, rows) }
    else { range_lines(range, |id| resolve_target(rows, id)) }
}

pub(crate) fn validate_patch_count(args: &Value) -> Result<(), String> {
    let (range, _) = patch_parts(args)?;
    if range.get("old_text").is_some() {
        let old = field(range, "old_text")?;
        if old.len() > MAX_NEW_BYTES { return Err("old_text exceeds 128 KiB; select a smaller source block.".into()); }
        if range.get("end").is_some() || range.get("op").is_some() { return Err("Exact text patches accept old_text, text and optional start, not end or op.".into()); }
        if let Some(start) = range.get("start").filter(|v| !v.is_null()) { target_number(start)?; }
    } else {
        range_lines(range, target_number)?;
    }
    Ok(())
}

/// Locate a provisional replacement using the same exact targets as apply.
pub(crate) fn preview_range(text: &str, fields: &Value) -> Result<std::ops::Range<usize>, String> {
    let mut args = fields.clone();
    args["text"] = Value::String(String::new());
    validate_patch_count(&args)?;
    validate_revision(text, field(&args, "revision")?)?;
    let rows = lines(text);
    let (first, last, op) = resolve_patch(&args, &rows)?;
    let start = rows[..first - 1].iter().map(|line| line.len()).sum();
    let end = start + rows[first - 1..last].iter().map(|line| line.len()).sum::<usize>();
    Ok(match op {
        "insert_before" => start..start,
        "insert_after" => end..end,
        _ => start..end,
    })
}

pub(crate) fn apply(text: &str, args: &Value, maximum: usize) -> Result<crate::editing::Patch, String> {
    validate_patch_count(args)?;
    validate_revision(text, field(args, "revision")?)?;
    let (range, replacement) = patch_parts(args)?;
    let ranges = std::slice::from_ref(range);
    let texts = std::slice::from_ref(replacement);
    let rows = lines(text);
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    offsets.push(0);
    for line in &rows { offsets.push(offsets.last().copied().unwrap_or(0) + line.len()); }
    let crlf = text.contains("\r\n") && !text.as_bytes().iter().enumerate().any(|(i,b)| *b == b'\n' && (i == 0 || text.as_bytes()[i-1] != b'\r'));
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut resolved = Vec::new();
    let mut total = 0usize;
    for (i, (edit, replacement)) in ranges.iter().zip(texts).enumerate() {
        let result = (|| -> Result<(usize, usize, String, usize), String> {
            let (first, last, op) = resolve_patch(edit, &rows)?;
            let input = replacement.as_str().ok_or("Replacement text must be a string.")?;
            total = total.saturating_add(input.len());
            let mut new = if crlf { input.replace("\r\n", "\n").replace('\n', "\r\n") } else { input.to_owned() };
            let (start, end) = (offsets[first - 1], offsets[last]);
            let range = match op {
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
        resolved.push(result.map_err(|error| format!("{error} No changes saved."))?);
    }
    if total > MAX_NEW_BYTES { return Err("New text exceeds 128 KiB; split the patch.".into()); }
    crate::editing::assemble(text, resolved, Vec::new(), maximum, false)
}

/// Exact unchanged prefix/suffix across one observed filesystem transition.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct SourceTransition {
    pub old: String,
    pub new: String,
    pub old_lines: usize,
    pub new_lines: usize,
    pub prefix: usize,
    pub suffix: usize,
}
impl SourceTransition {
    fn between(before: &str, after: &str) -> Self {
        let a = lines(before);
        let b = lines(after);
        let prefix = a.iter().zip(&b).take_while(|(x,y)| x == y).count();
        let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x,y)| x == y).count();
        Self { old: revision(before), new: revision(after), old_lines: a.len(), new_lines: b.len(), prefix, suffix }
    }
    pub(crate) fn from_output(output: &str) -> Option<Self> {
        // The transition is metadata immediately after the edit summary,
        // never a line copied from source or an arbitrary command result.
        let raw = output.lines().nth(1)?.strip_prefix("[Source transition: ")?.strip_suffix(']')?;
        let t: Self = serde_json::from_str(raw).ok()?;
        if t.old_lines == 0 || t.new_lines == 0 || t.prefix > t.old_lines.min(t.new_lines)
            || t.suffix > t.old_lines.min(t.new_lines).saturating_sub(t.prefix) { return None; }
        Some(t)
    }
    pub(crate) fn map_line(&self, line: usize) -> Option<usize> {
        if line == 0 || line > self.old_lines { return None; }
        if line <= self.prefix { return Some(line); }
        if line > self.old_lines - self.suffix {
            return Some(self.new_lines - (self.old_lines - line));
        }
        None
    }
    fn feedback(&self) -> String {
        let meta = serde_json::to_string(self).expect("source transition is serializable");
        let mut note = format!("\n[Source transition: {meta}]\nCurrent revision: {}. Previously read exact source in unchanged ranges remains usable with this revision; copy old_text from earlier reads without rereading. ", self.new);
        if self.prefix > 0 { note.push_str(&format!("Old lines 1-{} retain their numbers. ",self.prefix)); }
        if self.suffix > 0 { note.push_str(&format!("Old lines {}-{} are now {}-{} (unchanged text). ",self.old_lines-self.suffix+1,self.old_lines,self.new_lines-self.suffix+1,self.new_lines)); }
        note.push_str("Only the changed interval needs refreshing.");
        note
    }
}

/// Read only the requested uncovered region. Preserve complete source lines
/// and verify previous source against the actual latest file.
pub(crate) fn visible_lines(output: &str) -> impl Iterator<Item=(usize,&str)> {
    output.lines().skip(1).map_while(|row| {
        let (label, body) = row.split_once('|')?;
        let line = label.split(':').next()?.parse::<usize>().ok()?;
        Some((line,body))
    })
}
pub(crate) fn source_rows(text: &str) -> Vec<&str> { lines(text).into_iter().map(body).collect() }

// Provide the new revision and actual changed neighborhood, including
// the end of the replacement and several unchanged surrounding lines.
pub(crate) fn updated(before: &str, text: &str, args: &Value, capacity: u32) -> String {
    let (first, last, op, inserted) = patch_parts(args).ok().and_then(|(range, replacement)| {
        let (first, last, op) = resolve_patch(range, &lines(before)).ok()?;
        Some((first, last, op, replacement.as_str()?.lines().count()))
    }).unwrap_or((1, 1, "replace", 0));
    let start = first.saturating_sub(4).max(1).min(line_count(text));
    let changed_at = if op == "insert_after" { last.saturating_add(1) } else { first };
    let end = changed_at.saturating_add(inserted).saturating_add(4).min(line_count(text));
    let range = serde_json::json!({"start_line":start,"end_line":end.max(start)});
    let transition = SourceTransition::between(before,text).feedback();
    match read_text(text, &range, capacity.min(4096)) {
        Ok(page) => format!("{transition}\nUpdated source anchors (first changed area):\n{page}"),
        Err(_) => format!("{transition}\nRead lines {start} through {end} for the changed area."),
    }
}

// Read a page's actual covered range, including older hash-labelled output.
// Restrict parsing to the source block so arbitrary tool prose is not source.
pub(crate) fn page_span(output: &str) -> Option<(&str, usize, usize, usize, bool)> {
    let mut rows = output.lines();
    let header = rows.next()?.strip_prefix("[Source revision: ")?;
    let (rev, rest) = header.split_once("; ")?;
    let (count, format) = rest.split_once(" lines; ")?;
    let count = count.parse::<usize>().ok()?;
    let anchors = format == "anchors are line:hash]";
    if !anchors && format != "integer line numbers]" { return None; }
    let mut first = 0;
    let mut last = 0;
    for row in rows {
        let Some((label, _)) = row.split_once('|') else { break; };
        let n = label.split(':').next()?.parse::<usize>().ok()?;
        if n == 0 || (last != 0 && n != last+1) || n > count { return None; }
        if first == 0 { first = n; }
        last = n;
    }
    (first != 0).then_some((rev, first, last, count, anchors))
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
        if text.contains('\0') || (case && !text.contains(&needle)) { continue; }
        let mut revision_cache = None;
        let file = rel.to_string_lossy().replace('\\', "/");
        for (i, line) in text.split_inclusive('\n').enumerate() {
            if cancel.load(Ordering::Relaxed) { return Err("Cancelled.".into()); }
            let matches = if case { line.contains(&needle) } else { line.to_lowercase().contains(&needle) };
            if !matches { continue; }
            let rev = revision_cache.get_or_insert_with(|| revision(&text));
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

// Incrementally scan top-level JSON fields. The ranges array is small and
// parsed exactly once when it closes, before the model starts writing texts.
// The complete tool arguments are still parsed and validated at execution.
#[derive(Default)]
pub(crate) struct Preflight {
    offset: usize, string_start: Option<usize>, escaped: bool,
    depth: usize, pending: Option<String>, key: Option<String>,
    path: Option<String>, expected: Option<String>,
    ranges_start: Option<usize>, ranges: Option<Vec<Value>>,
    flat: serde_json::Map<String, Value>, scalar_start: Option<usize>, flat_ready: bool, legacy: bool,
    checked: Option<(String, String)>, geometry_checked: bool,
}

impl Preflight {
    pub(crate) fn scan(&mut self, raw: &str, load: impl FnOnce(&str) -> Result<Option<String>, String>) -> Result<(), String> {
        for (i, c) in raw[self.offset..].char_indices() {
            let i = self.offset + i;
            if let Some(start) = self.string_start {
                if self.escaped { self.escaped = false; continue; }
                if c == '\\' { self.escaped = true; continue; }
                if c == '"' {
                    self.string_start = None;
                    // Never decode or allocate the large replacement strings
                    // in preflight; only inspect top-level metadata.
                    if self.depth == 1 {
                        if self.key.as_deref() == Some("text") { self.key = None; continue; }
                        if let Ok(value) = serde_json::from_str::<String>(&raw[start..i + 1]) {
                            if let Some(key) = self.key.take() {
                                match key.as_str() {
                                    "path" => self.path = Some(value),
                                    "revision" => self.expected = Some(value),
                                    "start" | "end" | "op" | "old_text" => { self.flat.insert(key, Value::String(value)); },
                                    _ => {}
                                }
                            } else { self.pending = Some(value); }
                        }
                    }
                }
                continue;
            }
            if let Some(start) = self.scalar_start {
                if c.is_whitespace() || matches!(c, ',' | '}') {
                    self.scalar_start = None;
                    let key = self.key.take().ok_or("Missing range field.")?;
                    let value: Value = serde_json::from_str(&raw[start..i]).map_err(|_| "Invalid line target.")?;
                    self.flat.insert(key, value);
                } else { continue; }
            }
            match c {
                '"' => { self.string_start = Some(i); self.escaped = false; }
                ':' if self.depth == 1 => {
                    self.key = self.pending.take();
                    if self.key.as_deref() == Some("text") { self.flat_ready = true; }
                }
                c if self.depth == 1 && matches!(self.key.as_deref(), Some("start" | "end" | "op")) && !c.is_whitespace() && (c.is_ascii_digit() || c == '-' || c == 'n') => {
                    self.scalar_start = Some(i);
                }
                '[' => {
                    if self.depth == 1 && self.key.take().as_deref() == Some("ranges") {
                        self.ranges_start = Some(i);
                        self.legacy = true;
                    }
                    self.depth += 1;
                }
                '{' => { self.depth += 1; }
                ']' => {
                    if self.depth == 2 {
                        if let Some(start) = self.ranges_start.take() {
                            let plan: Vec<Value> = serde_json::from_str(&raw[start..i + 1])
                                .map_err(|e| format!("Invalid range plan: {e}"))?;
                            self.ranges = Some(plan);
                            self.geometry_checked = false;
                            self.checked = None;
                        }
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                '}' => { if self.depth == 1 { self.flat_ready = true; } self.depth = self.depth.saturating_sub(1); }
                ',' if self.depth == 1 => { self.pending = None; self.key = None; }
                _ => {}
            }
        }
        self.offset = raw.len();
        if !self.legacy && self.flat_ready && (self.flat.contains_key("start") || self.flat.contains_key("old_text")) {
            let plan = vec![Value::Object(self.flat.clone())];
            if self.ranges.as_ref() != Some(&plan) {
                self.ranges = Some(plan);
                self.geometry_checked = false;
                self.checked = None;
            }
        }
        // Every patch is atomic, regardless of JSON field order or legacy flags.
        if !self.geometry_checked {
            if let Some(ranges) = &self.ranges {
                validate_plan(ranges, None)?;
                self.geometry_checked = true;
            }
        }
        if let (Some(path), Some(expected)) = (&self.path, &self.expected) {
            if let Some((checked_path, checked_rev)) = &self.checked {
                if path != checked_path || expected != checked_rev {
                    return Err("Path or revision changed during anchored edit generation; reread source.".into());
                }
            } else if let Some(ranges) = &self.ranges {
                // The caller may decline to load sensitive or batch-dependent
                // source. Geometry is still checked for every planned call.
                if let Some(text) = load(path)? {
                    validate_revision(&text, expected)?;
                    if ranges[0].get("old_text").is_none() { validate_plan(ranges, Some(&text))?; }
                }
                self.checked = Some((path.clone(), expected.clone()));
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
    fn read_pages_match_edit_anchors_at_file_boundaries() {
        for text in ["", "\n", "a\r\n", "a\n\n", "a\r\nb", "🌿\nλ"] {
            let rows = lines(text);
            assert_eq!(line_count(text), rows.len());
            let page = read_text(text, &json!({"start_line":rows.len(),"anchors":true}), 512).unwrap();
            assert!(page.contains(&anchor(rows.len(), rows.last().unwrap())));
            assert!(page.ends_with("[End of file]"));
        }
    }

    #[test]
    fn default_reads_use_compact_revision_bound_line_numbers() {
        let page = read_text("one\ntwo\n", &json!({"whole_file":true}), 4096).unwrap();
        assert!(page.contains("\n1|one\n2|two\n"));
        let patch = apply("one\ntwo\n", &json!({"revision":revision("one\ntwo\n"),"start":2,"text":"three"}), 1024).unwrap();
        assert_eq!(patch.text,"one\nthree\n");
    }

    #[test]
    fn numbered_reads_resume_at_complete_lines() {
        let text = "one\n".repeat(200);
        let page = read_text(&text, &json!({"start_line":2,"end_line":200}), 512).unwrap();
        assert!(page.contains("2|one"));
        assert!(page.contains("[Next line:"));
        assert!(!page.contains("Output truncated"));
    }
    #[test]
    fn whole_reads_return_all_lines_or_an_explicit_error() {
        let text = "one\n".repeat(650);
        let page = read_text(&text, &json!({"whole_file":true}), 32768).unwrap();
        assert!(page.contains("650|one"));
        assert!(page.ends_with("[End of file]"));
        assert!(!page.contains("[Next line:"));
        assert!(read_text(&text, &json!({"whole_file":true}), 512).is_err());
        assert!(read_text(&text, &json!({"whole_file":true,"start_line":2}), 32768).is_err());
    }

    #[test]
    fn revision_bound_single_patch_accepts_out_of_order_fields() {
        let text = "same\nsame\nkeep\n";
        let args = json!({"revision":revision(text),"ranges":[{"start":2}],"texts":["changed"]});
        let raw = format!(r#"{{"texts":["changed"],"ranges":[{{"start":2}}],"path":"a.rs","revision":"{}"}}"#, revision(text));
        let mut check = Preflight::default();
        for (i,c) in raw.char_indices() {
            check.scan(&raw[..i+c.len_utf8()], |_|Ok(Some(text.to_owned()))).unwrap();
        }
        let patch = apply(text,&args,1024).unwrap();
        assert_eq!(patch.text,"same\nchanged\nkeep\n");
        assert_eq!(patch.accepted,vec![1]);
        assert!(apply("changed\nsame\nkeep\n",&args,1024).is_err());
        assert!(updated(text,&patch.text,&args,4096).contains("Updated source anchors"));
    }

    #[test]
    fn flat_patch_validates_stream_and_rejects_stale_or_mixed_forms() {
        let text = "a\nb\nc\n";
        let args = json!({"revision":revision(text),"start":2,"end":3,"text":"new"});
        assert_eq!(apply(text,&args,1024).unwrap().text,"a\nnew\n");
        assert!(apply("different",&args,1024).is_err());
        let mut mixed = args.clone();
        mixed["ranges"] = json!([{"start":1}]);
        assert!(apply(text,&mixed,1024).is_err());
        let raw = format!(r#"{{"path":"a.rs","revision":"{}","start":2,"end":3,"text":"new"}}"#,revision(text));
        let mut check = Preflight::default();
        for (i,c) in raw.char_indices() {
            check.scan(&raw[..i+c.len_utf8()], |_|Ok(Some(text.to_owned()))).unwrap();
        }
        let bad = format!(r#"{{"path":"a.rs","revision":"{}","start":3,"end":2,"text":"#,revision(text));
        assert!(Preflight::default().scan(&bad, |_|Ok(Some(text.to_owned()))).is_err());
        let bad = format!(r#"{{"path":"a.rs","revision":"{}","start":"1:00000000","text":"#,revision(text));
        assert!(Preflight::default().scan(&bad, |_|Ok(Some(text.to_owned()))).is_err());
    }

    #[test]
    fn exact_patch_repairs_missing_brace_without_duplicate_lines() {
        let before = ".hero {\r\n    position: relative;\r\n    overflow: hidden;\r\n\r\n.hero-content {\r\n}\r\n";
        let args = json!({"revision":revision(before),"old_text":"    position: relative;\n    overflow: hidden;","text":"    position: relative;\n    overflow: hidden;\n}"});
        let patch = apply(before,&args,4096).unwrap();
        assert_eq!(patch.text,".hero {\r\n    position: relative;\r\n    overflow: hidden;\r\n}\r\n\r\n.hero-content {\r\n}\r\n");
        assert!(updated(before,&patch.text,&args,4096).contains("4|}"));
        assert!(apply(&patch.text,&args,4096).is_err());
        let delete = json!({"revision":revision(&patch.text),"old_text":"    overflow: hidden;","text":""});
        assert!(apply(&patch.text,&delete,4096).unwrap().text.contains("    position: relative;\r\n}\r\n"));
    }

    #[test]
    fn indentation_mismatch_recovers_exact_candidate_without_mutating_source() {
        let before = "  <div>\r\n      <img alt=\"cat\">\r\n  </div>\r\n";
        let args = json!({"revision":revision(before),"old_text":"<img alt=\"cat\">","text":"<img alt=\"dancing cat\">"});
        assert!(apply(before,&args,1024).is_err());
        let hint = patch_recovery(before,&args).unwrap();
        assert!(hint.contains("lines 2-2"));
        assert!(hint.contains(&serde_json::to_string("      <img alt=\"cat\">").unwrap()));
        let corrected = json!({"revision":revision(before),"start":2,"old_text":"      <img alt=\"cat\">","text":"      <img alt=\"dancing cat\">"});
        assert_eq!(apply(before,&corrected,1024).unwrap().text,"  <div>\r\n      <img alt=\"dancing cat\">\r\n  </div>\r\n");
        let ambiguous = "  <img alt=\"cat\">\n    <img alt=\"cat\">\n";
        assert!(patch_recovery(ambiguous,&args).unwrap().contains("ambiguous"));
        assert!(patch_recovery("unrelated\n",&args).is_none());
    }

    #[test]
    fn exact_patch_rejects_wrong_or_ambiguous_source() {
        let before = "same\nsame\nkeep\n";
        let mut args = json!({"revision":revision(before),"old_text":"same","text":"new"});
        assert!(apply(before,&args,1024).err().unwrap().contains("ambiguous"));
        args["start"] = json!(2);
        assert_eq!(apply(before,&args,1024).unwrap().text,"same\nnew\nkeep\n");
        args["start"] = json!(3);
        assert!(apply(before,&args,1024).is_err());
        args["old_text"] = json!("invented");
        assert!(apply(before,&args,1024).is_err());
        let empty = json!({"revision":revision(""),"old_text":"","text":"new"});
        assert_eq!(apply("",&empty,1024).unwrap().text,"new");
        let nonempty = json!({"revision":revision(before),"old_text":"","text":"new"});
        assert!(apply(before,&nonempty,1024).is_err());
    }

    #[test]
    fn default_read_fills_byte_budget_instead_of_120_line_pages() {
        let text = "a\n".repeat(582);
        let output = read_text(&text,&json!({}),32768).unwrap();
        assert_eq!(page_span(&output),Some((revision(&text).as_str(),1,582,582,false)));
        assert!(output.ends_with("[End of file]"));
        let page = read_text(&text,&json!({"start_line":101,"end_line":110}),4096).unwrap();
        assert_eq!(page_span(&page).map(|(_,a,b,_,_)|(a,b)),Some((101,110)));
    }

    #[test]
    fn local_read_defaults_to_48_lines_and_explicit_ranges_remain_exact() {
        let text = "a\n".repeat(600);
        let local = read_text(&text,&json!({"start_line":328}),32768).unwrap();
        assert_eq!(page_span(&local).map(|(_,a,b,_,_)|(a,b)),Some((328,375)));
        let explicit = read_text(&text,&json!({"start_line":328,"end_line":500}),32768).unwrap();
        assert_eq!(page_span(&explicit).map(|(_,a,b,_,_)|(a,b)),Some((328,500)));
    }

    #[test]
    fn revision_transition_preserves_only_unchanged_prefix_and_suffix() {
        let before = "a\nb\nc\nd\n";
        let after = "a\nB\ninsert\nc\nd\n";
        let t = SourceTransition::between(before,after);
        assert_eq!((t.prefix,t.suffix),(1,2));
        assert_eq!(t.map_line(1),Some(1));
        assert_eq!(t.map_line(2),None);
        assert_eq!(t.map_line(3),Some(4));
        assert_eq!(t.map_line(4),Some(5));
        let decoded = SourceTransition::from_output(&format!("Edited file{}",t.feedback())).unwrap();
        assert_eq!(decoded.new,revision(after));
        assert!(SourceTransition::from_output("1|[Source transition: x]").is_none());
    }

    #[test]
    fn repeated_lines_are_addressed_without_reproducing_source() {
        let text = "same\r\nsame\r\nend\r\n";
        let args = json!({"revision":revision(text),"ranges":[{"start":anchor(2,"same\r\n")}],"texts":["changed"]});
        let patch = apply(text,&args,1024).unwrap();
        assert_eq!(patch.text,"same\r\nchanged\r\nend\r\n");
        assert!(apply("other\r\nsame\r\nend\r\n",&args,1024).is_err());
    }
    #[test]
    fn insert_delete_and_empty_file() {
        let text = "a\nb\nc";
        let args = json!({"revision":revision(text),"ranges":[{"start":1,"op":"insert_before"}],"texts":["first"]});
        let text = apply(text,&args,1024).unwrap().text;
        let args = json!({"revision":revision(&text),"ranges":[{"start":3}],"texts":[""]});
        let text = apply(&text,&args,1024).unwrap().text;
        let args = json!({"revision":revision(&text),"ranges":[{"start":3,"op":"insert_after"}],"texts":["last"]});
        assert_eq!(apply(&text,&args,1024).unwrap().text,"first\na\nc\nlast");
        let args = json!({"revision":revision(""),"ranges":[{"start":anchor(1,"")}],"texts":["new"]});
        assert_eq!(apply("",&args,1024).unwrap().text,"new");
    }
    #[test]
    fn multiple_or_missing_patches_are_rejected_even_with_legacy_partial_flag() {
        let text = "a\nb\nc\n";
        for args in [
            json!({"revision":revision(text),"allow_partial":true,"ranges":[{"start":1},{"start":3}],"texts":["A","C"]}),
            json!({"revision":revision(text),"ranges":[{"start":1}],"texts":["A","C"]}),
            json!({"revision":revision(text),"ranges":[],"texts":[]}),
            json!({"revision":revision(text),"ranges":[{"start":1}],"texts":[]})
        ] {
            assert!(apply(text,&args,1024).err().unwrap().contains("Exactly one patch"));
        }
    }
    #[test]
    fn preflight_rejects_anchor_before_new_text() {
        let text = "a\n";
        let raw = format!(r#"{{"allow_partial":false,"path":"a.rs","revision":"{}","ranges":[{{"start":"1:00000000"}}],"texts":["#, revision(text));
        let mut check = Preflight::default();
        assert!(check.scan(&raw, |_|Ok(Some(text.to_owned()))).is_err());
    }

    #[test]
    fn preflight_rejects_multiple_ranges_before_replacement_generation() {
        let text = "a\nb\nc\n";
        for suffix in ["",r#","allow_partial":true"#] {
            let raw = format!(r#"{{"path":"a.rs","revision":"{}"{suffix},"ranges":[{{"start":1}},{{"start":3}}]"#,revision(text));
            let mut check = Preflight::default();
            assert!(check.scan(&raw, |_|Ok(Some(text.to_owned()))).unwrap_err().contains("Exactly one patch"));
            let mut batch = Preflight::default();
            assert!(batch.scan(&raw, |_|Ok(None)).unwrap_err().contains("Exactly one patch"));
        }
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
        let raw = format!(r#"{{"path":"a.rs","revision":"{}","ranges":[{{"start":"{}"}}],"texts":["quoted \" and 😀"]}}"#, revision(text), anchor(1,text));
        let mut check = Preflight::default();
        for (i,c) in raw.char_indices() {
            check.scan(&raw[..i+c.len_utf8()], |_|Ok(Some(text.to_owned()))).unwrap();
        }
    }
}
