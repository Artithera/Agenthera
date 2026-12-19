// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! In memory editing. All ranges refer to the immutable disk snapshot.
use std::{
    collections::{BTreeMap, HashMap},
    hash::{Hash, Hasher},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;

const FULL_REWRITE_MAX_BYTES: usize = 2_400;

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

#[derive(Debug)]
pub(crate) struct Diff {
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

        // Bound the LCS table for large unrelated documents. The fallback
        // counts the changed middle as a block without allocating diff rows.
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
        let (mut added, mut removed) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                i += 1;
                j += 1;
            } else if i < a.len()
                && (j == b.len()
                    || table
                        .as_ref()
                        .is_none_or(|t| t[(i + 1) * width + j] >= t[i * width + j + 1]))
            {
                removed += 1;
                i += 1;
            } else {
                added += 1;
                j += 1;
            }
        }

        Self { added, removed }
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

fn explicitly_requests_full_rewrite(instruction: &str) -> bool {
    let instruction = instruction.to_ascii_lowercase();
    let rewrite_action = [
        "rewrite",
        "replace",
        "rebuild",
        "redesign",
        "recreate",
        "start over",
    ]
    .iter()
    .any(|action| instruction.contains(action));
    let whole_file_scope = [
        "entire file",
        "whole file",
        "entire document",
        "whole document",
        "entire source",
        "whole source",
        "entire stylesheet",
        "whole stylesheet",
        "entire script",
        "whole script",
        "entire page",
        "whole page",
        "all file contents",
        "all document contents",
        "all source contents",
        "all of the file",
        "all of the document",
    ]
    .iter()
    .any(|scope| instruction.contains(scope));
    rewrite_action && whole_file_scope
}

