// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use super::{egui, render_message, Color32, CommonMarkCache, Instant, Duration};
use crate::{runtime::StreamingStyle, stream::TokenProbability};
use egui::{text::{CCursor, LayoutJob, TextFormat}, pos2, vec2, Align2, Rect, Sense, TextStyle};
use std::ops::Range;

const DURATION: Duration = Duration::from_millis(650);
const TOKEN_INTERVAL: Duration = Duration::from_nanos(33_333_333);
const MAX_SCHEDULED: usize = 8192;

#[derive(Clone)]
struct Active {
    range: Range<usize>,
    token: TokenProbability,
    at: Instant,
}

#[derive(Clone, Default)]
pub(super) struct Animation {
    style: StreamingStyle,
    active: Vec<Active>,
}

impl Animation {
    pub(super) fn push(&mut self, text: &str, tokens: Vec<TokenProbability>, at: Instant, style: StreamingStyle) {
        self.style = style;
        self.active.clear();
        if style == StreamingStyle::Standard { return; }
        let joined: String = tokens.iter().map(|t| t.text.as_str()).collect();
        if !text.ends_with(&joined) { return; }
        let mut offset = text.len() - joined.len();
        for (index, token) in tokens.into_iter().enumerate() {
            let start = offset;
            offset += token.text.len();
            if token.alternatives.is_empty() || token.text.trim().is_empty() || token.text.chars().any(char::is_control) { continue; }
            self.active.push(Active { range: start..offset, token, at: at + TOKEN_INTERVAL.saturating_mul(index as u32) });
        }
        if self.active.len() > MAX_SCHEDULED {
            self.active.truncate(MAX_SCHEDULED);
        }
    }

