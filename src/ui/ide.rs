// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Workspace navigation, source tabs and the interface's small vector icons.
use super::{highlighted_job, BG, BORDER, CARD, GREEN, MUTED, PURPLE, RED, SIDE, TEXT};
use crate::live_edit::{Begin, Change, Progress, Status, Strategy};
use eframe::egui::{self, Align, Color32, FontId, Frame, Layout, Rect, RichText, Stroke, Vec2};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Workspace,
    History,
    Agents,
    Models,
}

#[derive(Clone, Copy)]
pub(crate) enum Glyph {
    Logo,
    Code,
    History,
    Bot,
    Cube,
    Settings,
    Folder,
    File,
    Rust,
    Plus,
    Refresh,
    Close,
    Branch,
    Check,
    Terminal,
    Search,
    Edit,
    Layers,
    Send,
    Stop,
    Tools,
    Minimize,
    Restore,
}

pub(crate) fn icon(ui: &mut egui::Ui, glyph: Glyph, size: f32, color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let point = |x: f32, y: f32| rect.min + Vec2::new(x, y) * (size / 24.0);
    let stroke = Stroke::new((size / 12.0).max(1.2), color);
    let line = |coords: &[(f32, f32)]| {
        for pair in coords.windows(2) {
            painter.line_segment(
                [point(pair[0].0, pair[0].1), point(pair[1].0, pair[1].1)],
                stroke,
            );
        }
    };
    let circle = |x, y, r| {
        painter.circle_stroke(point(x, y), r * size / 24.0, stroke);
    };
    let poly = |coords: &[(f32, f32)], fill| {
        painter.add(egui::Shape::convex_polygon(
            coords.iter().map(|&(x, y)| point(x, y)).collect(),
            fill,
            Stroke::NONE,
        ));
    };
    match glyph {
        Glyph::Logo => {
            poly(
                &[(2., 16.), (9., 3.), (13., 2.), (8., 16.), (6., 19.)],
                Color32::from_rgb(164, 91, 255),
            );
            poly(
                &[(10., 4.), (13., 2.), (22., 17.), (17., 20.), (12., 11.)],
                Color32::from_rgb(119, 54, 238),
            );
            poly(
                &[(7., 16.), (12., 13.), (17., 20.), (12., 18.)],
                Color32::from_rgb(189, 130, 255),
            );
        }
        Glyph::Code => {
            line(&[(8., 6.), (2., 12.), (8., 18.)]);
            line(&[(16., 6.), (22., 12.), (16., 18.)]);
        }
        Glyph::History => {
            circle(12., 12., 8.);
            line(&[(12., 7.), (12., 12.), (16., 14.)]);
            line(&[(3., 6.), (3., 10.), (7., 10.)]);
        }
        Glyph::Bot => {
            line(&[
                (5., 9.),
                (19., 9.),
                (21., 11.),
                (21., 17.),
                (19., 19.),
                (5., 19.),
                (3., 17.),
                (3., 11.),
                (5., 9.),
            ]);
            line(&[(12., 9.), (12., 5.)]);
            circle(12., 4., 1.);
            circle(8., 14., 1.);
            circle(16., 14., 1.);
        }
        Glyph::Cube => {
            line(&[
                (12., 2.),
                (21., 7.),
                (21., 17.),
                (12., 22.),
                (3., 17.),
                (3., 7.),
                (12., 2.),
                (12., 12.),
                (21., 7.),
            ]);
            line(&[(3., 7.), (12., 12.), (12., 22.)]);
        }
        Glyph::Settings => {
            circle(12., 12., 5.);
            circle(12., 12., 2.);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.;
                let (s, c) = a.sin_cos();
                line(&[(12. + c * 7., 12. + s * 7.), (12. + c * 10., 12. + s * 10.)]);
            }
        }
        Glyph::Folder => {
            line(&[
                (3., 7.),
                (3., 19.),
                (21., 19.),
                (21., 8.),
                (12., 8.),
                (10., 5.),
                (3., 5.),
                (3., 7.),
            ]);
        }
        Glyph::File => {
            line(&[
                (5., 3.),
                (15., 3.),
                (20., 8.),
                (20., 21.),
                (5., 21.),
                (5., 3.),
            ]);
            line(&[(15., 3.), (15., 9.), (20., 9.)]);
        }
        Glyph::Rust => {
            circle(12., 12., 9.);
            circle(12., 12., 6.);
            line(&[
                (9., 16.),
                (9., 8.),
                (14., 8.),
                (16., 10.),
                (14., 12.),
                (9., 12.),
                (16., 16.),
            ]);
        }
        Glyph::Plus => {
            line(&[(12., 5.), (12., 19.)]);
            line(&[(5., 12.), (19., 12.)]);
        }
        Glyph::Refresh => {
            line(&[
                (20., 10.),
                (18., 6.),
                (13., 4.),
                (7., 6.),
                (4., 11.),
                (5., 16.),
                (9., 20.),
                (15., 20.),
                (19., 17.),
            ]);
            line(&[(20., 4.), (20., 10.), (14., 10.)]);
        }
        Glyph::Close => {
            line(&[(6., 6.), (18., 18.)]);
            line(&[(18., 6.), (6., 18.)]);
        }
        Glyph::Branch => {
            circle(6., 5., 2.);
            circle(6., 19., 2.);
            circle(18., 5., 2.);
            line(&[(6., 7.), (6., 17.)]);
            line(&[(18., 7.), (16., 11.), (8., 13.)]);
        }
        Glyph::Check => {
            circle(12., 12., 9.);
            line(&[(7., 12.), (10., 15.), (17., 8.)]);
        }
        Glyph::Terminal => {
            line(&[(3., 5.), (21., 5.), (21., 19.), (3., 19.), (3., 5.)]);
            line(&[(6., 9.), (9., 12.), (6., 15.)]);
            line(&[(12., 15.), (17., 15.)]);
        }
        Glyph::Search => {
            circle(10., 10., 6.);
            line(&[(15., 15.), (21., 21.)]);
        }
        Glyph::Edit => {
            line(&[
                (4., 20.),
                (5., 15.),
                (16., 4.),
                (20., 8.),
                (9., 19.),
                (4., 20.),
            ]);
            line(&[(14., 6.), (18., 10.)]);
        }
        Glyph::Layers => {
            line(&[(3., 8.), (12., 3.), (21., 8.), (12., 13.), (3., 8.)]);
            line(&[(3., 12.), (12., 17.), (21., 12.)]);
            line(&[(3., 16.), (12., 21.), (21., 16.)]);
        }
        Glyph::Send => {
            line(&[(3., 3.), (21., 12.), (3., 21.), (7., 12.), (3., 3.)]);
            line(&[(7., 12.), (21., 12.)]);
        }
        Glyph::Stop => {
            line(&[(5., 5.), (19., 5.), (19., 19.), (5., 19.), (5., 5.)]);
        }
        Glyph::Minimize => {
            line(&[(5., 15.), (19., 15.)]);
        }
        Glyph::Restore => {
            line(&[(8., 7.), (8., 3.), (21., 3.), (21., 16.), (17., 16.)]);
            line(&[(3., 8.), (16., 8.), (16., 21.), (3., 21.), (3., 8.)]);
        }
        Glyph::Tools => {
            circle(12., 12., 8.);
            line(&[(8., 12.), (11., 15.), (16., 8.)]);
        }
    }
    response
}

