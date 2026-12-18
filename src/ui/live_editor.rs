// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::{
    source_syntax, syntax_set, syntax_themes, Color32, FontId, RichText, Vec2, GREEN, MUTED, RED,
    TEXT, PURPLE,
};
use crate::live_edit::{Begin, Change, Diff, LineKind, Progress, Status, Strategy};
use eframe::egui;
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Arc, time::Instant};
use syntect::{easy::HighlightLines, highlighting::HighlightState, parsing::ParseState};

const CHECKPOINT: usize = 32;
const HIGHLIGHT_WORK: usize = 192;

#[derive(Default)]
struct Highlights {
    jobs: Vec<egui::text::LayoutJob>,
    checkpoints: Vec<(usize, HighlightState, ParseState)>,
    active: Option<HighlightLines<'static>>,
}

impl Highlights {
    fn invalidate(&mut self, line: usize) {
        if self.jobs.len() <= line {
            return;
        }
        if let Some(i) = self.checkpoints.iter().rposition(|(n, _, _)| *n <= line) {
            let (n, highlight, parse) = &self.checkpoints[i];
            self.jobs.truncate(*n);
            self.active = Some(HighlightLines::from_state(
                &syntax_themes().themes["base16-ocean.dark"],
                highlight.clone(),
                parse.clone(),
            ));
            self.checkpoints.truncate(i + 1);
        } else {
            self.jobs.clear();
            self.checkpoints.clear();
            self.active = None;
        }
    }

    fn ensure(&mut self, doc: &Document, target: usize, work: &mut usize) {
        let syntax = syntax_set();
        let theme = &syntax_themes().themes["base16-ocean.dark"];
        if self.active.is_none() {
            self.active = Some(HighlightLines::new(
                source_syntax(syntax, &doc.language, &doc.text),
                theme,
            ));
        }
        while self.jobs.len() < target.min(doc.starts.len()) && *work > 0 {
            let raw = doc.line(self.jobs.len());
            let visible = raw.trim_end_matches(['\r', '\n']);
            let mut padded = String::new();
            let input = if raw.ends_with('\n') {
                raw
            } else {
                padded.push_str(raw);
                padded.push('\n');
                &padded
            };
            let mut job = egui::text::LayoutJob::default();
            let mut left = visible.len();
            // Extremely long lines are displayed as text without parsing.
            if input.len() > 16_384 {
                job = plain_line(visible);
            } else {
                match self.active.as_mut().unwrap().highlight_line(input, syntax) {
                    Ok(spans) => {
                        for (style, span) in spans {
                            let n = left.min(span.len());
                            if n == 0 {
                                break;
                            }
                            job.append(
                                &span[..n],
                                0.0,
                                egui::text::TextFormat {
                                    font_id: FontId::monospace(13.0),
                                    color: Color32::from_rgb(
                                        style.foreground.r,
                                        style.foreground.g,
                                        style.foreground.b,
                                    ),
                                    ..Default::default()
                                },
                            );
                            left -= n;
                        }
                    }
                    Err(_) => job = plain_line(visible),
                }
            }
            self.jobs.push(job);
            *work -= 1;
            if self.jobs.len().is_multiple_of(CHECKPOINT) {
                let (highlight, parse) = self.active.take().unwrap().state();
                self.active = Some(HighlightLines::from_state(
                    theme,
                    highlight.clone(),
                    parse.clone(),
                ));
                self.checkpoints.push((self.jobs.len(), highlight, parse));
            }
        }
    }
}

fn plain_line(text: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut end = text.len().min(16_384);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let format = egui::text::TextFormat {
        font_id: FontId::monospace(13.0),
        color: TEXT,
        ..Default::default()
    };
    job.append(&text[..end], 0.0, format.clone());
    if end < text.len() {
        job.append("…", 0.0, format);
    }
    job
}

struct Document {
    text: String,
    starts: Vec<usize>,
    touched: Vec<bool>,
    language: String,
    highlights: Highlights,
}

