// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Source preserving Markdown formatting in the native text editor.
use eframe::egui::{self, Color32, FontFamily, FontId, Stroke, text::{LayoutJob, TextFormat}};
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::sync::Arc;

pub fn bold_family() -> FontFamily { FontFamily::Name("Roboto Bold".into()) }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    heading: u8, bold: bool, italic: bool, code: bool, strike: bool, link: bool, quote: bool,
}

fn markdown_job(text: &str) -> LayoutJob {
    let mut styles = vec![Style::default(); text.len()];
    // Offset ranges refer to original UTF-8 bytes, preserving all editor cursor indices.
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        let Some(span) = styles.get_mut(range) else { continue; };
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                for s in span { s.heading = level as u8; s.bold = true; }
            }
            Event::Start(Tag::Strong) => { for s in span { s.bold = true; } }
            Event::Start(Tag::Emphasis) => { for s in span { s.italic = true; } }
            Event::Start(Tag::Strikethrough) => { for s in span { s.strike = true; } }
            Event::Start(Tag::Link { .. }) => { for s in span { s.link = true; } }
            Event::Start(Tag::BlockQuote(_)) => { for s in span { s.quote = true; } }
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => { for s in span { s.code = true; } }
            _ => {}
        }
    }
    let mut job = LayoutJob::default();
    let mut start = 0;
    while start < text.len() {
        let style = styles[start];
        let mut end = start + 1;
        while end < text.len() && styles[end] == style { end += 1; }
        while !text.is_char_boundary(end) { end += 1; }
        let color = if style.code { Color32::from_rgb(204, 185, 255) }
            else if style.link { Color32::from_rgb(153, 180, 255) }
            else if style.quote { Color32::from_rgb(166, 170, 185) }
            else { Color32::from_rgb(229, 231, 238) };
        let size = match style.heading { 1 => 24.0, 2 => 20.0, 3 => 18.0, 4..=6 => 16.0, _ => 14.0 };
        let family = if style.code { FontFamily::Monospace } else if style.bold { bold_family() } else { FontFamily::Proportional };
        job.append(&text[start..end], 0.0, TextFormat {
            font_id: FontId::new(size, family),
            color,
            italics: style.italic && !style.code,
            background: if style.code { Color32::from_rgb(39, 40, 51) } else { Color32::TRANSPARENT },
            underline: if style.link { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
            strikethrough: if style.strike { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
            ..Default::default()
        });
        start = end;
    }
    job
}

#[derive(Default)]
pub struct Composer { job: LayoutJob }

impl Composer {
    pub fn layout(&mut self, ui: &egui::Ui, text: &str, width: f32) -> Arc<egui::Galley> {
        if self.job.text != text { self.job = markdown_job(text); }
        self.job.wrap.max_width = width;
        ui.fonts_mut(|f| f.layout_job(self.job.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_preserves_source_and_formats_unicode() {
        let source = "# Heading\n**bold café** and *italic* and \u{60}code\u{60}\n~~gone~~";
        let job = markdown_job(source);
        assert_eq!(job.text, source);
        assert!(job.sections.iter().any(|s| s.format.font_id.family == bold_family()));
        assert!(job.sections.iter().any(|s| s.format.italics));
        assert!(job.sections.iter().any(|s| s.format.font_id.family == FontFamily::Monospace));
        assert!(job.sections.iter().any(|s| s.format.strikethrough != Stroke::NONE));
    }
}