pub(super) fn icon_button(
    ui: &mut egui::Ui,
    glyph: Glyph,
    size: f32,
    color: Color32,
    label: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size + 12.0), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 5, CARD);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(rect.center(), Vec2::splat(size)))
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::TopDown,
            )),
    );
    icon(&mut child, glyph, size, color);
    response.on_hover_text(label)
}

pub(super) fn action_icon(
    ui: &mut egui::Ui,
    glyph: Glyph,
    enabled: bool,
    label: &str,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(40.0, 32.0), egui::Sense::click());
        let fill = if !enabled {
            CARD
        } else if response.hovered() {
            Color32::from_rgb(132, 72, 226)
        } else {
            super::BUTTON
        };
        ui.painter().rect_filled(rect, 6, fill);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_center_size(rect.center(), Vec2::splat(19.0)))
                .layout(egui::Layout::centered_and_justified(
                    egui::Direction::TopDown,
                )),
        );
        icon(
            &mut child,
            glyph,
            19.0,
            if enabled { Color32::WHITE } else { MUTED },
        );
        response.on_hover_text(label)
    })
    .inner
}

pub(super) struct Workspace {
    pub section: Section,
    pub tool_detail: Option<String>,
    pub tools: Vec<(String, String)>,
    pub branch: Option<String>,
    pub close_pending: bool,
    pub allow_close: bool,
    pub close_error: String,
    branch_checked: Instant,
    pub editor: Editor,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut tools = crate::agent::tool_catalog();
        let order = [
            "read_file",
            "search_files",
            "run_command",
            "computer",
            "list_files",
            "write_file",
            "live_edit",
            "chat_history",
        ];
        tools.sort_by_key(|(name, _)| {
            (
                order.iter().position(|n| n == name).unwrap_or(order.len()),
                name.clone(),
            )
        });
        Self {
            section: Section::Workspace,
            tool_detail: None,
            tools,
            branch: None,
            close_pending: false,
            allow_close: false,
            close_error: String::new(),
            branch_checked: Instant::now() - Duration::from_secs(5),
            editor: Editor::default(),
        }
    }
}

impl Workspace {
    pub fn reset(&mut self, root: &Path) {
        self.editor.reset(root);
        self.branch_checked = Instant::now() - Duration::from_secs(5);
        self.poll_branch(root);
    }

    pub fn poll_branch(&mut self, root: &Path) {
        if self.branch_checked.elapsed() < Duration::from_secs(3) {
            return;
        }
        self.branch_checked = Instant::now();
        self.branch = root.ancestors().find_map(|dir| {
            let git = dir.join(".git");
            let git_dir = if git.is_dir() {
                git
            } else {
                let contents = std::fs::read_to_string(&git).ok()?;
                let target = contents.trim().strip_prefix("gitdir:")?.trim();
                dir.join(target)
            };
            let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
            Some(
                head.trim()
                    .strip_prefix("ref: refs/heads/")
                    .map(str::to_owned)
                    .unwrap_or_else(|| "Detached HEAD".into()),
            )
        });
    }
}

#[derive(Default)]
pub(super) struct Editor {
    root: PathBuf,
    tabs: Vec<Tab>,
    selected: Option<usize>,
    close_pending: Option<usize>,
    notice: String,
}

enum Tab {
    File(File),
    Live(LiveFile),
    Image(ImageTab),
    ComputerPreview(ComputerPreviewTab),
}

struct ImageTab {
    id: u64,
    revision: String,
    title: String,
    image: egui::ColorImage,
    texture: Option<egui::TextureHandle>,
}

struct ComputerPreviewTab {
    id: u64,
    revision: String,
    title: String,
    screens: Vec<ComputerPreviewImage>,
    live_sequence: Option<std::time::Instant>,
}

const LIVE_COMPUTER_TAB: u64 = u64::MAX - 1;

struct ComputerPreviewImage {
    label: String,
    image: egui::ColorImage,
    texture: Option<egui::TextureHandle>,
}

struct LiveFile {
    id: u64,
    file: File,
    raw: String,
    revision: u64,
    status: Status,
    detail: String,
    invalid: bool,
    follow: bool,
    follow_reanchor: bool,
    follow_offset: f32,
    progress: Progress,
    added: usize,
    removed: usize,
}

impl LiveFile {
    fn new(begin: Begin) -> Self {
        let original = begin.original.to_string();
        let mut file = File::from_text(begin.path, original.clone());
        let raw = if begin.strategy == Strategy::Full {
            file.text.clear();
            file.numbers = line_numbers(&file.text);
            String::new()
        } else {
            original
        };
        Self {
            id: begin.id,
            file,
            raw,
            revision: 0,
            status: Status::Generating,
            detail: String::new(),
            invalid: false,
            follow: true,
            follow_reanchor: true,
            follow_offset: 0.0,
            progress: Progress::Connecting,
            added: 0,
            removed: 0,
        }
    }

    fn invalidate(&mut self) {
        self.invalid = true;
        self.detail = "The center editor lost synchronization with the streamed edit. The file was not changed on disk.".into();
    }

    fn change(&mut self, change: Change) {
        if self.invalid || self.status != Status::Generating || change.revision != self.revision + 1
            || self.raw.get(change.range.clone()).is_none()
        {
            self.invalidate();
            return;
        }

        let normalize = self.file.crlf;
        let start = if normalize { display_offset(&self.raw, change.range.start) } else { Some(change.range.start) };
        let end = if normalize { display_offset(&self.raw, change.range.end) } else { Some(change.range.end) };
        let (Some(start), Some(end)) = (start, end) else {
            self.invalidate();
            return;
        };
        let inserted = if normalize { change.text.replace("\r\n", "\n") } else { change.text.clone() };
        let Some(removed) = self.file.text.get(start..end) else {
            self.invalidate();
            return;
        };
        let line_count_changed = removed.bytes().filter(|b| *b == b'\n').count()
            != inserted.bytes().filter(|b| *b == b'\n').count();

        self.raw.replace_range(change.range, &change.text);
        self.file.text.replace_range(start..end, &inserted);
        if line_count_changed {
            self.file.numbers = line_numbers(&self.file.text);
        }
        self.file.dirty = false;
        self.revision = change.revision;
    }
}

fn should_pause_follow(scroll_delta_y: f32, pointer: Option<egui::Pos2>, viewport: Rect) -> bool {
    scroll_delta_y != 0.0 && pointer.is_some_and(|pointer| viewport.contains(pointer))
}

fn follow_scroll_target(follow: bool, reanchor: bool, last_bottom: f32) -> Option<f32> {
    (follow && reanchor).then_some(last_bottom.max(0.0))
}

fn follow_sticks_to_bottom(follow: bool, reanchor: bool) -> bool {
    follow && !reanchor
}

