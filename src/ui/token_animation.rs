// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use super::{egui, Color32, Instant, Duration};
use crate::{runtime::StreamingStyle, stream::TokenProbability};
use egui::{text::{CCursor, LayoutJob, TextFormat}, pos2, vec2, Align2, Rect, Sense, TextStyle};
use std::ops::Range;

// The model keeps streaming at full speed. Only the visual preview is paced,
// allowing probability alternatives to be read before sampled text is revealed.
const DURATION: Duration = Duration::from_millis(200);
const TOKEN_INTERVAL: Duration = Duration::from_millis(33);
const MAX_QUEUED: usize = 8192;
const MAX_LANES: usize = 6;
const PREVIEW_GUTTER: f32 = 88.0;
const PREVIEW_FONT_SIZE: f32 = 12.0;
const LANE_HEIGHT: f32 = 14.0;

#[derive(Clone)]
struct Active {
    range: Range<usize>,
    token: TokenProbability,
    at: Instant,
}

#[derive(Clone, Default)]
pub(super) struct Animation {
    style: StreamingStyle,
    next_at: Option<Instant>,
    active: Vec<Active>,
}

impl Animation {
    pub(super) fn push(&mut self, text: &str, tokens: Vec<TokenProbability>, at: Instant, style: StreamingStyle) {
        self.style = style;
        self.active.retain(|item| at < item.at + DURATION);
        if style == StreamingStyle::Standard {
            self.active.clear();
            self.next_at = None;
            return;
        }
        let joined: String = tokens.iter().map(|token| token.text.as_str()).collect();
        if !text.ends_with(&joined) { return; }

        let mut offset = text.len() - joined.len();
        let mut scheduled = self.next_at.map_or(at, |next| next.max(at));
        for token in tokens {
            let start = offset;
            offset += token.text.len();
            if token.alternatives.is_empty() || token.text.trim().is_empty()
                || token.text.chars().any(char::is_control) { continue; }

            if self.active.len() >= MAX_QUEUED { break; }
            self.active.push(Active { range: start..offset, token, at: scheduled });
            scheduled += TOKEN_INTERVAL;
        }
        self.next_at = Some(scheduled);
    }

    // Plain prose is rendered with a paced preview. Markdown, code, lists and
    // structured content keep the normal renderer rather than being distorted.
    pub(super) fn render(&self, ui: &mut egui::Ui, text: &str) -> bool {
        let now = Instant::now();
        if self.style == StreamingStyle::Standard || !plain_body(text) { return false; }

        let queued: Vec<_> = self.active.iter().filter(|item|
            text.get(item.range.clone()) == Some(item.token.text.as_str())
                && now < item.at + DURATION
        ).collect();
        if queued.is_empty() { return false; }

        let font = TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().text_color();
        let accent = Color32::from_rgb(183, 157, 255);
        let preview_font = egui::FontId::new(PREVIEW_FONT_SIZE, font.family.clone());
        let format = |color| TextFormat { font_id: font.clone(), color, ..Default::default() };
        let width = ui.available_width().max(1.0);

        let mut measured_job = LayoutJob::default();
        measured_job.wrap.max_width = width;
        measured_job.append(text, 0.0, format(color));
        let measured = ui.painter().layout_job(measured_job);

        // Keep the real sampled text hidden until its scheduled animation has
        // settled. Future queue entries remain invisible, so the preview itself
        // visibly trails the model instead of revealing the completed answer.
        let mut visible = LayoutJob::default();
        visible.wrap.max_width = width;
        let mut cursor = 0usize;
        let mut overlays = Vec::new();
        for item in &queued {
            let lo = item.range.start;
            let hi = item.range.end;
            if lo < cursor { continue; }
            let from = measured.pos_from_cursor(CCursor::new(text[..lo].chars().count()));
            let to = measured.pos_from_cursor(CCursor::new(text[..hi].chars().count()));
            if (from.min.y - to.min.y).abs() > 0.5 || to.min.x <= from.min.x {
                continue;
            }
            visible.append(&text[cursor..lo], 0.0, format(color));
            visible.append(&text[lo..hi], 0.0, format(Color32::TRANSPARENT));
            cursor = hi;
            overlays.push((item, from));
        }
        visible.append(&text[cursor..], 0.0, format(color));
        let galley = ui.painter().layout_job(visible);
        let (rect, _) = ui.allocate_exact_size(
            vec2(width, galley.size().y + PREVIEW_GUTTER), Sense::hover());
        let text_origin = rect.min + vec2(0.0, PREVIEW_GUTTER);
        ui.painter().galley(text_origin, galley, color);

        for (item, from) in overlays {
            if item.at > now { continue; }
            let elapsed = now.duration_since(item.at);
            let t = (elapsed.as_secs_f32() / DURATION.as_secs_f32()).clamp(0.0, 1.0);
            let age_lane = (elapsed.as_millis() / TOKEN_INTERVAL.as_millis())
                .min((MAX_LANES - 1) as u128) as f32;
            let origin = text_origin + from.min.to_vec2();
            // Give alternatives their own horizontal room. The old renderer
            // clipped them to the sampled token width, often hiding every
            // candidate longer than one or two characters.
            let right = rect.right().min(origin.x + 180.0);
            let lane_y = origin.y - (age_lane + 1.0) * LANE_HEIGHT;
            let clip = Rect::from_min_max(
                pos2(origin.x, lane_y - 1.0),
                pos2(right, lane_y + PREVIEW_FONT_SIZE + 1.0),
            );
            let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(clip));
            let draw = |value: &str, x: f32, y: f32, alpha: f32, tint: Color32| {
                painter.text(pos2(x, y), Align2::LEFT_TOP, value, preview_font.clone(),
                    tint.gamma_multiply(alpha.clamp(0.0, 1.0)));
            };
            let alternatives = &item.token.alternatives;
            match self.style {
                StreamingStyle::Sequential => {
                    let n = alternatives.len();
                    let step = t * n as f32;
                    let index = (step.floor() as usize).min(n);
                    let fraction = step - index as f32;
                    let candidate = |i: usize| if i == n {
                        item.token.text.as_str()
                    } else {
                        alternatives[i].text.as_str()
                    };
                    let tint = |i: usize| if i == n { color } else { accent };
                    let alpha = |i: usize| if i == n { 0.35 + 0.65 * t } else { 0.9 };
                    let rise = (1.0 - fraction) * 5.0;
                    draw(candidate(index), origin.x, lane_y - rise,
                        alpha(index) * (1.0 - fraction), tint(index));
                    if index < n {
                        draw(candidate(index + 1), origin.x, lane_y - rise,
                            alpha(index + 1) * fraction, tint(index + 1));
                    }
                }
                StreamingStyle::Convergence => {
                    let fade = 1.0 - t;
                    for (index, candidate) in alternatives.iter().rev().enumerate() {
                        draw(&candidate.text, origin.x,
                            lane_y - (index as f32 * 7.0) * fade,
                            (0.35 + candidate.probability.sqrt() * 0.65) * fade, accent);
                    }
                    draw(&item.token.text, origin.x, lane_y, 0.25 + 0.75 * t, color);
                }
                StreamingStyle::Standard => {}
            }
        }