impl Document {
    fn new(text: String, language: String) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter_map(|(i, b)| (b == b'\n').then_some(i + 1)),
        );
        let touched = vec![false; starts.len()];
        Self {
            text,
            starts,
            touched,
            language,
            highlights: Default::default(),
        }
    }

    fn line(&self, n: usize) -> &str {
        let Some(&start) = self.starts.get(n) else {
            return "";
        };
        &self.text[start..self.starts.get(n + 1).copied().unwrap_or(self.text.len())]
    }

    fn apply(&mut self, change: &Change) -> bool {
        let r = &change.range;
        if r.start > r.end
            || r.end > self.text.len()
            || !self.text.is_char_boundary(r.start)
            || !self.text.is_char_boundary(r.end)
        {
            return false;
        }
        let first = self.starts.partition_point(|n| *n <= r.start);
        let last = self.starts.partition_point(|n| *n <= r.end);
        let line = first - 1;
        let end_line = last - 1;
        let shift = change.text.len() as i128 - r.len() as i128;
        for n in &mut self.starts[last..] {
            *n = (*n as i128 + shift) as usize;
        }
        let added: Vec<_> = change
            .text
            .bytes()
            .enumerate()
            .filter_map(|(i, b)| (b == b'\n').then_some(r.start + i + 1))
            .collect();
        let added_lines = added.len();
        self.starts.splice(first..last, added);
        self.touched
            .splice(line..=end_line, std::iter::repeat_n(true, added_lines + 1));
        self.highlights.invalidate(line);
        self.text.replace_range(r.clone(), &change.text);
        true
    }

    fn ensure(&mut self, target: usize, work: &mut usize) {
        // Temporarily move the cache so it can read the document independently.
        let mut cache = std::mem::take(&mut self.highlights);
        cache.ensure(self, target, work);
        self.highlights = cache;
    }

    fn job(&self, n: usize) -> egui::text::LayoutJob {
        self.highlights
            .jobs
            .get(n)
            .cloned()
            .unwrap_or_else(|| plain_line(self.line(n).trim_end_matches(['\r', '\n'])))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Modified,
    Original,
    Diff,
}

struct View {
    path: String,
    file_path: PathBuf,
    original_revision: String,
    original: Document,
    modified: Document,
    revision: u64,
    status: Status,
    detail: String,
    diff: Option<Arc<Diff>>,
    tab: Tab,
    invalid: bool,
    follow: bool,
    jump_to: Option<usize>,
    progress: Progress,
    started: Instant,
}

impl View {
    fn new(begin: Begin) -> Self {
        let path = begin.path.display().to_string();
        let original = Document::new(begin.original.to_string(), path.clone());
        let modified = Document::new(
            if begin.strategy == Strategy::Full {
                String::new()
            } else {
                begin.original.to_string()
            },
            path.clone(),
        );
        Self {
            path,
            file_path: begin.path,
            original_revision: begin.original_revision,
            original,
            modified,
            revision: 0,
            status: Status::Generating,
            detail: String::new(),
            diff: None,
            tab: Tab::Modified,
            invalid: false,
            follow: true,
            jump_to: None,
            progress: Progress::Connecting,
            started: Instant::now(),
        }
    }

    fn change(&mut self, change: Change) {
        if self.invalid || change.revision != self.revision + 1 || !self.modified.apply(&change) {
            self.invalid = true;
            self.detail = "The live view lost synchronization. Reject this edit and retry.".into();
            return;
        }
        self.revision = change.revision;
        let end = change.range.start + change.text.len();
        self.jump_to = Some(
            self.modified
                .starts
                .partition_point(|n| *n <= end)
                .saturating_sub(1),
        );
    }
}

#[derive(Default)]
pub(super) struct Editors {
    views: BTreeMap<u64, View>,
    selected: Option<u64>,
    open: bool,
}

impl Editors {
    pub fn begin(&mut self, begin: Begin) {
        let id = begin.id;
        if self.views.len() >= 8 {
            if let Some(old) = self
                .views
                .iter()
                .find(|(_, v)| {
                    !matches!(
                        v.status,
                        Status::Generating | Status::Ready | Status::Approved
                    )
                })
                .map(|(id, _)| *id)
            {
                self.views.remove(&old);
            }
        }
        self.views.insert(id, View::new(begin));
        self.selected = Some(id);
        self.open = false;
    }

    pub fn progress(&mut self, id: u64, progress: Progress) {
        if let Some(view) = self.views.get_mut(&id) {
            if view.status == Status::Generating { view.progress = progress; }
        }
    }

    pub fn path(&self, id: u64) -> Option<&Path> {
        self.views.get(&id).map(|view| view.file_path.as_path())
    }