    // Only animate the trailing top-level paragraph when the Markdown
    // parser confirms that it contains literal text, not markup or code.
    pub(super) fn render(&self, ui: &mut egui::Ui, cache: &mut CommonMarkCache, text: &str) -> bool {
        let now = Instant::now();
        if self.style == StreamingStyle::Standard { return false; }
        let visible_now = self.active.iter().any(|a| a.at <= now && now.duration_since(a.at) < DURATION);
        let pending = self.active.iter().any(|a| a.at > now);
        if !visible_now {
            if pending { ui.ctx().request_repaint_after(Duration::from_millis(16)); }
            return false;
        }
        let Some(start) = plain_tail(text) else { return false; };
        let paragraph = &text[start..];
        let active: Vec<_> = self.active.iter().filter(|a| a.range.start >= start &&
            text.get(a.range.clone()) == Some(a.token.text.as_str()) &&
            a.at <= now && now.duration_since(a.at) < DURATION).collect();
        if active.is_empty() { return false; }

        // Measure and wrap the sampled text, never the alternative tokens.
        let font = TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().text_color();
        let format = |color| TextFormat { font_id: font.clone(), color, ..Default::default() };
        if start > 0 { render_message(ui, cache, &text[..start]); }
        let width = ui.available_width().max(1.0);
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        job.append(paragraph, 0.0, format(color));
        let measured = ui.painter().layout_job(job);
        let mut overlays = Vec::new();
        for a in active {
            let lo = a.range.start - start;
            let hi = a.range.end - start;
            let from = measured.pos_from_cursor(CCursor::new(paragraph[..lo].chars().count()));
            let to = measured.pos_from_cursor(CCursor::new(paragraph[..hi].chars().count()));
            // Tokens straddling wrapped rows remain normally rendered.
            if (from.min.y - to.min.y).abs() > 0.5 || to.min.x <= from.min.x { continue; }
            overlays.push((a, lo, hi, from, to));
        }
        let mut visible = LayoutJob::default();
        visible.wrap.max_width = width;
        let mut cursor = 0;
        for (_, lo, hi, _, _) in &overlays {
            if *lo < cursor { continue; }
            visible.append(&paragraph[cursor..*lo], 0.0, format(color));
            visible.append(&paragraph[*lo..*hi], 0.0, format(Color32::TRANSPARENT));
            cursor = *hi;
        }
        visible.append(&paragraph[cursor..], 0.0, format(color));
        let galley = ui.painter().layout_job(visible);
        let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
        ui.painter().galley(rect.min, galley, color);
        for (a, _, hi, from, to) in overlays {
            let t = (now.duration_since(a.at).as_secs_f32() / DURATION.as_secs_f32()).clamp(0.0, 1.0);
            let origin = rect.min + from.min.to_vec2();
            let right = if hi == paragraph.len() { rect.right() } else { rect.min.x + to.min.x };
            let clip = Rect::from_min_max(pos2(origin.x, origin.y - 56.0), pos2(right, origin.y + from.height() + 16.0));
            let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(clip));
            let draw = |s: &str, dy: f32, alpha: f32, tint: Color32| {
                painter.text(origin + vec2(0.0, dy), Align2::LEFT_TOP, s,
                    font.clone(), tint.gamma_multiply(alpha.clamp(0.0, 1.0)));
            };
            let accent = Color32::from_rgb(183, 157, 255);
            let alternatives = &a.token.alternatives;
            match self.style {
                StreamingStyle::Sequential => {
                    let n = alternatives.len();
                    let step = t * n as f32;
                    let i = (step.floor() as usize).min(n);
                    let f = step - i as f32;
                    let candidate = |index: usize| if index == n { a.token.text.as_str() } else { alternatives[index].text.as_str() };
                    let offset = 12.0 * (1.0 - f);
                    let opacity = |index: usize| if index == n { 0.35 + 0.65 * t } else { 0.9 };
                    let tint = |index: usize| if index == n { color } else { accent };
                    draw(candidate(i), offset, opacity(i) * (1.0 - f), tint(i));
                    if i < n { draw(candidate(i+1), offset, opacity(i+1) * f, tint(i+1)); }
                }
                StreamingStyle::Convergence => {
                    let fade = 1.0 - t;
                    for (i, candidate) in alternatives.iter().rev().enumerate() {
                        draw(&candidate.text, -((i + 1) as f32 * 14.0) * fade,
                            (0.35 + candidate.probability.sqrt() * 0.65) * fade, accent);
                    }
                    draw(&a.token.text, 0.0, 0.25 + 0.75 * t, color);
                }
                StreamingStyle::Standard => {}
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        true
    }
}

fn plain_tail(text: &str) -> Option<usize> {
    use pulldown_cmark::{Event, Tag, TagEnd};
    let mut depth = 0usize;
    let mut current = None;
    let mut last = None;
    for (event, span) in super::team_markdown_parser(text).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 && matches!(tag, Tag::Paragraph) { current = Some(span.start); }
                else { current = None; }
                depth += 1;
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    last = if matches!(tag, TagEnd::Paragraph) { current.take() } else { None };
                }
            }
            Event::Text(value) if depth == 1 && current.is_some() && text.get(span.clone()) == Some(value.as_ref()) => {}
            _ => { current = None; last = None; }
        }
    }
    let start = last?;
    let tail = &text[start..];
    // Markdown collapses some whitespace. Avoid a raw-text view when the
    // literal layout may differ from the normal viewer.
    if tail.trim_start() != tail || tail.contains(['\n', '\r', '\t']) ||
        tail.contains("  ") || tail.contains(['<', '>', '\u{60}', '\\', '[', ']', '*', '_', '~']) { return None; }
    Some(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::TokenCandidate;

    #[test]
    fn prose_only_and_no_unclosed_code() {
        assert_eq!(plain_tail("Hello world."), Some(0));
        assert_eq!(plain_tail("# Title\n\nHello world."), Some(9));
        assert_eq!(plain_tail("Hello **world**."), None);
        assert_eq!(plain_tail("~~~rust\n\nHello world."), None);
        assert_eq!(plain_tail("- Hello world."), None);
    }

    #[test]
    fn token_animations_use_a_longer_staggered_window() {
        let mut animation = Animation::default();
        let at = Instant::now();
        let candidate = |text: &str| TokenProbability {
            text: text.into(),
            alternatives: vec![TokenCandidate { text: "?".into(), probability: 0.2 }],
        };
        animation.push("ab", vec![candidate("a"), candidate("b")], at, StreamingStyle::Sequential);
        assert_eq!(DURATION, Duration::from_millis(650));
        assert_eq!(animation.active.len(), 2);
        assert_eq!(animation.active[0].at, at);
        assert_eq!(animation.active[1].at, at + TOKEN_INTERVAL);
    }

    #[test]
    fn animations_are_bounded_and_require_exact_suffix() {
        let mut a = Animation::default();
        let at = Instant::now();
        let token = TokenProbability { text: "x".into(), alternatives: vec![TokenCandidate { text: "y".into(), probability: 0.3 }] };
        a.push("no", vec![token.clone()], at, StreamingStyle::Sequential);
        assert!(a.active.is_empty());
        a.push(&"x".repeat(100), vec![token; 100], at, StreamingStyle::Convergence);
        assert_eq!(a.active.len(), MAX_SCHEDULED.min(100));
        assert_eq!(a.active.last().unwrap().range, 99..100);
    }
}
