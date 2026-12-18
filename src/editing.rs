// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Exact, bounded source replacements. Every range is resolved against the same
//! original snapshot; validation never changes the filesystem.
use std::{fs, io::Read, path::Path};

pub(crate) fn is_mutation(name: &str) -> bool {
    matches!(name, "write_file" | "apply_anchored" | "live_edit")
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

pub(crate) struct Patch {
    pub text: String,
    pub diff: String,
    pub added: usize,
    pub removed: usize,
    pub accepted: Vec<usize>,
    pub rejected: Vec<(usize, String)>,
}

impl Patch {
    pub fn report(&self) -> String {
        if self.rejected.is_empty() { return String::new(); }
        let accepted = self.accepted.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        let rejected = self.rejected.iter().map(|(i, reason)| format!("Replacement {i}: {reason}")).collect::<Vec<_>>().join("\n");
        format!("\nAccepted replacements: {accepted}.\nNot applied:\n{rejected}\nRead the affected source and retry ONLY the rejected replacements; do not regenerate or repeat accepted changes.")
    }
}

// Half-open ranges, with coincident insertions treated as conflicts.
// Shared by streamed plan validation and final patch assembly.
pub(crate) fn ranges_overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    b.0 < a.1 || (a.0 == a.1 && a.0 == b.0)
}

pub(crate) fn assemble(original: &str, mut resolved: Vec<(usize, usize, String, usize)>,
    mut rejected: Vec<(usize, String)>, max: usize, partial: bool) -> Result<Patch, String> {
    if original.len() > max { return Err("File exceeds editing size limit.".into()); }
    resolved.sort_by_key(|r| (r.0, r.1));
    // Reject every member of an overlap, rather than choosing one arbitrarily.
    let mut conflicts = vec![false; resolved.len()];
    for i in 0..resolved.len() {
        for j in i + 1..resolved.len() {
            let a = &resolved[i];
            let b = &resolved[j];
            if b.0 > a.1 { break; }
            let overlap = ranges_overlap((a.0, a.1), (b.0, b.1));
            if !overlap { continue; }
            conflicts[i] = true;
            conflicts[j] = true;
        }
    }
    let mut index = 0;
    resolved.retain(|entry| {
        let conflict = conflicts[index];
        index += 1;
        if conflict { rejected.push((entry.3, "overlaps another replacement; use nonoverlapping ranges in the same original revision, or combine the changes.".to_owned())); }
        !conflict
    });
    rejected.sort_by_key(|r| r.0);
    let mut accepted: Vec<_> = resolved.iter().map(|r| r.3).collect();
    accepted.sort_unstable();
    if !rejected.is_empty() && (!partial || resolved.is_empty()) {
        let failures = rejected.iter().map(|(i, reason)| format!("Replacement {i}: {reason}")).collect::<Vec<_>>().join("\n");
        let valid = accepted.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        return Err(format!("Patch validation failed; no changes saved.\n{failures}\nValidated but not saved: {}. If replacements are independent, retry with allow_partial=true; otherwise correct the rejected fragments and keep the validated fragments unchanged.", if valid.is_empty() { "none" } else { &valid }));
    }
    let added = resolved.iter().map(|r| r.2.len()).sum::<usize>();
    let removed = resolved.iter().map(|r| r.1 - r.0).sum::<usize>();
    let size = original.len().saturating_sub(removed).saturating_add(added);
    if size > max { return Err("Edited file would exceed size limit.".into()); }
    let mut text = String::with_capacity(size);
    let mut diff = String::new();
    let mut cursor = 0;
    let mut line = 1;
    for (start, end, new, _) in resolved {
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
    Ok(Patch { text, diff, added, removed, accepted, rejected })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembly_rejects_overlaps_without_mutation() {
        let edits = vec![(0, 3, "X".into(), 1), (2, 5, "Y".into(), 2), (7, 11, "LAST".into(), 3)];
        assert!(assemble("abcdef last", edits.clone(), Vec::new(), 1024, false).is_err());
        let patch = assemble("abcdef last", edits, Vec::new(), 1024, true).unwrap();
        assert_eq!(patch.text, "abcdef LAST");
        assert_eq!(patch.accepted, vec![3]);
        assert_eq!(patch.rejected.len(), 2);
    }
}