    pub fn close_window(&mut self) { self.open = false; }

    pub fn close_draft(&mut self, id: u64) {
        if self.views.get(&id).is_some_and(|view| view.status == Status::Generating) {
            self.end(id, Status::Cancelled, "Draft ended before the edit was validated.".into());
        }
    }

    pub fn change(&mut self, id: u64, change: Change) {
        if let Some(view) = self.views.get_mut(&id) {
            view.change(change);
        }
    }

    pub fn ready(&mut self, id: u64, diff: Arc<Diff>) {
        if let Some(view) = self.views.get_mut(&id) {
            view.diff = Some(diff);
            view.status = Status::Ready;
            view.tab = Tab::Diff;
            self.selected = Some(id);
        }
    }

    pub fn end(&mut self, id: u64, status: Status, detail: String) {
        if let Some(view) = self.views.get_mut(&id) {
            view.status = status;
            view.detail = detail;
            if matches!(
                status,
                Status::Cancelled | Status::Rejected | Status::Failed | Status::Unchanged
            ) {
                view.modified =
                    Document::new(view.original.text.clone(), view.original.language.clone());
                view.diff = None;
                view.tab = Tab::Original;
            }
        }
    }

    pub fn has_views(&self) -> bool {
        !self.views.is_empty()
    }

