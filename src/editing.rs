// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Exact, bounded source replacements. Every range is resolved against the same
//! original snapshot; validation never changes the filesystem.
use serde_json::Value;
use std::{fs, io::Read, path::Path};

const MAX_EDITS: usize = 32;
const MAX_PATCH_BYTES: usize = 128 * 1024;

pub(crate) fn is_mutation(name: &str) -> bool {
    matches!(name, "write_file" | "edit_file" | "apply_patch")
}

pub(crate) struct Replacement<'a> {
    old: &'a str,
    new: &'a str,
}

pub(crate) fn parse<'a>(name: &str, args: &'a Value) -> Result<Vec<Replacement<'a>>, String> {
    let items: &[Value] = match name {
        "edit_file" => std::slice::from_ref(args),
        "apply_patch" => args["edits"].as_array().ok_or("edits must be an array.")?,
        _ => return Err("Unknown editing operation.".into()),
    };
    if items.is_empty() || items.len() > MAX_EDITS {
        return Err(format!("Provide 1 to {MAX_EDITS} exact replacements."));
    }
    let mut total = 0usize;
    let mut replacements = Vec::with_capacity(items.len());
    for item in items {
        let old = item["old_text"].as_str().ok_or("Missing old_text.")?;
        let new = item["new_text"].as_str().ok_or("Missing new_text.")?;
        if old.is_empty() {
            return Err("old_text cannot be empty. Include nearby unchanged source to insert code.".into());
        }
        total = total.saturating_add(old.len()).saturating_add(new.len());
        if total > MAX_PATCH_BYTES {
            return Err("Patch exceeds 128 KiB of replacement text; split into smaller operations.".into());
        }
        replacements.push(Replacement { old, new });
    }
    Ok(replacements)
}

pub(crate) fn read_source(path: &Path, max: usize) -> Result<String, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| format!("Existing file required: {e}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("Editing requires an existing regular file.".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return Err("Redirected file cannot be edited.".into()); }
    }
    if metadata.len() > max as u64 { return Err("File exceeds editing size limit.".into()); }
    let mut bytes = Vec::new();
    fs::File::open(path).map_err(|e| e.to_string())?.take(max as u64 + 1)
        .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > max { return Err("File exceeds editing size limit.".into()); }
    String::from_utf8(bytes).map_err(|_| "Editing requires a UTF-8 text file.".into())
}

fn add_diff(out: &mut String, old: &str, new: &str) {
    for line in old.split_inclusive('\n') {
        out.push_str("- "); out.push_str(line.trim_end_matches(['\r', '\n'])); out.push('\n');
    }
    for line in new.split_inclusive('\n') {
        out.push_str("+ "); out.push_str(line.trim_end_matches(['\r', '\n'])); out.push('\n');
    }
}

pub(crate) fn preview(name: &str, args: &Value) -> Result<String, String> {
    let replacements = parse(name, args)?;
    let mut diff = format!("{}\n", args["path"].as_str().unwrap_or("?"));
    for (i, edit) in replacements.iter().enumerate() {
        diff.push_str(&format!("@@ Replacement {} @@\n", i + 1));
        add_diff(&mut diff, edit.old, edit.new);
    }
    Ok(diff)
}

pub(crate) struct Patch {
    pub text: String,
    pub diff: String,
    pub added: usize,
    pub removed: usize,
}

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

pub(crate) fn apply(original: &str, replacements: &[Replacement<'_>], max: usize) -> Result<Patch, String> {
    if original.len() > max { return Err("File exceeds editing size limit.".into()); }
    // Models often emit LF even on Windows. Normalize fragments only if the
    // existing file consistently uses CRLF; mixed line endings stay exact.
    let windows_lines = original.contains("\r\n") &&
        !original.as_bytes().iter().enumerate().any(|(i, b)| *b == b'\n' && (i == 0 || original.as_bytes()[i - 1] != b'\r'));
    let mut resolved = Vec::with_capacity(replacements.len());
    let mut added = 0usize;
    let mut removed = 0usize;
    for (i, replacement) in replacements.iter().enumerate() {
        let old = if windows_lines { crlf(replacement.old) } else { replacement.old.to_owned() };
        let new = if windows_lines { crlf(replacement.new) } else { replacement.new.to_owned() };
        let start = original.find(&old).ok_or_else(|| format!(
            "Replacement {}: old_text not found. Read the current file and use an exact source fragment.", i + 1))?;
        // Check overlapping occurrences too: e.g. "aba" in "ababa".
        let next = start + old.chars().next().ok_or("Empty old_text.")?.len_utf8();
        if original[next..].contains(&old) {
            return Err(format!("Replacement {}: old_text is ambiguous. Include more unique surrounding source.", i + 1));
        }
        let end = start + old.len();
        added = added.saturating_add(new.len());
        removed = removed.saturating_add(old.len());
        resolved.push((start, end, new));
    }
    resolved.sort_by_key(|r| r.0);
    if resolved.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err("Patch replacements overlap. Combine overlapping changes into one exact replacement.".into());
    }
    let size = original.len().saturating_sub(removed).saturating_add(added);
    if size > max { return Err("Edited file would exceed size limit.".into()); }
    let mut text = String::with_capacity(size);
    let mut diff = String::new();
    let mut cursor = 0;
    let mut line = 1;
    for (start, end, new) in resolved {
        let unchanged = &original[cursor..start];
        line += unchanged.bytes().filter(|b| *b == b'\n').count();
        text.push_str(unchanged);
        text.push_str(&new);
        diff.push_str(&format!("@@ Original line {line} @@\n"));
        let old = &original[start..end];
        add_diff(&mut diff, old, &new);
        line += old.bytes().filter(|b| *b == b'\n').count();
        cursor = end;
    }
    text.push_str(&original[cursor..]);
    Ok(Patch { text, diff, added, removed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn precise_patch_keeps_unrelated_bytes_and_crlf() {
        let source = "before\r\nold\r\nmiddle\r\nremove\r\nafter\r\n";
        let args = json!({"edits":[{"old_text":"old","new_text":"new\nextra"},{"old_text":"remove\n","new_text":""}]});
        let patch = apply(source, &parse("apply_patch", &args).unwrap(), 1024).unwrap();
        assert_eq!(patch.text, "before\r\nnew\r\nextra\r\nmiddle\r\nafter\r\n");
        assert!(patch.diff.contains("@@ Original line 2 @@"));
    }
    #[test]
    fn rejects_missing_ambiguous_overlapping_and_empty_matches() {
        for (source, edits) in [
            ("abc", json!([{"old_text":"missing","new_text":"x"}])),
            ("ababa", json!([{"old_text":"aba","new_text":"x"}])),
            ("abcdef", json!([{"old_text":"abc","new_text":"x"},{"old_text":"cde","new_text":"y"}])),
        ] {
            let args = json!({"edits":edits});
            assert!(apply(source, &parse("apply_patch", &args).unwrap(), 1024).is_err());
        }
        assert!(parse("edit_file", &json!({"old_text":"","new_text":"x"})).is_err());
    }
    #[test]
    fn matches_original_snapshot_not_prior_replacements() {
        let args = json!({"edits":[{"old_text":"red","new_text":"blue"},{"old_text":"blue","new_text":"green"}]});
        let patch = apply("red blue", &parse("apply_patch", &args).unwrap(), 1024).unwrap();
        assert_eq!(patch.text, "blue green");
    }
}