fn max_scroll_offset(content_height: f32, viewport_height: f32) -> f32 {
    (content_height - viewport_height).max(0.0)
}

fn is_at_scroll_bottom(offset: f32, content_height: f32, viewport_height: f32) -> bool {
    offset + 1.0 >= max_scroll_offset(content_height, viewport_height)
}

fn display_offset(raw: &str, offset: usize) -> Option<usize> {
    let prefix = raw.get(..offset)?;
    Some(prefix.len().saturating_sub(prefix.match_indices("\r\n").count()))
}

struct File {
    path: PathBuf,
    original: String,
    baseline: String,
    text: String,
    crlf: bool,
    job: egui::text::LayoutJob,
    numbers: String,
    dirty: bool,
}

const FILE_LIMIT: usize = 512 * 1024;
const LINE_NUMBER_COLOR: Color32 = Color32::from_rgb(110, 114, 122);

fn line_numbers(text: &str) -> String {
    let count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    (1..=count)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn refresh_editor_job(file: &mut File) {
    if file.job.text != file.text {
        file.job = editor_job(&file.text, &file.path);
    }
}

fn editor_job(text: &str, path: &Path) -> egui::text::LayoutJob {
    if text.is_empty() || text.len() > FILE_LIMIT {
        return egui::text::LayoutJob::simple(
            text.into(),
            FontId::monospace(17.0),
            TEXT,
            f32::INFINITY,
        );
    }
    let mut job = highlighted_job(text, &path.to_string_lossy(), false);
    if job.text != text {
        return egui::text::LayoutJob::simple(
            text.into(),
            FontId::monospace(17.0),
            TEXT,
            f32::INFINITY,
        );
    }
    style_editor_job(&mut job);
    job
}

pub(super) fn style_editor_job(job: &mut egui::text::LayoutJob) {
    for section in &mut job.sections {
        section.format.font_id = FontId::monospace(17.0);
        section.format.color = match section.format.color.to_array() {
            [101, 115, 126, 255] => Color32::from_rgb(91, 211, 119),
            [180, 142, 173, 255] => Color32::from_rgb(83, 180, 255),
            [143, 161, 179, 255] => Color32::from_rgb(105, 186, 255),
            [163, 190, 140, 255] => Color32::from_rgb(245, 174, 103),
            [192, 197, 206, 255] => TEXT,
            _ => section.format.color,
        };
    }
}

impl File {
    fn read(path: PathBuf) -> Result<Self, String> {
        let text = crate::editing::read_source(&path, FILE_LIMIT)?;
        if text.contains('\0') {
            return Err("This file is not a text file.".into());
        }
        Ok(Self::from_text(path, text))
    }

    fn from_text(path: PathBuf, text: String) -> Self {
        let crlf = text.contains("\r\n") && !text.replace("\r\n", "").contains('\n');
        let display = if crlf {
            text.replace("\r\n", "\n")
        } else {
            text.clone()
        };
        let job = editor_job(&display, &path);
        let numbers = line_numbers(&display);
        Self {
            path,
            original: text,
            baseline: display.clone(),
            text: display,
            crlf,
            job,
            numbers,
            dirty: false,
        }
    }

    fn dirty(&self) -> bool {
        self.dirty
    }

    fn save(&mut self) -> Result<(), String> {
        let output = if self.crlf {
            self.text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            self.text.clone()
        };
        if output.len() > FILE_LIMIT {
            return Err("File exceeds the editor size limit.".into());
        }
        let original = &self.original;
        crate::live_commit::commit(&self.path, output.as_bytes(), FILE_LIMIT, |current| {
            if current == original {
                Ok(())
            } else {
                Err("The file changed on disk. Reopen it before saving.".into())
            }
        })?;
        self.original = output;
        self.baseline.clone_from(&self.text);
        self.dirty = false;
        Ok(())
    }
}

impl Tab {
    fn path(&self) -> Option<&Path> {
        match self {
            Self::File(file) => Some(&file.path),
            Self::Live(live) => Some(&live.file.path),
            Self::Image(_) | Self::ComputerPreview(_) => None,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::File(file) => file.path.file_name().and_then(|name| name.to_str()).unwrap_or("File"),
            Self::Live(live) => live.file.path.file_name().and_then(|name| name.to_str()).unwrap_or("File"),
            Self::Image(image) => &image.title,
            Self::ComputerPreview(preview) => &preview.title,
        }
    }

    fn dirty(&self) -> bool {
        matches!(self, Self::File(file) if file.dirty())
    }

    fn live_id(&self) -> Option<u64> {
        match self {
            Self::Live(live) => Some(live.id),
            Self::File(_) | Self::Image(_) | Self::ComputerPreview(_) => None,
        }
    }
}

impl Editor {
    pub fn dirty(&self) -> bool {
        self.tabs.iter().any(Tab::dirty)
    }
    pub fn selected_path(&self) -> Option<&Path> {
        self.selected.and_then(|i| self.tabs.get(i)).and_then(Tab::path)
    }
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }
    pub fn save_all(&mut self) -> Result<(), String> {
        for tab in &mut self.tabs {
            if let Tab::File(file) = tab {
                if file.dirty() {
                    file.save()?;
                }
            }
        }
        Ok(())
    }

    pub fn reset(&mut self, root: &Path) {
        *self = Self::default();
        self.root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        for name in [
            "src/main.rs",
            "src/lib.rs",
            "README.md",
            "Cargo.toml",
            "package.json",
        ] {
            let path = root.join(name);
            if path.is_file() && self.open_file(&path) {
                break;
            }
        }
    }

    pub fn open_file(&mut self, path: &Path) -> bool {
        let Ok(path) = path.canonicalize() else {
            self.notice = "The file is no longer available.".into();
            return false;
        };
        if !path.starts_with(&self.root) {
            self.notice = "The file is outside the workspace.".into();
            return false;
        }
        if let Some(index) = self
            .tabs
            .iter()
            .position(|t| matches!(t, Tab::File(f) if f.path == path))
        {
            self.selected = Some(index);
            return true;
        }
        if let Some(index) = self.tabs.iter().position(|tab| {
            matches!(tab, Tab::Live(live) if live.file.path == path)
        }) {
            self.selected = Some(index);
            return true;
        }
        match File::read(path) {
            Ok(file) => {
                self.tabs.push(Tab::File(file));
                self.selected = Some(self.tabs.len() - 1);
                self.notice.clear();
                true
            }
            Err(error) => {
                self.notice = error;
                false
            }
        }
    }

    pub fn open_computer_images(&mut self, images: Vec<(String, egui::ColorImage)>) {
        if images.is_empty() {
            return;
        }
        let screens = images
            .into_iter()
            .map(|(label, image)| ComputerPreviewImage {
                label,
                image,
                texture: None,
            })
            .collect();
        let preview = ComputerPreviewTab {
            id: u64::MAX,
            revision: crate::history::new_id(),
            title: "Computer Use · Latest".into(),
            screens,
            live_sequence: None,
        };
        let watching_live = self.selected.is_some_and(|index| {
            matches!(self.tabs.get(index), Some(Tab::ComputerPreview(tab)) if tab.id == LIVE_COMPUTER_TAB)
        });
        if let Some(index) = self.tabs.iter().position(|tab| {
            matches!(tab, Tab::ComputerPreview(existing) if existing.id == u64::MAX)
                || matches!(tab, Tab::Image(existing) if existing.id == u64::MAX)
        }) {
            self.tabs[index] = Tab::ComputerPreview(preview);
            if !watching_live { self.selected = Some(index); }
        } else {
            self.tabs.push(Tab::ComputerPreview(preview));
            if !watching_live { self.selected = Some(self.tabs.len() - 1); }
        }
        self.notice.clear();
    }

    pub fn open_live_computer(&mut self) {
        let index = self.tabs.iter().position(|tab| {
            matches!(tab, Tab::ComputerPreview(preview) if preview.id == LIVE_COMPUTER_TAB)
        }).unwrap_or_else(|| {
            self.tabs.push(Tab::ComputerPreview(ComputerPreviewTab {
                id: LIVE_COMPUTER_TAB,
                revision: crate::history::new_id(),
                title: "Live desktop".into(),
                screens: Vec::new(),
                live_sequence: None,
            }));
            self.tabs.len() - 1
        });
        self.selected = Some(index);
        self.poll_live_computer();
    }

    pub fn poll_live_computer(&mut self) {
        if !crate::computer::live_active() {
            for tab in &mut self.tabs {
                if let Tab::ComputerPreview(preview) = tab {
                    if preview.id == LIVE_COMPUTER_TAB {
                        preview.screens.clear();
                        preview.live_sequence = None;
                    }
                }
            }
            return;
        }
        let Some(Tab::ComputerPreview(preview)) = self.selected.and_then(|index| self.tabs.get_mut(index)) else { return };
        if preview.id != LIVE_COMPUTER_TAB { return; }
        let Some(frame) = crate::computer::live_frame() else {
            if preview.live_sequence.is_some_and(|time| time.elapsed() >= std::time::Duration::from_secs(1)) {
                preview.screens.clear();
                preview.live_sequence = None;
            }
            return;
        };
        if preview.live_sequence == Some(frame.sequence()) { return; }
        preview.live_sequence = Some(frame.sequence());
        let image = frame.image.color_image();
        if let Some(screen) = preview.screens.first_mut() {
            if let Some(texture) = &mut screen.texture {
                texture.set(image.clone(), egui::TextureOptions::LINEAR);
            }
            screen.image = image;
            screen.label = frame.title();
        } else {
            preview.screens.push(ComputerPreviewImage { label: frame.title(), image, texture: None });
        }
    }

    pub fn open_image(&mut self, id: u64, title: String, image: egui::ColorImage) {
        if let Some(index) = self.tabs.iter().position(|tab| matches!(tab, Tab::Image(existing) if existing.id == id)) {
            if let Tab::Image(existing) = &mut self.tabs[index] {
                existing.revision = crate::history::new_id();
                existing.title = title;
                existing.image = image;
                existing.texture = None;
            }
            self.selected = Some(index);
        } else {
            self.tabs.push(Tab::Image(ImageTab {
                id,
                revision: crate::history::new_id(),
                title,
                image,
                texture: None,
            }));
            self.selected = Some(self.tabs.len() - 1);
        }
        self.notice.clear();
    }

    pub fn begin_live(&mut self, begin: Begin) {
        let path = begin.path.canonicalize().unwrap_or_else(|_| begin.path.clone());
        if !path.starts_with(&self.root) {
            self.notice = "The live edit target is outside the workspace.".into();
            return;
        }
        let mut begin = begin;
        begin.path = path.clone();
        let live = LiveFile::new(begin);
        if let Some(index) = self.tabs.iter().position(|tab| tab.live_id() == Some(live.id)) {
            self.tabs[index] = Tab::Live(live);
            self.selected = Some(index);
        } else if let Some(index) = self.tabs.iter().position(|tab| {
            matches!(tab, Tab::File(file) if file.path == path && !file.dirty())
        }) {
            self.tabs[index] = Tab::Live(live);
            self.selected = Some(index);
        } else {
            self.tabs.push(Tab::Live(live));
            self.selected = Some(self.tabs.len() - 1);
        }
        self.notice.clear();
    }

    pub fn focus_live(&mut self, id: u64) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.live_id() == Some(id)) {
            self.selected = Some(index);
        }
    }

    pub fn has_live(&self, id: u64) -> bool {
        self.tabs.iter().any(|tab| tab.live_id() == Some(id))
    }

    pub fn live_progress(&mut self, id: u64, progress: Progress) {
        if let Some(Tab::Live(live)) = self.tabs.iter_mut().find(|tab| tab.live_id() == Some(id)) {
            live.progress = progress;
        }
    }

    pub fn live_change(&mut self, id: u64, change: Change) {
        if let Some(Tab::Live(live)) = self.tabs.iter_mut().find(|tab| tab.live_id() == Some(id)) {
            live.change(change);
        }
    }

    pub fn live_ready(&mut self, id: u64, added: usize, removed: usize) {
        if let Some(Tab::Live(live)) = self.tabs.iter_mut().find(|tab| tab.live_id() == Some(id)) {
            live.status = Status::Ready;
            live.added = added;
            live.removed = removed;
        }
    }

    // Argument previews are provisional. Restore the disk document before the
    // validated tool starts the transactional live edit with the same ID.
    pub fn close_live_draft(&mut self, id: u64) {
        let Some(index) = self.tabs.iter().position(|tab| tab.live_id() == Some(id)) else {
            return;
        };
        let path = match &self.tabs[index] {
            Tab::Live(live) => live.file.path.clone(),
            _ => return,
        };
        match File::read(path) {
            Ok(file) => self.tabs[index] = Tab::File(file),
            Err(_) => self.close(index),
        }
    }

    pub fn end_live(&mut self, id: u64, status: Status, detail: String) {
        let Some(index) = self.tabs.iter().position(|tab| tab.live_id() == Some(id)) else {
            return;
        };
        let path = match &self.tabs[index] {
            Tab::Live(live) => live.file.path.clone(),
            _ => return,
        };
        match File::read(path) {
            Ok(file) => {
                self.tabs[index] = Tab::File(file);
                if status == Status::Committed {
                    self.notice.clear();
                } else if !matches!(status, Status::Rejected | Status::Cancelled | Status::Unchanged) {
                    self.notice = detail;
                }
            }
            Err(_) => self.close(index),
        }
    }

    pub fn disk_changed(&mut self, path: Option<&Path>) {
        for tab in &mut self.tabs {
            if let Tab::File(file) = tab {
                if path.is_some_and(|p| p != file.path) || file.dirty() {
                    continue;
                }
                if let Ok(text) = crate::editing::read_source(&file.path, FILE_LIMIT) {
                    if text != file.original && !text.contains('\0') {
                        *file = File::from_text(file.path.clone(), text);
                    }
                }
            }
        }
    }

    fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        self.selected = match (self.selected, self.tabs.len()) {
            (_, 0) => None,
            (Some(i), n) if i == index => Some(index.min(n - 1)),
            (Some(i), _) if i > index => Some(i - 1),
            (selected, _) => selected,
        };
    }

    fn save(&mut self, index: usize) {
        if let Some(Tab::File(file)) = self.tabs.get_mut(index) {
            self.notice = match file.save() {
                Ok(()) => "File saved.".into(),
                Err(error) => error,
            };
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, busy: bool, pending: Option<u64>) -> Option<bool> {
        if let Some(id) = pending {
            let selected = self.selected.and_then(|i| self.tabs.get(i))
                .is_some_and(|tab| tab.live_id() == Some(id));
            if !selected {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Live edit awaiting review").color(PURPLE));
                    if ui.button("Review").clicked() {
                        self.focus_live(id);
                    }
                });
                if !self.has_live(id) && ui.button("Reject unavailable edit").clicked() { return Some(false); }
            }
        }
        let mut close = None;
        Frame::default()
            .fill(SIDE)
            .inner_margin(egui::Margin::symmetric(6, 5))
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("editor_tabs")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (i, tab) in self.tabs.iter().enumerate() {
                                let selected = self.selected == Some(i);
                                let name = tab.name();
                                let fill = if selected { BG } else { SIDE };
                                let response = Frame::default()
                                    .fill(fill)
                                    .stroke(Stroke::new(1.0, BORDER))
                                    .corner_radius(5)
                                    .inner_margin(egui::Margin::symmetric(8, 3))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let glyph = match tab {
                                                Tab::Image(_) | Tab::ComputerPreview(_) => Glyph::Layers,
                                                Tab::File(file) if file.path.extension().is_some_and(|e| e == "rs") => Glyph::Rust,
                                                Tab::Live(live) if live.file.path.extension().is_some_and(|e| e == "rs") => Glyph::Rust,
                                                _ => Glyph::File,
                                            };
                                            icon(
                                                ui,
                                                glyph,
                                                17.0,
                                                if matches!(glyph, Glyph::Rust) {
                                                    Color32::from_rgb(248, 145, 86)
                                                } else {
                                                    MUTED
                                                },
                                            );
                                            let label = if tab.dirty() {
                                                format!("{name} ●")
                                            } else if matches!(tab, Tab::Live(_)) {
                                                format!("{name} ◉")
                                            } else {
                                                name.to_owned()
                                            };
                                            if ui
                                                .add(
                                                    egui::Label::new(RichText::new(label).color(
                                                        if selected { TEXT } else { MUTED },
                                                    ))
                                                    .sense(egui::Sense::click())
                                                    .selectable(false),
                                                )
                                                .clicked()
                                            {
                                                self.selected = Some(i);
                                            }
                                            if !matches!(tab, Tab::Live(_)) && icon_button(
                                                ui,
                                                Glyph::Close,
                                                12.0,
                                                MUTED,
                                                "Close tab",
                                            )
                                            .clicked()
                                            {
                                                close = Some(i);
                                            }
                                        });
                                    });
                                if selected {
                                    ui.painter().line_segment(
                                        [
                                            response.response.rect.left_bottom(),
                                            response.response.rect.right_bottom(),
                                        ],
                                        Stroke::new(2.0, PURPLE),
                                    );
                                }
                            }
                        });
                    });
            });
        if let Some(index) = close {
            if self.tabs[index].dirty() {
                self.close_pending = Some(index);
            } else {
                self.close(index);
            }
        }
        if let Some(index) = self.close_pending {
            let mut cancel = false;
            let mut discard = false;
            let mut save = false;
            egui::Modal::new(egui::Id::unique("editor_close"))
                .frame(
                    Frame::default()
                        .fill(SIDE)
                        .stroke(Stroke::new(1.0, super::BORDER))
                        .corner_radius(8)
                        .inner_margin(18),
                )
                .show(ui.ctx(), |ui| {
                    ui.heading("Unsaved file");
                    ui.label("Save your changes before closing this tab?");
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                        if ui.button("Discard").clicked() {
                            discard = true;
                        }
                        if ui.add_enabled(!busy, egui::Button::new("Save")).clicked() {
                            save = true;
                        }
                    });
                });
            if save {
                self.save(index);
                if !self.tabs[index].dirty() {
                    discard = true;
                } else {
                    cancel = true;
                }
            }
            if discard {
                self.close(index);
            }
            if cancel || discard {
                self.close_pending = None;
            }
        }
        let Some(index) = self.selected else {
            ui.vertical_centered(|ui| {
                ui.add_space(70.0);
                icon(ui, Glyph::Code, 36.0, PURPLE);
                ui.heading("Workspace editor");
                ui.label("Open a file from the workspace to view it here.");
            });
            if !self.notice.is_empty() {
                ui.colored_label(RED, &self.notice);
            }
            return None;
        };
        if !self.notice.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&self.notice).color(MUTED));
                if ui.small_button("Dismiss").clicked() {
                    self.notice.clear();
                }
            });
        }
        if let Tab::ComputerPreview(preview) = &mut self.tabs[index] {
            let count = preview.screens.len();
            if count == 0 {
                ui.label(if crate::computer::live_active() {
                    "Waiting for a selected monitor. Application windows use the latest screenshot tab."
                } else {
                    "Live desktop is stopped."
                });
                return None;
            }
            ui.horizontal(|ui| {
                icon(ui, Glyph::Layers, 15.0, MUTED);
                ui.label(RichText::new(&preview.title).size(13.0).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(if preview.id == LIVE_COMPUTER_TAB { "Read only".into() }
                            else { format!("{count} separate display image(s) · Read only") })
                            .size(12.0)
                            .color(MUTED),
                    );
                });
            });
            ui.separator();
            let viewport = ui.available_size();
            let per_screen_width = (viewport.x / count as f32).clamp(320.0, 1600.0);
            let max_height = (viewport.y - 24.0).max(1.0);
            egui::ScrollArea::both()
                .id_salt(("computer-preview", &preview.revision))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        for (index, screen) in preview.screens.iter_mut().enumerate() {
                            let [width, height] = screen.image.resolution();
                            if screen.texture.is_none() {
                                screen.texture = Some(ui.ctx().load_texture(
                                    format!("computer-preview-{}-{index}", preview.revision),
                                    screen.image.clone(),
                                    egui::TextureOptions::LINEAR,
                                ));
                            }
                            let texture = screen
                                .texture
                                .as_ref()
                                .expect("computer preview texture was initialized");
                            Frame::default()
                                .fill(BG)
                                .stroke(Stroke::new(1.0, BORDER))
                                .corner_radius(6)
                                .inner_margin(8)
                                .show(ui, |ui| {
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.label(RichText::new(&screen.label).size(12.0).color(MUTED));
                                        let original = Vec2::new(width as f32, height as f32);
                                        let scale = (per_screen_width / original.x.max(1.0))
                                            .min(max_height / original.y.max(1.0))
                                            .min(1.0);
                                        ui.image((texture.id(), original * scale));
                                        ui.label(
                                            RichText::new(format!("{width} × {height}"))
                                                .size(11.0)
                                                .color(MUTED),
                                        );
                                    });
                                });
                        }
                    });
                });
            return None;
        }
        if let Tab::Image(image) = &mut self.tabs[index] {
            let [width, height] = image.image.resolution();
            ui.horizontal(|ui| {
                icon(ui, Glyph::Layers, 15.0, MUTED);
                ui.label(RichText::new(&image.title).size(13.0).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{width} × {height} · Read only")).size(12.0).color(MUTED));
                });
            });
            ui.separator();
            let texture = image.texture.get_or_insert_with(|| ui.ctx().load_texture(
                format!("editor-image-{}-{}", image.id, image.revision),
                image.image.clone(),
                egui::TextureOptions::LINEAR,
            ));
            let original = Vec2::new(width as f32, height as f32);
            let available = ui.available_size();
            let scale = (available.x.max(1.0) / original.x.max(1.0))
                .min(available.y.max(1.0) / original.y.max(1.0))
                .min(1.0);
            egui::ScrollArea::both().id_salt(("editor-image", &image.revision))
                .auto_shrink([false, false]).show(ui, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.image((texture.id(), original * scale));
                    });
                });
            return None;
        }
        let mut decision = None;
        let (file, live_id, live_status, live_detail, live_invalid, live_progress, live_counts, mut live_follow, mut live_follow_reanchor, live_follow_offset) =
            match &mut self.tabs[index] {
                Tab::Live(live) => {
                    let id = live.id;
                    let status = live.status;
                    let detail = live.detail.clone();
                    let invalid = live.invalid;
                    let progress = live.progress;
                    let counts = (live.added, live.removed);
                    (&mut live.file, Some(id), Some(status), Some(detail), invalid, Some(progress), Some(counts), Some(&mut live.follow), Some(&mut live.follow_reanchor), Some(&mut live.follow_offset))
                }
                Tab::File(file) => (file, None, None, None, false, None, None, None, None, None),
                Tab::Image(_) | Tab::ComputerPreview(_) => unreachable!("image tabs return before file rendering"),
            };
        let save_key = ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S));
        let mut save = false;
        ui.horizontal(|ui| {
            icon(ui, Glyph::File, 15.0, MUTED);
            let relative = file.path.strip_prefix(&self.root).unwrap_or(&file.path);
            let breadcrumb = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join(" / ");
            ui.label(RichText::new(breadcrumb).size(13.0).color(MUTED))
                .on_hover_text(file.path.display().to_string());
            if let Some(status) = live_status {
                let label = if live_invalid {
                    "Live view out of sync"
                } else {
                    match status {
                        Status::Generating => "Agent editing",
                        Status::Ready => "Ready",
                        Status::Approved => "Saving",
                        Status::Committed => "Saved",
                        Status::Unchanged => "Unchanged",
                        Status::Rejected => "Rejected",
                        Status::Cancelled => "Cancelled",
                        Status::Failed => "Failed",
                    }
                };
                ui.colored_label(if live_invalid { RED } else { PURPLE }, label);
                if let Some((added, removed)) = live_counts {
                    if status == Status::Ready || status == Status::Approved || status == Status::Committed {
                        ui.colored_label(GREEN, format!("+{added}"));
                        ui.colored_label(RED, format!("−{removed}"));
                    }
                }
                if status == Status::Generating {
                    let progress = match live_progress.unwrap_or(Progress::Connecting) {
                        Progress::Connecting => "Connecting to model".to_owned(),
                        Progress::Reasoning(bytes) => format!("Reasoning · {bytes} bytes"),
                        Progress::Generating(bytes) => format!("Editing · {bytes} bytes"),
                        Progress::Utility => "Running utility".to_owned(),
                    };
                    ui.label(RichText::new(progress).size(12.0).color(MUTED));
                    if let Some(follow) = live_follow.as_deref_mut() {
                        let response = ui.checkbox(follow, "Follow");
                        if response.changed() && *follow {
                            if let Some(reanchor) = live_follow_reanchor.as_mut() {
                                **reanchor = true;
                            }
                        }
                    }
                }
                if !live_detail.as_deref().unwrap_or("").is_empty() {
                    ui.label(RichText::new(live_detail.as_deref().unwrap()).color(RED).size(12.0));
                }
            } else {
                if !cfg!(windows) {
                    ui.label(RichText::new("Read only").size(12.0).color(MUTED));
                }
                if file.dirty() {
                    save = ui.add_enabled(!busy, egui::Button::new("Save")).clicked();
                }
            }
        });
        if pending.is_some() && pending == live_id {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Review the live document above before saving.").size(12.0).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Reject").clicked() {
                        decision = Some(false);
                    }
                    if ui.add_enabled(
                        live_status == Some(Status::Ready) && !live_invalid,
                        egui::Button::new("Approve and save"),
                    ).clicked() {
                        decision = Some(true);
                    }
                });
            });
        }
        ui.separator();
        refresh_editor_job(file);
        let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, _: f32| {
            let mut job = if file.job.text == buffer.as_str() {
                file.job.clone()
            } else {
                egui::text::LayoutJob::simple(
                    buffer.as_str().to_owned(),
                    FontId::monospace(17.0),
                    TEXT,
                    f32::INFINITY,
                )
            };
            job.wrap.max_width = f32::INFINITY;
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let viewport = ui.available_rect_before_wrap();
        let user_scrolled = ui.input(|input| {
            should_pause_follow(input.smooth_scroll_delta.y, input.pointer.hover_pos(), viewport)
        });
        if user_scrolled {
            if let Some(follow) = live_follow.as_deref_mut() {
                *follow = false;
            }
            if let Some(reanchor) = live_follow_reanchor.as_mut() {
                **reanchor = false;
            }
        }
        let follow = live_status == Some(Status::Generating)
            && live_follow.as_deref().copied().unwrap_or(false);
        let reanchor = live_follow_reanchor.as_deref().copied().unwrap_or(false);
        let last_bottom = live_follow_offset.as_deref().copied().unwrap_or(0.0);
        let scroll_area = egui::ScrollArea::both()
            .id_salt(("source", &file.path))
            .auto_shrink([false, false])
            .stick_to_bottom(follow_sticks_to_bottom(follow, reanchor));
        let scroll_area = if let Some(offset) = follow_scroll_target(follow, reanchor, last_bottom) {
            scroll_area.vertical_scroll_offset(offset)
        } else {
            scroll_area
        };
        let scroll_output = scroll_area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.horizontal_top(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&file.numbers)
                            .monospace()
                            .size(17.0)
                            .color(LINE_NUMBER_COLOR),
                    )
                    .selectable(false),
                );
                let response = if cfg!(windows) {
                    ui.add_enabled_ui(live_status.is_none(), |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut file.text)
                                .code_editor()
                                .id_salt("source_edit")
                                .font(FontId::monospace(17.0))
                                .frame(Frame::NONE)
                                .desired_rows(1)
                                .char_limit(FILE_LIMIT)
                                .desired_width(ui.available_width().max(100.0))
                                .layouter(&mut layouter),
                        )
                    }).inner
                } else {
                    ui.add(
                        egui::Label::new(file.job.clone())
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .selectable(true),
                    )
                };
                if response.changed() {
                    file.numbers = line_numbers(&file.text);
                    file.dirty = file.text != file.baseline;
                }
                if response.has_focus() && save_key {
                    save = true;
                }
            });
        });
        let bottom_offset = max_scroll_offset(
            scroll_output.content_size.y,
            scroll_output.inner_rect.height(),
        );
        if let Some(offset) = live_follow_offset {
            *offset = bottom_offset;
        }
        if follow {
            if let Some(reanchor) = live_follow_reanchor.as_mut() {
                **reanchor = !is_at_scroll_bottom(
                    scroll_output.state.clamped_offset().y,
                    scroll_output.content_size.y,
                    scroll_output.inner_rect.height(),
                );
            }
        }
        if save && !busy && live_status.is_none() && file.dirty() {
            self.save(index);
        }
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_number_gutter_uses_a_fixed_neutral_grey() {
        assert_eq!(LINE_NUMBER_COLOR, Color32::from_rgb(110, 114, 122));
    }

    #[test]
    fn follow_reanchors_after_content_grows_while_paused() {
        let old_bottom = max_scroll_offset(1_000.0, 400.0);
        assert_eq!(old_bottom, 600.0);
        assert_eq!(follow_scroll_target(true, true, old_bottom), Some(old_bottom));

        // If the document grows between the user's last frame and re-enabling
        // Follow, the first target may be stale. Keep re-anchoring until the
        // measured viewport reaches the new bottom.
        assert!(!is_at_scroll_bottom(old_bottom, 1_200.0, 400.0));
        let new_bottom = max_scroll_offset(1_200.0, 400.0);
        assert_eq!(follow_scroll_target(true, true, new_bottom), Some(800.0));
        assert!(is_at_scroll_bottom(new_bottom, 1_200.0, 400.0));

        assert_eq!(follow_scroll_target(true, false, new_bottom), None);
        assert_eq!(follow_scroll_target(false, true, new_bottom), None);
        assert!(!follow_sticks_to_bottom(true, true));
        assert!(follow_sticks_to_bottom(true, false));
        assert!(!follow_sticks_to_bottom(false, false));
    }

    #[test]
    fn live_follow_pauses_only_for_user_scroll_inside_the_editor_viewport() {
        let viewport = Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(210.0, 220.0));
        assert!(should_pause_follow(-24.0, Some(egui::pos2(100.0, 100.0)), viewport));
        assert!(!should_pause_follow(0.0, Some(egui::pos2(100.0, 100.0)), viewport));
        assert!(!should_pause_follow(24.0, Some(egui::pos2(300.0, 100.0)), viewport));
        assert!(!should_pause_follow(-24.0, None, viewport));
    }

    #[test]
    fn center_editor_applies_streamed_edits_incrementally_and_preserves_crlf() {
        let begin = Begin {
            id: 19,
            path: PathBuf::from("example.rs"),
            original: std::sync::Arc::from("one\r\ntwo\r\n"),
            original_revision: "revision".into(),
            strategy: crate::live_edit::Strategy::Incremental,
        };
        let mut live = LiveFile::new(begin);
        live.change(Change { range: 5..8, text: "T".into(), revision: 1 });
        assert_eq!(live.file.text, "one\nT\n");
        live.change(Change { range: 5..6, text: "TWO".into(), revision: 2 });
        assert_eq!(live.file.text, "one\nTWO\n");
        assert_eq!(live.raw, "one\r\nTWO\r\n");
        assert_eq!(live.file.numbers, "1\n2\n3");
        assert!(!live.invalid);
    }

    #[test]
    fn full_replacement_starts_with_an_empty_center_document() {
        let begin = Begin {
            id: 21,
            path: PathBuf::from("example.rs"),
            original: std::sync::Arc::from("old\nsource\n"),
            original_revision: "revision".into(),
            strategy: Strategy::Full,
        };
        let mut live = LiveFile::new(begin);
        assert!(live.file.text.is_empty());
        live.change(Change { range: 0..0, text: "new".into(), revision: 1 });
        live.change(Change { range: 3..3, text: "\n".into(), revision: 2 });
        assert_eq!(live.file.text, "new\n");
        assert_eq!(live.raw, "new\n");
        assert!(!live.invalid);
    }

    #[test]
    fn full_preview_reconciliation_removes_stale_streamed_closing_lines() {
        let expected = "<section>\n</section>\n";
        let begin = Begin {
            id: 22,
            path: PathBuf::from("index.html"),
            original: std::sync::Arc::from("<section>\nold\n</section>\n"),
            original_revision: "revision".into(),
            strategy: Strategy::Full,
        };
        let mut live = LiveFile::new(begin);
        let streamed = "<section>\n</section>\n</section>\n";
        live.change(Change {
            range: 0..0,
            text: streamed.into(),
            revision: 1,
        });
        assert_eq!(live.file.text, streamed);

        let raw_len = live.raw.len();
        live.change(Change {
            range: 0..raw_len,
            text: expected.into(),
            revision: 2,
        });
        assert_eq!(live.file.text, expected);
        assert_eq!(live.raw, expected);
        assert_eq!(live.file.numbers, "1\n2\n3");
        assert!(!live.invalid);
        refresh_editor_job(&mut live.file);
        assert_eq!(live.file.job.text, expected);
    }

    #[test]
    fn center_editor_rejects_out_of_order_live_changes_without_corrupting_text() {
        let begin = Begin {
            id: 20,
            path: PathBuf::from("example.rs"),
            original: std::sync::Arc::from("one\ntwo\n"),
            original_revision: "revision".into(),
            strategy: crate::live_edit::Strategy::Incremental,
        };
        let mut live = LiveFile::new(begin);
        live.change(Change { range: 0..3, text: "ONE".into(), revision: 2 });
        assert!(live.invalid);
        assert_eq!(live.file.text, "one\ntwo\n");
        assert_eq!(live.raw, "one\ntwo\n");
    }

    #[test]
    fn live_rust_source_is_rehighlighted_after_each_streamed_update() {
        let begin = Begin {
            id: 31,
            path: PathBuf::from("example.rs"),
            original: std::sync::Arc::from(""),
            original_revision: "revision".into(),
            strategy: Strategy::Full,
        };
        let mut live = LiveFile::new(begin);
        let source = "fn main() {\n    let answer = 42;\n    println!(\"{answer}\");\n}\n";
        live.change(Change { range: 0..0, text: source.into(), revision: 1 });
        assert_eq!(live.file.text, source);

        refresh_editor_job(&mut live.file);
        assert_eq!(live.file.job.text, source);
        assert!(live.file.job.sections.len() > 1);

        let updated = format!("{source}// streamed\n");
        live.change(Change {
            range: source.len()..source.len(),
            text: "// streamed\n".into(),
            revision: 2,
        });
        refresh_editor_job(&mut live.file);
        assert_eq!(live.file.job.text, updated);
        assert!(live.file.job.sections.len() > 1);
    }

    #[test]
    fn source_layout_preserves_unicode_and_line_numbers() {
        for text in [
            "",
            "fn main() {\n    // café\n}\n",
            "[Source revision: example]\ntext",
        ] {
            let job = editor_job(text, Path::new("example.rs"));
            assert_eq!(job.text, text);
        }
        assert_eq!(line_numbers("one\ntwo\n"), "1\n2\n3");
    }

    #[test]
    fn source_tabs_keep_original_line_endings_and_unsaved_state() {
        let file = File::from_text(PathBuf::from("example.rs"), "one\r\ntwo\r\n".into());
        assert!(file.crlf);
        assert_eq!(file.text, "one\ntwo\n");
        assert_eq!(file.original, "one\r\ntwo\r\n");
        let mut editor = Editor {
            tabs: vec![
                Tab::File(file),
                Tab::Live(LiveFile::new(Begin {
                    id: 4,
                    path: PathBuf::from("other.rs"),
                    original: std::sync::Arc::from("old\n"),
                    original_revision: "abc".into(),
                    strategy: crate::live_edit::Strategy::Incremental,
                })),
            ],
            selected: Some(1),
            ..Default::default()
        };
        if let Tab::File(file) = &mut editor.tabs[0] {
            file.text.push_str("three\n");
            file.dirty = file.text != file.baseline;
        }
        assert!(editor.dirty());
        editor.close(0);
        assert_eq!(editor.selected, Some(0));
        assert!(!editor.dirty());
    }

    #[test]
    fn screenshot_images_open_in_center_editor_as_read_only_reusable_tabs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut editor = Editor::default();
        editor.reset(root);
        let initial_count = editor.tab_count();
        let image = egui::ColorImage::new([2, 3], vec![Color32::WHITE; 6]);
        editor.open_image(41, "Screenshot 41.png".into(), image.clone());

        assert_eq!(editor.tab_count(), initial_count + 1);
        assert_eq!(editor.selected_path(), None);
        assert!(!editor.dirty());
        assert!(matches!(&editor.tabs[editor.selected.unwrap()], Tab::Image(tab)
            if tab.id == 41 && tab.title == "Screenshot 41.png" && tab.image.resolution() == [2, 3]));

        let first_revision = match &editor.tabs[editor.selected.unwrap()] {
            Tab::Image(tab) => tab.revision.clone(),
            _ => unreachable!(),
        };
        let replacement = egui::ColorImage::new([4, 2], vec![Color32::BLACK; 8]);
        editor.open_image(41, "Screenshot 41.png".into(), replacement);
        assert_eq!(editor.tab_count(), initial_count + 1);
        assert!(
            matches!(&editor.tabs[editor.selected.unwrap()], Tab::Image(tab)
                if tab.id == 41 && tab.image.resolution() == [4, 2] && tab.texture.is_none()
                    && tab.revision != first_revision)
        );
    }

    #[test]
    fn workspace_editor_opens_full_size_screenshot_artifacts() {
        let preview = crate::screenshot::Preview::from_rgb_native(image::RgbImage::from_pixel(
            1280,
            800,
            image::Rgb([36, 48, 64]),
        ));
        let image = preview.artifact().unwrap().color_image().unwrap();
        let mut editor = Editor::default();

        editor.open_image(42, "Screenshot 42.png".into(), image);

        assert_eq!(editor.tab_count(), 1);
        assert_eq!(editor.selected_path(), None);
        assert!(!editor.dirty());
        assert!(matches!(
            &editor.tabs[editor.selected.unwrap()],
            Tab::Image(tab)
                if tab.id == 42
                    && tab.title == "Screenshot 42.png"
                    && tab.image.resolution() == [1280, 800]
        ));
    }

    #[test]
    fn computer_monitor_images_replace_one_center_preview_as_a_group() {
        let mut editor = Editor::default();
        let first = egui::ColorImage::new([2, 3], vec![Color32::WHITE; 6]);
        let second = egui::ColorImage::new([4, 2], vec![Color32::BLACK; 8]);
        editor.open_computer_images(vec![
            ("Monitor 0 · Primary".into(), first),
            ("Monitor 1 · Portrait".into(), second),
        ]);
        let count = editor.tab_count();
        let first_revision = match &editor.tabs[editor.selected.unwrap()] {
            Tab::ComputerPreview(tab) => tab.revision.clone(),
            _ => unreachable!(),
        };
        assert_eq!(count, 1);
        assert!(
            matches!(&editor.tabs[editor.selected.unwrap()], Tab::ComputerPreview(tab)
                if tab.id == u64::MAX
                    && tab.title == "Computer Use · Latest"
                    && tab.screens.len() == 2
                    && tab.screens[0].image.resolution() == [2, 3]
                    && tab.screens[1].image.resolution() == [4, 2])
        );

        let replacement = egui::ColorImage::new([8, 5], vec![Color32::from_gray(128); 40]);
        editor.open_computer_images(vec![("Monitor 1 · Portrait".into(), replacement)]);
        assert_eq!(editor.tab_count(), count);
        assert!(
            matches!(&editor.tabs[editor.selected.unwrap()], Tab::ComputerPreview(tab)
                if tab.id == u64::MAX
                    && tab.screens.len() == 1
                    && tab.screens[0].image.resolution() == [8, 5]
                    && tab.screens[0].texture.is_none()
                    && tab.revision != first_revision)
        );
    }

    #[test]
    fn editor_reuses_tabs_and_rejects_files_outside_workspace() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut editor = Editor::default();
        editor.reset(root);
        let count = editor.tab_count();
        assert!(count > 0);
        assert!(editor.open_file(&root.join("src/main.rs")));
        assert_eq!(editor.tab_count(), count);
        let path = root.join("src/main.rs");
        let original = crate::editing::read_source(&path, FILE_LIMIT).unwrap();
        editor.begin_live(Begin {
            id: 7,
            path: path.clone(),
            original: std::sync::Arc::from(original.clone()),
            original_revision: crate::source::revision(&original),
            strategy: crate::live_edit::Strategy::Incremental,
        });
        assert_eq!(editor.tab_count(), count);
        editor.end_live(7, Status::Committed, String::new());
        assert!(editor.open_file(&path));
        assert_eq!(editor.tab_count(), count);
        assert!(matches!(
            editor.tabs[editor.selected.unwrap()],
            Tab::File(_)
        ));
        assert!(!editor.open_file(&std::env::temp_dir()));
    }

    #[cfg(windows)]
    #[test]
    fn saving_preserves_line_endings_and_detects_disk_changes() {
        use std::io::Write;
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let path =
            std::env::temp_dir().join(format!("agenthera_editor_{}.rs", crate::history::new_id()));
        let mut disk = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let fixture = Fixture(path);
        disk.write_all(b"one\r\n").unwrap();
        drop(disk);
        let mut file = File::read(fixture.0.clone()).unwrap();
        file.text.push_str("two\n");
        file.save().unwrap();
        assert_eq!(std::fs::read(&fixture.0).unwrap(), b"one\r\ntwo\r\n");
        std::fs::write(&fixture.0, b"changed\r\n").unwrap();
        file.text.push_str("three\n");
        assert!(file.save().is_err());
        assert_eq!(std::fs::read(&fixture.0).unwrap(), b"changed\r\n");
    }
}