    pub fn contains(&self, id: u64) -> bool { self.views.contains_key(&id) }
    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn show_inline(&mut self, ui: &mut egui::Ui, id: u64, pending: bool) -> Option<bool> {
        let Some(view) = self.views.get_mut(&id) else {
            ui.weak("This live edit is no longer available.");
            return if pending && ui.button("Reject").clicked() { Some(false) } else { None };
        };
        ui.horizontal_wrapped(|ui| {
            let status = match view.status {
                Status::Generating => "Generating preview",
                Status::Ready => "Awaiting approval",
                Status::Approved => "Saving",
                Status::Committed => "Committed",
                Status::Unchanged => "Unchanged",
                Status::Rejected => "Rejected",
                Status::Cancelled => "Cancelled",
                Status::Failed => "Failed",
            };
            ui.colored_label(if view.status == Status::Committed { GREEN } else { PURPLE }, status);
            ui.selectable_value(&mut view.tab, Tab::Modified, "Modified");
            ui.selectable_value(&mut view.tab, Tab::Original, "Original");
            ui.add_enabled_ui(view.diff.is_some(), |ui| { ui.selectable_value(&mut view.tab, Tab::Diff, "Diff"); });
            if view.status == Status::Generating { ui.checkbox(&mut view.follow, "Follow"); }
            if let Some(diff) = &view.diff {
                ui.colored_label(GREEN, format!("+{}", diff.added));
                ui.colored_label(RED, format!("−{}", diff.removed));
            }
        });
        if view.status == Status::Generating {
            let stage = match view.progress {
                Progress::Connecting => "Waiting for model".to_owned(),
                Progress::Reasoning(bytes) => format!("Model reasoning · {bytes} bytes"),
                Progress::Generating(bytes) => format!("Generating edit · {bytes} bytes"),
                Progress::Utility => "Running utility".to_owned(),
            };
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(format!("{stage} · {}s", view.started.elapsed().as_secs())).color(MUTED));
            });
        }
        let mut decision = None;
        if pending {
            ui.horizontal(|ui| {
                if ui.add_enabled(view.status == Status::Ready && !view.invalid, egui::Button::new("Approve and save")).clicked() {
                    view.status = Status::Approved;
                    decision = Some(true);
                }
                if ui.button("Reject").clicked() { decision = Some(false); }
            });
        } else if view.invalid || !view.detail.is_empty() {
            ui.label(RichText::new(&view.detail).color(if view.invalid || view.status == Status::Failed { RED } else { MUTED }));
        }
        ui.separator();
        let height = 23.0;
        let count = match view.tab {
            Tab::Modified => view.modified.starts.len(),
            Tab::Original => view.original.starts.len(),
            Tab::Diff => view.diff.as_ref().map_or(0, |d| d.lines.len()),
        };
        let mut scroll = egui::ScrollArea::both().id_salt(("inline_live", id, view.tab as u8)).auto_shrink([false, false]);
        if view.follow && view.status == Status::Generating && view.tab == Tab::Modified {
            if let Some(line) = view.jump_to.take() {
                scroll = scroll.vertical_scroll_offset((line as f32 * height - ui.available_height() * 0.7).max(0.0));
            }
        }
        scroll.show_rows(ui, height, count, |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut work = HIGHLIGHT_WORK;
            match view.tab {
                Tab::Modified => show_document(ui, &mut view.modified, range, height, &mut work, true, 17.0),
                Tab::Original => show_document(ui, &mut view.original, range, height, &mut work, false, 17.0),
                Tab::Diff => if let Some(diff) = &view.diff {
                    show_diff(ui, diff, &mut view.original, &mut view.modified, range, height, &mut work, 17.0);
                },
            }
            if work == 0 { ui.ctx().request_repaint(); }
        });
        decision
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open { return; }
        let mut open = self.open;
        let window = egui::Window::new("Live Edit Buffer")
            .id(egui::Id::unique("live_edit_buffer"))
            .default_size(Vec2::new(940.0, 580.0))
            .min_size(Vec2::new(380.0, 250.0))
            .resizable(true)
            .open(&mut open);
        window.show(ctx, |ui| {
            if self.views.len() > 1 {
                egui::ComboBox::from_id_salt("live_edit_transactions")
                    .selected_text(
                        self.selected
                            .and_then(|id| self.views.get(&id))
                            .map_or("Select edit", |v| &v.path),
                    )
                    .show_ui(ui, |ui| {
                        for (id, view) in &self.views {
                            ui.selectable_value(&mut self.selected, Some(*id), &view.path);
                        }
                    });
            }
            let Some(view) = self.selected.and_then(|id| self.views.get_mut(&id)) else {
                ui.label("Live edit is unavailable.");
                return;
            };
            ui.label(RichText::new(&view.path).strong());
            ui.horizontal(|ui| {
                let label = match view.status {
                    Status::Generating => "Generating",
                    Status::Ready => "Awaiting approval",
                    Status::Approved => "Committing",
                    Status::Committed => "Committed",
                    Status::Unchanged => "Unchanged",
                    Status::Rejected => "Rejected",
                    Status::Cancelled => "Cancelled",
                    Status::Failed => "Failed",
                };
                ui.colored_label(
                    if view.status == Status::Committed {
                        GREEN
                    } else {
                        MUTED
                    },
                    label,
                );
                ui.label(
                    RichText::new(format!(
                        "Revision {}   Original {}",
                        view.revision, view.original_revision
                    ))
                    .small()
                    .color(MUTED),
                );
                if view.status == Status::Generating {
                    ui.checkbox(&mut view.follow, "Follow edits");
                }
                if let Some(diff) = &view.diff {
                    ui.colored_label(GREEN, format!("+{}", diff.added));
                    ui.colored_label(RED, format!("−{}", diff.removed));
                }
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut view.tab, Tab::Modified, "Modified");
                ui.selectable_value(&mut view.tab, Tab::Original, "Original");
                ui.add_enabled_ui(view.diff.is_some(), |ui| {
                    ui.selectable_value(&mut view.tab, Tab::Diff, "Diff");
                });
                if ui.small_button("Copy").clicked() {
                    let text = match view.tab {
                        Tab::Modified => view.modified.text.clone(),
                        Tab::Original => view.original.text.clone(),
                        Tab::Diff => view.diff.as_ref().map_or_else(String::new, |d| {
                            d.unified(&view.original.text, &view.modified.text)
                        }),
                    };
                    ui.ctx().copy_text(text);
                }
            });
            ui.separator();
            let footer = if !view.detail.is_empty() {
                58.0
            } else {
                8.0
            };
            let height = (ui.available_height() - footer).max(80.0);
            let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(16.0);
            let count = match view.tab {
                Tab::Modified => view.modified.starts.len(),
                Tab::Original => view.original.starts.len(),
                Tab::Diff => view.diff.as_ref().map_or(0, |d| d.lines.len()),
            };
            let mut scroll = egui::ScrollArea::both()
                .id_salt(("live_source", self.selected, view.tab as u8))
                .auto_shrink([false, false])
                .max_height(height);
            if view.follow && view.status == Status::Generating && view.tab == Tab::Modified {
                if let Some(line) = view.jump_to.take() {
                    scroll = scroll
                        .vertical_scroll_offset((line as f32 * row_height - height * 0.7).max(0.0));
                }
            }
            scroll.show_rows(ui, row_height, count, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut work = HIGHLIGHT_WORK;
                match view.tab {
                    Tab::Modified => {
                        show_document(ui, &mut view.modified, range, row_height, &mut work, true, 13.0)
                    }
                    Tab::Original => {
                        show_document(ui, &mut view.original, range, row_height, &mut work, false, 13.0)
                    }
                    Tab::Diff => {
                        if let Some(diff) = &view.diff {
                            show_diff(
                                ui,
                                diff,
                                &mut view.original,
                                &mut view.modified,
                                range,
                                row_height,
                                &mut work,
                                13.0,
                            );
                        }
                    }
                }
                if work == 0 {
                    ui.ctx().request_repaint();
                }
            });
            if view.invalid || !view.detail.is_empty() {
                ui.label(RichText::new(&view.detail).color(
                    if view.invalid || view.status == Status::Failed {
                        RED
                    } else {
                        MUTED
                    },
                ));
            }
        });
        self.open = open;
    }
}