        // Continue repainting even when all queued tokens are waiting their turn.
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        true
    }
}

fn plain_body(text: &str) -> bool {
    use pulldown_cmark::{Event, Tag, TagEnd};
    if text.is_empty() || text.trim_start() != text || text.contains(['\r', '\t'])
        || text.contains("  ")
        || text.contains(['<', '>', '\u{60}', '\\', '[', ']', '*', '_', '~']) {
        return false;
    }
    let mut in_paragraph = false;
    let mut saw_text = false;
    for (event, span) in super::team_markdown_parser(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Paragraph) if !in_paragraph => in_paragraph = true,
            Event::End(TagEnd::Paragraph) if in_paragraph => in_paragraph = false,
            Event::Text(value) if in_paragraph && text.get(span.clone()) == Some(value.as_ref()) => saw_text = true,
            Event::SoftBreak | Event::HardBreak if in_paragraph => {}
            _ => return false,
        }
    }
    saw_text && !in_paragraph
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::TokenCandidate;

    fn token(text: &str) -> TokenProbability {
        TokenProbability {
            text: text.into(),
            alternatives: vec![TokenCandidate { text: "alternate".into(), probability: 0.2 }],
        }
    }

    #[test]
    fn prose_only_and_multiline_plain_text_are_supported() {
        assert!(plain_body("Hello world."));
        assert!(plain_body("First paragraph.\n\nSecond paragraph."));
        assert!(!plain_body("# Title\n\nHello world."));
        assert!(!plain_body("Hello **world**."));
        assert!(!plain_body("```rust\nfn main() {}\n```"));
        assert!(!plain_body("- Hello world."));
    }

    #[test]
    fn live_tokens_are_queued_across_stream_events() {
        let mut animation = Animation::default();
        let start = Instant::now();
        animation.push("a", vec![token("a")], start, StreamingStyle::Sequential);
        animation.push("ab", vec![token("b")], start + Duration::from_millis(33), StreamingStyle::Sequential);
        animation.push("abc", vec![token("c")], start + Duration::from_millis(66), StreamingStyle::Sequential);

        assert_eq!(animation.active.len(), 3);
        assert_eq!(animation.active[0].at, start);
        assert_eq!(animation.active[1].at, start + Duration::from_millis(33));
        assert_eq!(animation.active[2].at, start + Duration::from_millis(66));
        assert!(animation.next_at.unwrap() > start + Duration::from_millis(60));
        assert_eq!(DURATION, Duration::from_millis(200));
        assert_eq!(TOKEN_INTERVAL, Duration::from_millis(33));
        assert!(PREVIEW_GUTTER >= MAX_LANES as f32 * LANE_HEIGHT);
    }

    #[test]
    fn playback_queue_is_bounded_and_requires_exact_suffix() {
        let mut animation = Animation::default();
        let start = Instant::now();
        animation.push("no", vec![token("x")], start, StreamingStyle::Sequential);
        assert!(animation.active.is_empty());
        let text = "x".repeat(100);
        animation.push(&text, vec![token("x"); 100], start, StreamingStyle::Convergence);
        assert_eq!(animation.active.len(), 100);
        assert_eq!(animation.active.last().unwrap().range, 99..100);
    }
}