impl Plan {
    /// A new file is inherently a complete-document draft. It does not use
    /// the existing-file Full strategy intent gate or its 2,400-byte limit.
    pub fn new_file(capacity: u32) -> Result<Self, String> {
        let budget = (capacity as usize)
            .saturating_sub(1536)
            .saturating_mul(2)
            .min(256 * 1024);
        if budget < 256 {
            return Err("Increase model context capacity for live editing.".into());
        }
        Ok(Self {
            strategy: Strategy::Full,
            first: 0,
            end: 0,
        })
    }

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
        // Full mode is an explicit opt-in for tiny, complete-file rewrites.
        // Auto and localized edits always use the safer line-addressed protocol.
        let strategy = match requested {
            "auto" | "incremental" => Strategy::Incremental,
            "full" if !whole => return Err(
                "Full editing requires an unbounded complete-file rewrite with no selected line range. Use incremental editing for localized changes.".into(),
            ),
            "full" if !explicitly_requests_full_rewrite(instruction) => return Err(
                "Full strategy requires the instruction to explicitly request rewriting the entire file or document. Use auto/incremental for additions, modifications, and other localized changes.".into(),
            ),
            "full" if original.len() <= FULL_REWRITE_MAX_BYTES => Strategy::Full,
            "full" => return Err(format!(
                "Full editing is reserved for explicit complete-file rewrites no larger than {FULL_REWRITE_MAX_BYTES} bytes. Use incremental editing.",
            )),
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

    pub fn reconcile_full(&mut self, answer: &str) -> Result<Option<Change>, String> {
        if self.begin.strategy != Strategy::Full {
            return Err("Only full replacements can be reconciled.".into());
        }
        if self.working == answer {
            return Ok(None);
        }
        self.change(0..self.working.len(), answer.to_owned()).map(Some)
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

    fn trim_repeated_closing_tags(
        &self,
        start: usize,
        end: usize,
        text: &str,
    ) -> Result<String, String> {
        if text.is_empty() || !markup_source(&self.begin.path) {
            return Ok(text.to_owned());
        }
        let start_line = self
            .index
            .binary_search(&start)
            .map_err(|_| "Edit start is not an original line boundary.")?;
        let end_line = self
            .index
            .binary_search(&end)
            .map_err(|_| "Edit end is not an original line boundary.")?;
        let original: Vec<_> = self.begin.original.split_inclusive('\n').collect();
        let inserted: Vec<_> = text.split_inclusive('\n').collect();
        let repeats_before = start_line > 0
            && inserted
                .first()
                .zip(original.get(start_line - 1))
                .is_some_and(|(new, old)| {
                    closing_markup_tag(new).is_some_and(|tag| {
                        closing_markup_tag(old).is_some_and(|prior| prior == tag)
                    })
                });
        let repeats_after =
            inserted
                .last()
                .zip(original.get(end_line))
                .is_some_and(|(new, old)| {
                    closing_markup_tag(new)
                        .is_some_and(|tag| closing_markup_tag(old).is_some_and(|next| next == tag))
                });
        let first = usize::from(repeats_before);
        let last = inserted.len().saturating_sub(usize::from(repeats_after));
        Ok(inserted.get(first..last).unwrap_or_default().concat())
    }

    fn reject_unchanged_context(&self, start: usize, end: usize, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let start_line = self.index.binary_search(&start)
            .map_err(|_| "Edit start is not an original line boundary.")?;
        let end_line = self.index.binary_search(&end)
            .map_err(|_| "Edit end is not an original line boundary.")?;
        let original: Vec<_> = self.begin.original.split_inclusive('\n').collect();
        let inserted: Vec<_> = text.split_inclusive('\n').collect();

        let prefix_limit = start_line.min(inserted.len()).min(8);
        for count in 2..=prefix_limit {
            if original[start_line - count..start_line] == inserted[..count] {
                return Err(
                    "Replacement repeats unchanged lines before its selected range. Use the exact start line and omit surrounding context.".into(),
                );
            }
        }

        let suffix_limit = original.len().saturating_sub(end_line).min(inserted.len()).min(8);
        for count in 2..=suffix_limit {
            if original[end_line..end_line + count] == inserted[inserted.len() - count..] {
                return Err(
                    "Replacement repeats unchanged lines after its selected range. The end line is an exclusive boundary; omit surrounding context.".into(),
                );
            }
        }
        Ok(())
    }

    fn edit_text(&self, start: usize, end: usize, raw: &str) -> Result<String, String> {
        let text = normalize_eol(raw, &self.begin.original);
        let text = self.trim_repeated_closing_tags(start, end, &text)?;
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
        self.reject_unchanged_context(start, end, &text)?;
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
        validate_candidate(&self.begin.path, &self.begin.original, &self.working)?;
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

fn markup_source(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "html" | "htm" | "xhtml" | "xml" | "jsx" | "tsx" | "vue" | "svelte"
    )
}

fn code_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
        "rs" | "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "py" | "go" | "java"
            | "kt" | "kts" | "cs" | "c" | "h" | "cc" | "cpp" | "hpp" | "swift"
            | "php" | "rb" | "scala" | "ex" | "exs" | "vue" | "svelte"
    )
}

fn has_new_duplicate_declaration_block(original: &str, working: &str) -> bool {
    fn declaration(line: &str) -> bool {
        let line = line.trim_start();
        [
            "fn ", "pub fn ", "pub(crate) fn ", "pub(super) fn ", "async fn ",
            "pub async fn ", "function ", "export function ", "class ", "export class ",
            "def ", "async def ", "struct ", "pub struct ", "enum ", "pub enum ",
            "interface ", "type ", "const ", "static ", "func ", "sub ", "procedure ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
    }

    fn counts(text: &str) -> HashMap<(usize, u64), usize> {
        let lines: Vec<_> = text.lines().collect();
        let mut result = HashMap::new();
        if lines.len() > 50_000 {
            return result;
        }
        for width in 2..=8.min(lines.len()) {
            for window in lines.windows(width) {
                if !window.iter().any(|line| declaration(line)) {
                    continue;
                }
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                window.hash(&mut hasher);
                *result.entry((width, hasher.finish())).or_default() += 1;
            }
        }
        result
    }

    let before = counts(original);
    counts(working).into_iter().any(|(block, count)| {
        count > 1 && count > before.get(&block).copied().unwrap_or(0)
    })
}

fn validate_candidate(path: &Path, original: &str, working: &str) -> Result<(), String> {
    let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    if markup_source(path) {
        validate_markup_closing_tags(original, working)?;
    }
    match extension.as_str() {
        "rs" => {
            syn::parse_file(working)
                .map_err(|error| format!("Generated Rust source has a syntax error: {error}. No changes saved."))?;
        }
        "json" => {
            serde_json::from_str::<serde_json::Value>(working)
                .map_err(|error| format!("Generated JSON is invalid: {error}. No changes saved."))?;
        }
        "toml" => {
            toml::from_str::<toml::Value>(working)
                .map_err(|error| format!("Generated TOML is invalid: {error}. No changes saved."))?;
        }
        _ => {}
    }
    if code_source(path) && has_new_duplicate_declaration_block(original, working) {
        return Err(
            "Generated source repeats a declaration block that was not duplicated in the original file. No changes saved. Retry with a narrower range and do not reproduce unchanged code.".into(),
        );
    }
    Ok(())
}

fn closing_markup_tag(line: &str) -> Option<&str> {
    let tag = line.trim().strip_prefix("</")?.strip_suffix('>')?.trim();
    (!tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')))
    .then_some(tag)
}

fn is_void_markup_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn validate_markup_closing_tags(original: &str, working: &str) -> Result<(), String> {
    fn counts(source: &str) -> std::collections::HashMap<String, (usize, usize)> {
        let mut result = std::collections::HashMap::new();
        let mut cursor = 0;
        while let Some(relative) = source[cursor..].find('<') {
            let start = cursor + relative;
            if source[start..].starts_with("<!--") {
                cursor = source[start + 4..]
                    .find("-->")
                    .map_or(source.len(), |end| start + 4 + end + 3);
                continue;
            }
            let mut name_start = start + 1;
            let closing = source[name_start..].starts_with('/');
            if closing {
                name_start += 1;
            }
            let Some(first) = source[name_start..].chars().next() else {
                break;
            };
            if !first.is_ascii_alphabetic() && first != '_' {
                cursor = name_start;
                continue;
            }
            let name_end = source[name_start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')))
                .map_or(source.len(), |end| name_start + end);
            let name = &source[name_start..name_end];
            let Some(tag_end_rel) = source[name_end..].find('>') else {
                break;
            };
            let tag_end = name_end + tag_end_rel;
            if closing {
                result.entry(name.to_owned()).or_insert((0, 0)).1 += 1;
            } else if !source[name_end..tag_end].trim_end().ends_with('/')
                && !is_void_markup_element(name)
            {
                result.entry(name.to_owned()).or_insert((0, 0)).0 += 1;
            }
            cursor = tag_end + 1;
        }
        result
    }
    let before = counts(original);
    for (tag, (opened, closed)) in counts(working) {
        let old = before.get(&tag).copied().unwrap_or_default();
        let old_unmatched_open = old.0.saturating_sub(old.1);
        let old_unmatched_close = old.1.saturating_sub(old.0);
        if opened.saturating_sub(closed) > old_unmatched_open {
            return Err(format!("Generated markup adds an unmatched opening tag <{tag}>. No changes saved. Preserve its matching closing tag."));
        }
        if closed.saturating_sub(opened) > old_unmatched_close {
            return Err(format!("Generated markup adds an unmatched closing tag </{tag}>. No changes saved. Keep the existing boundary tag outside the edited range instead of duplicating it."));
        }
    }
    Ok(())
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
        let instruction = if strategy == "full" {
            "Rewrite the entire document"
        } else {
            "change source"
        };
        let plan = Plan::new(source, strategy, 8192, instruction, None, None).unwrap();
        Buffer::new(
            1,
            PathBuf::from("example.txt"),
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
    fn incremental_edits_trim_a_closing_tag_repeated_at_the_unchanged_boundary() {
        let source = "<section>\n  <p>Old</p>\n</section>\n<footer>\n";
        let mut b = buffer(source, "incremental");
        b.begin.path = PathBuf::from("index.html");
        let change = b.edit(edit(2, 3, "  <p>New</p>\n</section>\n")).unwrap();
        assert_eq!(change.text, "  <p>New</p>\n");
        assert_eq!(b.working, "<section>\n  <p>New</p>\n</section>\n<footer>\n");
        let mut crlf = buffer("<section>\r\n  <p>Old</p>\r\n</section>\r\n", "incremental");
        crlf.begin.path = PathBuf::from("index.html");
        crlf.edit(edit(2, 3, "  <p>New</p>\n</section>\n")).unwrap();
        assert_eq!(crlf.working, "<section>\r\n  <p>New</p>\r\n</section>\r\n");

        let mut plain_text = buffer(source, "incremental");
        let unchanged_tag = plain_text
            .edit(edit(2, 3, "  <p>New</p>\n</section>\n"))
            .unwrap();
        assert!(unchanged_tag.text.ends_with("</section>\n"));
    }

    #[test]
    fn incremental_edits_reject_unchanged_context_outside_the_range() {
        let source = "fn outer() {\n    let value = 1;\n}\nfn next() {}\n";
        let mut suffix = buffer(source, "incremental");
        let error = suffix
            .edit(edit(2, 3, "    let value = 2;\n}\nfn next() {}\n"))
            .unwrap_err();
        assert!(error.contains("unchanged lines after"));
        assert_eq!(suffix.working, source);

        let mut prefix = buffer(source, "incremental");
        let error = prefix
            .edit(edit(3, 4, "fn outer() {\n    let value = 1;\nclosed\n"))
            .unwrap_err();
        assert!(error.contains("unchanged lines before"));
        assert_eq!(prefix.working, source);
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
    fn full_reconciliation_replaces_replayed_continuation_text() {
        let mut b = buffer("old\n", "full");
        b.append("value = value = 42\n").unwrap();
        let correction = b.reconcile_full("value = 42\n").unwrap().unwrap();
        assert_eq!(correction.range, 0.."value = value = 42\n".len());
        assert_eq!(b.working, "value = 42\n");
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
    fn full_markup_rejects_an_extra_unmatched_closing_tag() {
        let original = "<section>\n  <p>Old</p>\n</section>\n";
        let mut invalid = buffer(original, "full");
        invalid.begin.path = PathBuf::from("index.html");
        invalid
            .append("<section>\n  <p>New</p>\n</section>\n</section>\n")
            .unwrap();
        let error = invalid.finish().unwrap_err();
        assert!(error.contains("unmatched closing tag </section>"));
        assert_eq!(invalid.begin.original.as_ref(), original);
        let mut unclosed = buffer(original, "full");
        unclosed.begin.path = PathBuf::from("index.html");
        unclosed
            .append("<section>\n  <p>New</p>\n</section>\n<aside>New\n")
            .unwrap();
        assert!(unclosed
            .finish()
            .unwrap_err()
            .contains("unmatched opening tag <aside>"));

        let mut balanced = buffer(original, "full");
        balanced.begin.path = PathBuf::from("index.html");
        balanced
            .append("<section>\n  <p>New</p>\n</section>\n<aside>New</aside>\n<img src=\"preview.png\">\n<br>\n")
            .unwrap();
        balanced.finish().unwrap();

        let mut jsx = buffer(original, "full");
        jsx.begin.path = PathBuf::from("component.tsx");
        jsx.append("<section>\n  <p>New</p>\n</section>\n</section>\n")
            .unwrap();
        assert!(jsx
            .finish()
            .unwrap_err()
            .contains("unmatched closing tag </section>"));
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
    fn new_files_use_complete_document_generation_without_rewrite_intent() {
        let plan = Plan::new_file(8192).unwrap();
        assert_eq!(plan.strategy, Strategy::Full);
        assert_eq!(plan.bounds(), (1, 1));
        assert!(plan.source("").is_empty());
        assert!(Plan::new_file(512).is_err());
    }

    #[test]
    fn auto_uses_incremental_for_small_localized_changes() {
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
    fn full_requires_an_explicit_small_unbounded_whole_file_rewrite() {
        let small = "x".repeat(FULL_REWRITE_MAX_BYTES);
        let full = Plan::new(
            &small,
            "full",
            8192,
            "Rewrite the entire document",
            None,
            None,
        )
        .unwrap();
        assert_eq!(full.strategy, Strategy::Full);

        let too_large = "x".repeat(FULL_REWRITE_MAX_BYTES + 1);
        let error = Plan::new(
            &too_large,
            "full",
            8192,
            "Rewrite the entire document",
            None,
            None,
        )
        .unwrap_err();
        assert!(error.contains("no larger than 2400 bytes"));

        let localized = Plan::new(
            "fn run() {}\n",
            "full",
            8192,
            "Rewrite the entire file",
            Some(1),
            Some(1),
        )
        .unwrap_err();
        assert!(localized.contains("no selected line range"));

        let partial_instruction = Plan::new(
            "fn run() {}\n",
            "full",
            8192,
            "Add a helper function and update the existing one",
            None,
            None,
        )
        .unwrap_err();
        assert!(partial_instruction.contains("explicitly request rewriting the entire file"));

        let auto = Plan::new(
            &small,
            "auto",
            8192,
            "Rewrite the entire document",
            None,
            None,
        )
        .unwrap();
        assert_eq!(auto.strategy, Strategy::Incremental);
    }

    #[test]
    fn new_javascript_declarations_are_not_mistaken_for_duplicate_blocks() {
        let original = "document.addEventListener('DOMContentLoaded', function() {\n});\n";
        let working = concat!(
            "document.addEventListener('DOMContentLoaded', function() {\n",
            "    const cursor = document.createElement('div');\n",
            "    const animateCursor = function() { requestAnimationFrame(animateCursor); };\n",
            "    const typeWriter = function() { headerTitle.textContent = 'Goby'; };\n",
            "});\n",
        );
        assert!(!has_new_duplicate_declaration_block(original, working));
        validate_candidate(Path::new("script.js"), original, working).unwrap();
    }

    #[test]
    fn rejects_invalid_rust_and_newly_duplicated_declarations() {
        let mut invalid = buffer("fn main() {}\n", "full");
        invalid.begin.path = PathBuf::from("example.rs");
        invalid.append("fn broken( {\n").unwrap();
        assert!(invalid.finish().unwrap_err().contains("Rust source has a syntax error"));

        let source = "fn run() {\n    let value = 1;\n}\n";
        let mut duplicated = buffer(source, "full");
        duplicated.begin.path = PathBuf::from("example.rs");
        duplicated.append(&format!("{source}{source}")).unwrap();
        assert!(duplicated.finish().unwrap_err().contains("repeats a declaration block"));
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
    fn diff_counts_added_and_removed_lines_without_rendering_rows() {
        let old = "a\nb\nc\nd";
        let new = "a\nB\nc\nD\n";
        let diff = Diff::between(old, new);
        assert_eq!((diff.added, diff.removed), (2, 2));

        let insertion = Diff::between("a\n", "a\nb\n");
        assert_eq!((insertion.added, insertion.removed), (1, 0));

        let deletion = Diff::between("a\nb\n", "a\n");
        assert_eq!((deletion.added, deletion.removed), (0, 1));

        let unchanged = Diff::between("", "");
        assert_eq!((unchanged.added, unchanged.removed), (0, 0));
    }
}