fn row(ui: &mut egui::Ui, height: f32, number: &str, kind: LineKind, mut job: egui::text::LayoutJob, size: f32) {
    let (marker, color) = match kind {
        LineKind::Same => (" ", MUTED),
        LineKind::Added => ("+", GREEN),
        LineKind::Removed => ("−", RED),
    };
    if size > 13.0 {
        super::ide::style_editor_job(&mut job);
        if kind != LineKind::Same {
            let start = ui.cursor().min;
            let rect = egui::Rect::from_min_size(start, Vec2::new((ui.clip_rect().right() - start.x).max(0.0), height));
            let fill = if kind == LineKind::Added { Color32::from_rgba_unmultiplied(105, 62, 183, 70) }
                else { Color32::from_rgba_unmultiplied(184, 62, 76, 60) };
            ui.painter().rect_filled(rect, 0, fill);
        }
    }
    ui.allocate_ui_with_layout(
        Vec2::new(0.0, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(RichText::new(number).monospace().size(size).color(MUTED));
            ui.label(RichText::new(marker).monospace().size(size).color(color));
            ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
        },
    );
}

fn show_document(
    ui: &mut egui::Ui,
    doc: &mut Document,
    range: std::ops::Range<usize>,
    height: f32,
    work: &mut usize,
    mark: bool,
    size: f32,
) {
    doc.ensure(range.end, work);
    let digits = doc.starts.len().to_string().len();
    for n in range {
        let kind = if mark && doc.touched[n] {
            LineKind::Added
        } else {
            LineKind::Same
        };
        row(ui, height, &format!("{:>digits$}", n + 1), kind, doc.job(n), size);
    }
}

