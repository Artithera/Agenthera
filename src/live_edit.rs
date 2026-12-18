// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! In memory editing. All ranges refer to the immutable disk snapshot.
use std::{collections::BTreeMap, ops::Range, path::PathBuf, sync::Arc};

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Strategy {
    Full,
    Incremental,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Generating,
    Ready,
    Approved,
    Committed,
    Unchanged,
    Rejected,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Progress {
    Connecting,
    Reasoning(usize),
    Generating(usize),
    Utility,
}

#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub range: Range<usize>,
    pub text: String,
    pub revision: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Begin {
    pub id: u64,
    pub path: PathBuf,
    pub original: Arc<str>,
    pub original_revision: String,
    pub strategy: Strategy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineKind {
    Same,
    Added,
    Removed,
}

#[derive(Clone, Debug)]
pub(crate) struct DiffLine {
    pub kind: LineKind,
    pub old: Option<usize>,
    pub new: Option<usize>,
}

#[derive(Debug)]
pub(crate) struct Diff {
    pub lines: Vec<DiffLine>,
    pub added: usize,
    pub removed: usize,
}

impl Diff {
    pub fn between(original: &str, working: &str) -> Self {
        let old: Vec<_> = original.split_inclusive('\n').collect();
        let new: Vec<_> = working.split_inclusive('\n').collect();
        let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let a = &old[prefix..old.len() - suffix];
        let b = &new[prefix..new.len() - suffix];
        let mut lines = Vec::with_capacity(old.len().saturating_add(new.len()));
        for i in 0..prefix {
            lines.push(DiffLine {
                kind: LineKind::Same,
                old: Some(i),
                new: Some(i),
            });
        }
        // Bound the LCS table for large unrelated documents. The fallback is
        // still an exact diff, with the changed middle represented as a block.
        let width = b.len() + 1;
        let cells = (a.len() + 1).checked_mul(width).filter(|n| *n <= 1_000_000);
        let mut table = cells.map(|n| vec![0u32; n]);
        if let Some(t) = &mut table {
            for i in (0..a.len()).rev() {
                for j in (0..b.len()).rev() {
                    t[i * width + j] = if a[i] == b[j] {
                        t[(i + 1) * width + j + 1] + 1
                    } else {
                        t[(i + 1) * width + j].max(t[i * width + j + 1])
                    };
                }
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                lines.push(DiffLine {
                    kind: LineKind::Same,
                    old: Some(prefix + i),
                    new: Some(prefix + j),
                });
                i += 1;
                j += 1;
            } else if i < a.len()
                && (j == b.len()
                    || table
                        .as_ref()
                        .is_none_or(|t| t[(i + 1) * width + j] >= t[i * width + j + 1]))
            {
                lines.push(DiffLine {
                    kind: LineKind::Removed,
                    old: Some(prefix + i),
                    new: None,
                });
                i += 1;
            } else {
                lines.push(DiffLine {
                    kind: LineKind::Added,
                    old: None,
                    new: Some(prefix + j),
                });
                j += 1;
            }
        }
        for k in 0..suffix {
            lines.push(DiffLine {
                kind: LineKind::Same,
                old: Some(old.len() - suffix + k),
                new: Some(new.len() - suffix + k),
            });
        }
        let added = lines.iter().filter(|l| l.kind == LineKind::Added).count();
        let removed = lines.iter().filter(|l| l.kind == LineKind::Removed).count();
        Self {
            lines,
            added,
            removed,
        }
    }

    pub fn unified(&self, original: &str, working: &str) -> String {
        let old: Vec<_> = original.split_inclusive('\n').collect();
        let new: Vec<_> = working.split_inclusive('\n').collect();
        let mut out = String::from("--- original\n+++ modified\n");
        use std::fmt::Write as _;
        let _ = writeln!(
            out,
            "@@ -{},{} +{},{} @@",
            usize::from(!old.is_empty()),
            old.len(),
            usize::from(!new.is_empty()),
            new.len()
        );
        for line in &self.lines {
            let (prefix, text) = match line.kind {
                LineKind::Same => (' ', old[line.old.unwrap()]),
                LineKind::Removed => ('-', old[line.old.unwrap()]),
                LineKind::Added => ('+', new[line.new.unwrap()]),
            };
            out.push(prefix);
            out.push_str(text);
            if !text.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
        out
    }
}

fn offsets(text: &str) -> Vec<usize> {
    let mut result = vec![0];
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        result.push(offset);
    }
    result
}

#[derive(Debug)]
pub(crate) struct Plan {
    pub strategy: Strategy,
    first: usize,
    end: usize,
}

impl Plan {
    /// Reserve room for instructions and output. Large files use a bounded
    /// original line window, optionally selected by the calling agent.
    pub fn new(
        original: &str,
        requested: &str,
        capacity: u32,
        instruction: &str,
        start: Option<usize>,
        end: Option<usize>,
    ) -> Result<Self, String> {
        let index = offsets(original);
        let count = index.len() - 1;
        let budget = (capacity as usize)
            .saturating_sub(1536)
            .saturating_mul(2)
            .min(256 * 1024);
        if budget < 256 {
            return Err("Increase model context capacity for live editing.".into());
        }
        let whole = original.len() <= budget && start.is_none() && end.is_none();
        let localized = instruction
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| {
                matches!(
                    word.to_ascii_lowercase().as_str(),
                    "function"
                        | "method"
                        | "symbol"
                        | "variable"
                        | "block"
                        | "line"
                        | "lines"
                        | "rename"
                        | "import"
                        | "handler"
                )
            });
        let strategy = match requested {
            "auto" => if whole && original.len() <= 2400 && !localized { Strategy::Full } else { Strategy::Incremental },
            "full" if whole => Strategy::Full,
            "full" => return Err("Full editing requires the complete file to fit the context. Use incremental editing.".into()),
            "incremental" => Strategy::Incremental,
            _ => return Err("Unknown live editing strategy.".into()),
        };
        if strategy == Strategy::Full {
            return Ok(Self {
                strategy,
                first: 0,
                end: count,
            });
        }
        // Numbered source can be much larger than the file when lines are
        // short. Budget the actual representation sent to the model.
        let mut rendered = vec![0usize];
        for (i, w) in index.windows(2).enumerate() {
            let line = &original[w[0]..w[1]];
            let size =
                (i + 1).to_string().len() + 1 + line.len() + usize::from(!line.ends_with('\n'));
            rendered.push(rendered[i].saturating_add(size));
        }
        if start.is_some() || end.is_some() {
            let first = start
                .unwrap_or(1)
                .checked_sub(1)
                .ok_or("Line numbers start at one.")?;
            let last = end.unwrap_or(count);
            if first > last || last > count || (count != 0 && first == last) {
                return Err("Invalid original line window.".into());
            }
            if rendered[last] - rendered[first] > budget {
                return Err("Selected line window exceeds the model context budget.".into());
            }
            return Ok(Self {
                strategy,
                first,
                end: last,
            });
        }
        if whole && rendered[count] <= budget {
            return Ok(Self {
                strategy,
                first: 0,
                end: count,
            });
        }
        // Pick a bounded window near terms from the instruction. Explicit
        // windows remain available when the caller knows the relevant lines.
        let terms: Vec<_> = instruction
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| s.len() >= 4)
            .take(16)
            .map(str::to_lowercase)
            .collect();
        let scores: Vec<usize> = index
            .windows(2)
            .map(|w| {
                let line = original[w[0]..w[1]].to_lowercase();
                terms
                    .iter()
                    .filter(|term| line.contains(term.as_str()))
                    .count()
            })
            .collect();
        let (mut left, mut score, mut best) = (0, 0, (0, 0, 0));
        for right in 0..count {
            score += scores[right];
            while left <= right && rendered[right + 1] - rendered[left] > budget {
                score -= scores[left];
                left += 1;
            }
            if left <= right
                && (score > best.0 || (score == best.0 && right + 1 - left > best.2 - best.1))
            {
                best = (score, left, right + 1);
            }
        }
        if best.1 == best.2 && count != 0 {
            return Err("A source line exceeds the live editing context budget.".into());
        }
        Ok(Self {
            strategy,
            first: best.1,
            end: best.2,
        })
    }

    pub fn source(&self, original: &str) -> String {
        if self.strategy == Strategy::Full {
            return original.to_owned();
        }
        let index = offsets(original);
        let mut result = String::new();
        for i in self.first..self.end {
            use std::fmt::Write as _;
            let _ = write!(result, "{}|{}", i + 1, &original[index[i]..index[i + 1]]);
            if !original[index[i]..index[i + 1]].ends_with('\n') {
                result.push('\n');
            }
        }
        result
    }

    pub fn bounds(&self) -> (usize, usize) {
        (self.first + 1, self.end + 1)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    start: usize,
    end: usize,
    text: String,
}

pub(crate) struct Buffer {
    pub begin: Begin,
    pub working: String,
    pub revision: u64,
    pub status: Status,
    pub diff: Option<Arc<Diff>>,
    original_hash: blake3::Hash,
    index: Vec<usize>,
    edits: BTreeMap<usize, (usize, usize)>,
    pending: bool,
    bounds: (usize, usize),
    limit: usize,
}

impl Buffer {
    pub fn new(id: u64, path: PathBuf, original: String, plan: &Plan, limit: usize) -> Self {
        let original_hash = blake3::hash(original.as_bytes());
        let index = offsets(&original);
        let working = if plan.strategy == Strategy::Full {
            String::new()
        } else {
            original.clone()
        };
        let begin = Begin {
            id,
            path,
            original_revision: crate::source::revision(&original),
            original: Arc::from(original),
            strategy: plan.strategy,
        };
        Self {
            begin,
            working,
            revision: 0,
            status: Status::Generating,
            diff: None,
            original_hash,
            index,
            edits: BTreeMap::new(),
            pending: false,
            bounds: plan.bounds(),
            limit,
        }
    }

    fn change(&mut self, range: Range<usize>, text: String) -> Result<Change, String> {
        if self.status != Status::Generating {
            return Err("Transaction is not generating.".into());
        }
        if range.start > range.end
            || range.end > self.working.len()
            || !self.working.is_char_boundary(range.start)
            || !self.working.is_char_boundary(range.end)
        {
            return Err("Invalid working range.".into());
        }
        let size = self
            .working
            .len()
            .saturating_sub(range.len())
            .saturating_add(text.len());
        if size > self.limit {
            return Err("Edited document exceeds the size limit.".into());
        }
        self.working.replace_range(range.clone(), &text);
        self.revision += 1;
        Ok(Change {
            range,
            text,
            revision: self.revision,
        })
    }

    pub fn append(&mut self, text: &str) -> Result<Change, String> {
        if self.begin.strategy != Strategy::Full {
            return Err("Unexpected full document data.".into());
        }
        let end = self.working.len();
        self.change(end..end, text.to_owned())
    }

    fn edit_range(&self, first: usize, last: usize) -> Result<(usize, usize, usize), String> {
        if self.begin.strategy != Strategy::Incremental {
            return Err("Unexpected incremental edit.".into());
        }
        if self.pending {
            return Err("An incremental edit is already in progress.".into());
        }
        if first < self.bounds.0 || last > self.bounds.1 || first > last {
            return Err("Edit is outside the supplied original line window.".into());
        }
        let start = *self
            .index
            .get(first - 1)
            .ok_or("Invalid original start line.")?;
        let end = *self
            .index
            .get(last - 1)
            .ok_or("Invalid original end line.")?;
        if self.edits.iter().any(|(&a, &(b, _))| {
            a == start
                || (a < end && start < b)
                || (start == end && a < start && start < b)
                || (a == b && start < a && a < end)
        }) {
            return Err("Edits overlap in the original snapshot.".into());
        }
        let mut position = start as i128;
        for (&a, &(b, inserted)) in self.edits.range(..start) {
            position += inserted as i128 - (b - a) as i128;
        }
        let position = usize::try_from(position).map_err(|_| "Invalid working offset.")?;
        Ok((start, end, position))
    }

    fn edit_text(&self, start: usize, end: usize, raw: &str) -> Result<String, String> {
        let text = normalize_eol(raw, &self.begin.original);
        if end < self.begin.original.len() && !text.is_empty() && !text.ends_with('\n') {
            return Err("Replacement before another line must end with a newline.".into());
        }
        if start == end
            && start == self.begin.original.len()
            && start > 0
            && !self.begin.original.ends_with('\n')
            && !text.is_empty()
            && !text.starts_with('\n')
        {
            return Err("Appending after an unterminated line requires a leading newline.".into());
        }
        Ok(text)
    }

    pub fn edit(&mut self, edit: Edit) -> Result<Change, String> {
        let (start, end, position) = self.edit_range(edit.start, edit.end)?;
        let text = self.edit_text(start, end, &edit.text)?;
        let change = self.change(position..position + (end - start), text)?;
        self.edits.insert(start, (end, change.text.len()));
        Ok(change)
    }

    fn begin_preview(&mut self, edit: &Edit) -> Result<(Preview, Change), String> {
        let (start, end, position) = self.edit_range(edit.start, edit.end)?;
        let change = self.change(position..position + (end - start), String::new())?;
        self.pending = true;
        Ok((Preview {
            first: edit.start, last: edit.end, start, end, position, length: 0,
            reading: true, decoder: JsonString::default(), text: String::new(),
        }, change))
    }

    fn finish_preview(&mut self, preview: Preview, edit: Edit) -> Result<Option<Change>, String> {
        let range = preview.position..preview.position + preview.length;
        if !self.pending || preview.reading || edit.start != preview.first || edit.end != preview.last
            || self.working.get(range.clone()) != Some(edit.text.as_str())
        {
            return Err("Incremental preview did not match the completed edit.".into());
        }
        let text = self.edit_text(preview.start, preview.end, &edit.text)?;
        let length = text.len();
        let correction = if text != edit.text { Some(self.change(range, text)?) } else { None };
        self.edits.insert(preview.start, (preview.end, length));
        self.pending = false;
        Ok(correction)
    }

    pub fn finish(&mut self) -> Result<(Option<Change>, Arc<Diff>), String> {
        if self.status != Status::Generating {
            return Err("Transaction is not generating.".into());
        }
        if self.pending {
            return Err("Incremental generation ended with an incomplete edit.".into());
        }
        if self.begin.strategy == Strategy::Incremental && self.edits.is_empty() {
            return Err("No complete edits were generated.".into());
        }
        if self.begin.strategy == Strategy::Full && self.working.is_empty() {
            return Err(
                "The replacement document is empty. Use an explicit deletion instead.".into(),
            );
        }
        if self.working.contains('\0') {
            return Err("The resulting document contains a NUL byte.".into());
        }
        let fence = "\u{60}\u{60}\u{60}";
        if self.begin.strategy == Strategy::Full
            && self.working.trim_start().starts_with(fence)
            && self.working.trim_end().ends_with(fence)
            && !self.begin.original.trim_start().starts_with(fence)
        {
            return Err(
                "The model returned a fenced document. Retry without Markdown fences.".into(),
            );
        }
        let normalized = normalize_eol(&self.working, &self.begin.original);
        let correction = if normalized != self.working {
            Some(self.change(0..self.working.len(), normalized)?)
        } else {
            None
        };
        if self.working == self.begin.original.as_ref() {
            return Err("No changes needed.".into());
        }
        let diff = Arc::new(Diff::between(&self.begin.original, &self.working));
        self.diff = Some(diff.clone());
        self.status = Status::Ready;
        Ok((correction, diff))
    }

    pub fn matches_disk(&self, text: &str) -> bool {
        blake3::hash(text.as_bytes()) == self.original_hash && text == self.begin.original.as_ref()
    }

    pub fn approve(&mut self) -> Result<(), String> {
        if self.status != Status::Ready {
            return Err("Only a validated transaction can be approved.".into());
        }
        self.status = Status::Approved;
        Ok(())
    }
}

fn normalize_eol(text: &str, original: &str) -> String {
    let bytes = original.as_bytes();
    let crlf = original.contains("\r\n")
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| *b != b'\n' || (i > 0 && bytes[i - 1] == b'\r'));
    if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

#[derive(Clone, Copy, Default)]
enum StringState {
    #[default]
    Text,
    Escape,
    Hex(u16, u8, Option<u16>),
    LowSlash(u16),
    LowU(u16),
}

#[derive(Default)]
pub(crate) struct JsonString(StringState);

impl JsonString {
    pub(crate) fn push(&mut self, c: char, out: &mut String) -> Result<(), String> {
        use StringState::*;
        let invalid = || "Invalid escape in incremental edit.".to_owned();
        self.0 = match self.0 {
            Text => match c {
                '\\' => Escape,
                c if c < ' ' => return Err(invalid()),
                c => { out.push(c); Text }
            },
            Escape => match c {
                'u' => Hex(0, 0, None),
                c => {
                    out.push(match c {
                        '"' => '"', '\\' => '\\', '/' => '/', 'b' => '\u{8}',
                        'f' => '\u{c}', 'n' => '\n', 'r' => '\r', 't' => '\t',
                        _ => return Err(invalid()),
                    });
                    Text
                }
            },
            Hex(value, digits, high) => {
                let digit = c.to_digit(16).ok_or_else(invalid)? as u16;
                let value = (value << 4) | digit;
                if digits < 3 {
                    Hex(value, digits + 1, high)
                } else if let Some(high) = high {
                    if !(0xdc00..=0xdfff).contains(&value) { return Err(invalid()); }
                    let scalar = 0x10000 + (((high as u32 - 0xd800) << 10) | (value as u32 - 0xdc00));
                    out.push(char::from_u32(scalar).ok_or_else(invalid)?);
                    Text
                } else if (0xd800..=0xdbff).contains(&value) {
                    LowSlash(value)
                } else {
                    out.push(char::from_u32(value as u32).ok_or_else(invalid)?);
                    Text
                }
            }
            LowSlash(high) if c == '\\' => LowU(high),
            LowU(high) if c == 'u' => Hex(0, 0, Some(high)),
            _ => return Err(invalid()),
        };
        Ok(())
    }

    pub(crate) fn complete(&self) -> bool { matches!(self.0, StringState::Text) }
}

struct Preview {
    first: usize,
    last: usize,
    start: usize,
    end: usize,
    position: usize,
    length: usize,
    reading: bool,
    decoder: JsonString,
    text: String,
}

/// Frames JSON objects and previews text when the line bounds arrive first.
/// The complete object is still validated before the edit can be approved.
#[derive(Default)]
pub(crate) struct Decoder {
    frame: String,
    depth: usize,
    quoted: bool,
    escaped: bool,
    preview: Option<Preview>,
}

impl Decoder {
    fn flush_preview(
        &mut self, buffer: &mut Buffer, publish: &mut impl FnMut(Change) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(preview) = &mut self.preview {
            if !preview.text.is_empty() {
                let text = std::mem::take(&mut preview.text);
                let position = preview.position + preview.length;
                let length = text.len();
                let change = buffer.change(position..position, text)?;
                preview.length += length;
                publish(change)?;
            }
        }
        Ok(())
    }

    pub fn push(
        &mut self,
        chunk: &str,
        buffer: &mut Buffer,
        mut publish: impl FnMut(Change) -> Result<(), String>,
    ) -> Result<(), String> {
        for c in chunk.chars() {
            if self.depth == 0 {
                if c.is_whitespace() {
                    continue;
                }
                if c != '{' {
                    return Err("Expected a JSON edit object.".into());
                }
            }
            self.frame.push(c);
            if self.frame.len() > 4 * 1024 * 1024 {
                return Err("Incremental edit exceeds the size limit.".into());
            }
            if let Some(preview) = &mut self.preview {
                if preview.reading {
                    if c == '"' && !self.escaped {
                        if !preview.decoder.complete() {
                            return Err("Incomplete escape in incremental edit.".into());
                        }
                        preview.reading = false;
                    } else {
                        preview.decoder.push(c, &mut preview.text)?;
                    }
                }
            }
            if self.quoted {
                if self.escaped {
                    self.escaped = false;
                } else if c == '\\' {
                    self.escaped = true;
                } else if c == '"' {
                    self.quoted = false;
                }
            } else {
                match c {
                    '"' => {
                        self.quoted = true;
                        let prefix = &self.frame[..self.frame.len() - 1];
                        let text_field = prefix.trim_end().strip_suffix(':')
                            .is_some_and(|p| p.trim_end().ends_with("\"text\""));
                        if text_field && self.preview.is_none() {
                            // A valid empty value proves that start and end have
                            // already arrived. Other field orders use the full frame.
                            if let Ok(edit) = serde_json::from_str::<Edit>(&format!("{}\"}}", self.frame)) {
                                let (preview, change) = buffer.begin_preview(&edit)?;
                                self.preview = Some(preview);
                                publish(change)?;
                            }
                        }
                    }
                    '{' => self.depth += 1,
                    '}' => {
                        self.depth -= 1;
                        if self.depth == 0 {
                            let edit: Edit = serde_json::from_str(&self.frame)
                                .map_err(|e| format!("Invalid incremental edit: {e}"))?;
                            self.flush_preview(buffer, &mut publish)?;
                            self.frame.clear();
                            if let Some(preview) = self.preview.take() {
                                if let Some(change) = buffer.finish_preview(preview, edit)? { publish(change)?; }
                            } else {
                                publish(buffer.edit(edit)?)?;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        self.flush_preview(buffer, &mut publish)?;
        Ok(())
    }

    pub fn finish(&self) -> Result<(), String> {
        if self.depth == 0 && self.frame.is_empty() {
            Ok(())
        } else {
            Err("Incremental generation ended with an incomplete edit.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(source: &str, strategy: &str) -> Buffer {
        let plan = Plan::new(source, strategy, 8192, "change source", None, None).unwrap();
        Buffer::new(
            1,
            PathBuf::from("example.rs"),
            source.to_owned(),
            &plan,
            4096,
        )
    }

    fn edit(start: usize, end: usize, text: &str) -> Edit {
        Edit {
            start,
            end,
            text: text.to_owned(),
        }
    }

    #[test]
    fn edits_use_one_snapshot_even_when_received_out_of_order() {
        let mut b = buffer("one\ntwo\nthree\nfour\n", "incremental");
        b.edit(edit(3, 4, "THREE\nextra\n")).unwrap();
        b.edit(edit(1, 2, "ONE\n")).unwrap();
        b.edit(edit(2, 3, "")).unwrap();
        b.edit(edit(5, 5, "five\n")).unwrap();
        assert_eq!(b.working, "ONE\nTHREE\nextra\nfour\nfive\n");
        assert_eq!(&*b.begin.original, "one\ntwo\nthree\nfour\n");
        assert_eq!(b.revision, 4);
        let (_, diff) = b.finish().unwrap();
        assert_eq!((diff.added, diff.removed), (4, 3));
        assert!(diff
            .unified(&b.begin.original, &b.working)
            .contains("+THREE\n"));
        assert!(b.edit(edit(1, 2, "bad\n")).is_err());
        b.approve().unwrap();
        assert!(b.approve().is_err());
    }

    #[test]
    fn rejects_conflicts_invalid_ranges_and_missing_line_endings() {
        let mut b = buffer("a\nb\nc\n", "incremental");
        b.edit(edit(2, 4, "BC\n")).unwrap();
        for e in [
            edit(2, 2, "x\n"),
            edit(3, 3, "x\n"),
            edit(1, 3, "x\n"),
            edit(0, 1, ""),
            edit(4, 5, ""),
            edit(3, 2, ""),
        ] {
            assert!(b.edit(e).is_err());
        }
        assert_eq!(b.working, "a\nBC\n");
        let mut b = buffer("a\nb", "incremental");
        assert!(b.edit(edit(1, 2, "x")).is_err());
        assert!(b.edit(edit(3, 3, "x")).is_err());
        b.edit(edit(3, 3, "\nx")).unwrap();
        assert_eq!(b.working, "a\nb\nx");
    }

    #[test]
    fn streaming_decodes_every_unicode_and_escape_boundary() {
        let input = r#"{"start":1,"end":2,"text":"雪 \ud83d\ude80 \"quoted\" \\ path\n"}
{"start":2,"end":3,"text":"é\n"}"#;
        for split in 0..=input.len() {
            if !input.is_char_boundary(split) {
                continue;
            }
            let mut b = buffer("a\nb\n", "incremental");
            let mut decoder = Decoder::default();
            let mut revisions = Vec::new();
            decoder
                .push(&input[..split], &mut b, |c| {
                    revisions.push(c.revision);
                    Ok(())
                })
                .unwrap();
            decoder
                .push(&input[split..], &mut b, |c| {
                    revisions.push(c.revision);
                    Ok(())
                })
                .unwrap();
            decoder.finish().unwrap();
            assert_eq!(revisions, (1..=b.revision).collect::<Vec<_>>());
            assert!(b.revision >= 4);
            assert_eq!(b.working, "雪 🚀 \"quoted\" \\ path\né\n");
        }
        let mut b = buffer("a\nb\n", "incremental");
        let mut decoder = Decoder::default();
        for c in input.chars() {
            decoder
                .push(c.encode_utf8(&mut [0; 4]), &mut b, |_| Ok(()))
                .unwrap();
        }
        decoder.finish().unwrap();
    }

    #[test]
    fn incomplete_and_malformed_streams_cannot_finish() {
        let mut b = buffer("a\n", "incremental");
        let mut decoder = Decoder::default();
        decoder
            .push(r#"{"start":1,"end":2,"text":"x"#, &mut b, |_| Ok(()))
            .unwrap();
        assert!(decoder.finish().is_err());
        assert!(b.finish().is_err());
        for input in [
            r#"{"start":1,"end":2,"text":"x\n","extra":1}"#,
            r#"{"start":1,"end":2,"text":"\ud800"}"#,
            "\u{60}\u{60}\u{60}",
            r#"{"start":1}"#,
        ] {
            let mut b = buffer("a\n", "incremental");
            assert!(Decoder::default().push(input, &mut b, |_| Ok(())).is_err());
            assert!(b.finish().is_err());
        }
    }

    #[test]
    fn previews_partial_text_and_validates_before_finishing() {
        let mut b = buffer("one\r\ntwo\r\nthree\r\n", "incremental");
        let mut decoder = Decoder::default();
        let mut visible = b.begin.original.to_string();
        let mut apply = |change: Change| {
            visible.replace_range(change.range, &change.text);
            Ok(())
        };
        decoder.push(r#"{"end":3,"start":2,"text":"new\n\ud83d"#, &mut b, &mut apply).unwrap();
        assert_eq!(visible, "one\r\nnew\nthree\r\n");
        assert!(b.finish().is_err());
        decoder.push(r#"\ude80\n"}"#, &mut b, |change| {
            visible.replace_range(change.range, &change.text);
            Ok(())
        }).unwrap();
        decoder.finish().unwrap();
        assert_eq!(visible, "one\r\nnew\r\n🚀\r\nthree\r\n");
        assert_eq!(visible, b.working);
        b.finish().unwrap();
    }

    #[test]
    fn accepts_text_before_bounds_and_rejects_invalid_preview() {
        let mut b = buffer("a\nb\n", "incremental");
        let mut decoder = Decoder::default();
        decoder.push(r#"{"text":"B\n","start":2,"end":3}"#, &mut b, |_| Ok(())).unwrap();
        decoder.finish().unwrap();
        assert_eq!(b.working, "a\nB\n");
        b.finish().unwrap();

        let mut b = buffer("a\nb\n", "incremental");
        let mut decoder = Decoder::default();
        assert!(decoder.push(r#"{"start":1,"end":2,"text":"A\n","extra":1}"#, &mut b, |_| Ok(())).is_err());
        assert!(b.finish().is_err());
        assert!(b.approve().is_err());
    }

    #[test]
    fn full_stream_isolated_and_bound_to_original_revision() {
        let mut a = buffer("old\r\n", "full");
        let b = buffer("old\r\n", "full");
        a.append("new").unwrap();
        a.append("\n").unwrap();
        assert!(a.matches_disk("old\r\n"));
        assert!(!a.matches_disk("external\r\n"));
        assert!(b.working.is_empty());
        let (correction, diff) = a.finish().unwrap();
        assert!(correction.is_some());
        assert_eq!(a.working, "new\r\n");
        assert_eq!((diff.added, diff.removed), (1, 1));
        assert!(b.status == Status::Generating);
        a.status = Status::Cancelled;
        assert!(a.approve().is_err());
        assert!(a.append("late").is_err());
    }

    #[test]
    fn validates_complete_documents_and_limits() {
        let mut b = buffer("old\n", "full");
        b.append("bad\0text").unwrap();
        assert!(b.finish().is_err());
        let mut b = buffer("old\n", "full");
        b.append("\u{60}\u{60}\u{60}rust\ncode\n\u{60}\u{60}\u{60}")
            .unwrap();
        assert!(b.finish().is_err());
        let mut b = buffer("old\n", "full");
        assert!(b.append(&"x".repeat(4097)).is_err());
        assert!(b.working.is_empty());
        assert!(b.approve().is_err());
    }

    #[test]
    fn localized_requests_prefer_incremental_editing() {
        let plan = Plan::new(
            "fn run() {}\n",
            "auto",
            4096,
            "Fix the run function",
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.strategy, Strategy::Incremental);
    }

    #[test]
    fn short_lines_are_bounded_by_numbered_source_size() {
        let source = "\n".repeat(3000);
        let plan = Plan::new(&source, "incremental", 4096, "change", None, None).unwrap();
        assert!(plan.source(&source).len() <= 5120);
        assert!(plan.bounds().1 <= 3001);
        assert!(Plan::new(&source, "incremental", 4096, "change", Some(1), Some(3000)).is_err());
    }

    #[test]
    fn large_files_use_bounded_original_windows() {
        let source = (0..2000)
            .map(|i| format!("line {i} {}\n", if i == 1700 { "needle" } else { "value" }))
            .collect::<String>();
        let plan = Plan::new(&source, "auto", 2048, "needle", None, None).unwrap();
        assert_eq!(plan.strategy, Strategy::Incremental);
        assert!(plan.source(&source).contains("1701|line 1700 needle"));
        assert!(Plan::new(&source, "full", 2048, "", None, None).is_err());
        let selected = Plan::new(&source, "incremental", 4096, "", Some(1701), Some(1701)).unwrap();
        assert_eq!(selected.bounds(), (1701, 1702));
        let mut b = Buffer::new(2, PathBuf::from("large.rs"), source, &selected, 65536);
        assert!(b.edit(edit(1, 2, "x\n")).is_err());
        b.edit(edit(1701, 1702, "changed\n")).unwrap();
    }

    #[test]
    fn diff_keeps_unchanged_lines_and_handles_missing_final_newline() {
        let old = "a\nb\nc\nd";
        let new = "a\nB\nc\nD\n";
        let d = Diff::between(old, new);
        assert_eq!((d.added, d.removed), (2, 2));
        assert_eq!(
            d.lines.iter().filter(|l| l.kind == LineKind::Same).count(),
            2
        );
        assert!(d.unified(old, new).contains("No newline at end of file"));
        assert!(Diff::between("", "").lines.is_empty());
    }
}