fn show_diff(
    ui: &mut egui::Ui,
    diff: &Diff,
    old: &mut Document,
    new: &mut Document,
    range: std::ops::Range<usize>,
    height: f32,
    work: &mut usize,
    size: f32,
) {
    for n in range {
        let line = &diff.lines[n];
        let (doc, index) = if line.kind == LineKind::Removed {
            (&mut *old, line.old.unwrap())
        } else {
            (&mut *new, line.new.unwrap())
        };
        doc.ensure(index + 1, work);
        let number = match (line.old, line.new) {
            (Some(a), Some(b)) => format!("{:>5} {:>5}", a + 1, b + 1),
            (Some(a), None) => format!("{:>5}     ", a + 1),
            (None, Some(b)) => format!("      {:>5}", b + 1),
            _ => String::new(),
        };
        row(ui, height, &number, line.kind, doc.job(index), size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn document_updates_line_index_and_highlights_incrementally() {
        let mut doc = Document::new(
            "fn main() {\n    let x = 1;\n}\n".into(),
            "example.rs".into(),
        );
        let mut work = 100;
        doc.ensure(doc.starts.len(), &mut work);
        assert!(doc.highlights.jobs[0].sections.len() > 1);
        let old = doc.highlights.jobs[0].text.clone();
        assert!(doc.apply(&Change {
            range: 16..20,
            text: "雪\n🚀".into(),
            revision: 1
        }));
        let expected = Document::new(doc.text.clone(), "example.rs".into());
        assert_eq!(doc.starts, expected.starts);
        assert_eq!(doc.touched.len(), doc.starts.len());
        assert!(doc.highlights.jobs.len() < doc.starts.len());
        doc.ensure(doc.starts.len(), &mut work);
        assert_eq!(doc.highlights.jobs[0].text, old);
        assert_eq!(doc.highlights.jobs.len(), doc.starts.len());
        assert!(!doc.apply(&Change {
            range: 0..usize::MAX,
            text: String::new(),
            revision: 2
        }));
    }

    #[test]
    fn view_rejects_out_of_order_updates_and_discards_cancelled_work() {
        let begin = Begin {
            id: 1,
            path: PathBuf::from("test.rs"),
            original: Arc::from("old\n"),
            original_revision: "abc".into(),
            strategy: Strategy::Full,
        };
        let mut editors = Editors::default();
        editors.begin(begin);
        editors.change(
            1,
            Change {
                range: 0..0,
                text: "new\n".into(),
                revision: 1,
            },
        );
        editors.change(
            1,
            Change {
                range: 0..0,
                text: "bad".into(),
                revision: 3,
            },
        );
        assert!(editors.views[&1].invalid);
        editors.end(1, Status::Cancelled, "Cancelled".into());
        assert_eq!(editors.views[&1].modified.text, "old\n");
        assert!(editors.views[&1].diff.is_none());
    }

    #[test]
    fn editor_renders_highlighted_source_and_review_diff() {
        let mut editors = Editors::default();
        editors.begin(Begin {
            id: 7,
            path: PathBuf::from("example.rs"),
            original: Arc::from("let x = 1;\n"),
            original_revision: "abc".into(),
            strategy: Strategy::Incremental,
        });
        editors.change(
            7,
            Change {
                range: 8..9,
                text: "2".into(),
                revision: 1,
            },
        );
        let diff = Arc::new(Diff::between("let x = 1;\n", "let x = 2;\n"));
        editors.ready(7, diff);
        let context = egui::Context::default();
        editors.open();
        let mut output = context.run_pass(egui::RawInput::default(), |ctx| {
            editors.show(ctx);
        });
        assert!(!output.shapes.is_empty());
        output.textures_delta.clear();
        assert!(!editors.views[&7].original.highlights.jobs.is_empty());
        assert!(!editors.views[&7].modified.highlights.jobs.is_empty());
        let mut output = context.run_ui(egui::RawInput::default(), |ui| assert_eq!(editors.show_inline(ui, 7, true), None));
        assert!(!output.shapes.is_empty());
        output.textures_delta.clear();
    }

    #[test]
    fn inline_editor_shows_progress_and_accepts_review() {
        let mut editors = Editors::default();
        editors.begin(Begin {
            id: 9, path: PathBuf::from("example.rs"), original: Arc::from("old\n"),
            original_revision: "abc".into(), strategy: Strategy::Incremental,
        });
        let ctx = egui::Context::default();
        let render = |editors: &mut Editors, pending, events| {
            let mut decision = None;
            let mut output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(900.0, 600.0))),
                events, ..Default::default()
            }, |ui| { decision = editors.show_inline(ui, 9, pending); });
            let labels = output.shapes.iter().filter_map(|shape| match &shape.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5)),
                _ => None,
            }).collect::<Vec<_>>();
            output.textures_delta.clear();
            (decision, labels)
        };
        editors.progress(9, Progress::Reasoning(42));
        let (_, labels) = render(&mut editors, false, vec![]);
        assert!(labels.iter().any(|(text, _)| text.contains("Model reasoning · 42 bytes")));
        editors.progress(9, Progress::Generating(123));
        let (_, labels) = render(&mut editors, false, vec![]);
        assert!(labels.iter().any(|(text, _)| text.contains("Generating edit · 123 bytes")));
        editors.ready(9, Arc::new(Diff::between("old\n", "new\n")));
        let (_, labels) = render(&mut editors, true, vec![]);
        let approve = labels.iter().find(|(text, _)| text == "Approve and save").unwrap().1;
        let _ = render(&mut editors, true, crate::ui::ui_test_support::pointer_button(approve, true));
        let (decision, _) = render(&mut editors, true, crate::ui::ui_test_support::pointer_button(approve, false));
        assert_eq!(decision, Some(true));
        assert_eq!(editors.views[&9].status, Status::Approved);
    }
}
