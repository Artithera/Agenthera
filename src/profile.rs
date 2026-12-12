// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use std::{fs, io::{Cursor, Read}, path::{Path, PathBuf}};

const MAX_INPUT: u64 = 12 * 1024 * 1024;
const SIZE: u32 = 128;

fn picture_path() -> Result<PathBuf, String> {
    Ok(crate::runtime::preferences_path().parent().ok_or("Invalid application settings path.")?.join("profile.png"))
}
fn decode(path: &Path) -> Result<image::RgbaImage, String> {
    let file = fs::File::open(path).map_err(|e| format!("Cannot open picture: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() { return Err("Select a regular image file.".into()); }
    let mut bytes = Vec::new();
    file.take(MAX_INPUT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_INPUT { return Err("Profile picture exceeds 12 MiB.".into()); }
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    let source = reader.decode().map_err(|e| format!("Unsupported or invalid image: {e}"))?;
    Ok(source.resize_to_fill(SIZE, SIZE, image::imageops::FilterType::Triangle).to_rgba8())
}
fn circular_mask(mut image: image::RgbaImage) -> image::RgbaImage {
    let radius = SIZE as f32 / 2.0;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let distance = ((x as f32 + 0.5 - radius).powi(2) + (y as f32 + 0.5 - radius).powi(2)).sqrt();
        let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
        pixel[3] = (pixel[3] as f32 * coverage).round() as u8;
    }
    image
}
fn circular(image: image::RgbaImage) -> egui::ColorImage {
    let image = circular_mask(image);
    egui::ColorImage::from_rgba_unmultiplied([SIZE as usize, SIZE as usize], image.as_raw())
}
#[derive(Default)]
pub struct Profile { texture: Option<egui::TextureHandle> }
impl Profile {
    pub fn load(ctx: &egui::Context) -> Self {
        let texture = picture_path().ok().and_then(|path| decode(&path).ok())
            .map(|image| ctx.load_texture("user_profile", circular(image), egui::TextureOptions::LINEAR));
        Self { texture }
    }
    pub fn import(&mut self, ctx: &egui::Context, path: &str) -> Result<(), String> {
        if path.is_empty() { return Err("Enter the path to a local image file.".into()); }
        let image = decode(Path::new(path))?;
        let target = picture_path()?;
        fs::create_dir_all(target.parent().ok_or("Invalid profile directory.")?).map_err(|e| e.to_string())?;
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image.clone()).write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        crate::agent::write_private(&target, &png.into_inner())?;
        self.texture = Some(ctx.load_texture("user_profile", circular(image), egui::TextureOptions::LINEAR));
        Ok(())
    }
    pub fn remove(&mut self) -> Result<(), String> {
        match fs::remove_file(picture_path()?) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(error.to_string()),
        }
        self.texture = None;
        Ok(())
    }
    pub fn show(&self, ui: &mut egui::Ui, size: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        let p = ui.painter();
        let center = rect.center();
        p.circle_filled(center, size * 0.5, Color32::from_rgb(47, 49, 61));
        if let Some(texture) = &self.texture {
            p.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        } else {
            let color = Color32::from_rgb(192, 196, 211);
            p.circle_filled(center - Vec2::new(0.0, size * 0.15), size * 0.11, color);
            let body = Rect::from_center_size(center + Vec2::new(0.0, size * 0.15), Vec2::new(size * 0.46, size * 0.24));
            p.rect_filled(body, (size * 0.12) as u8, color);
        }
    }
}
pub fn bot(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let ink = Color32::from_rgb(192, 173, 255);
    p.circle_filled(c, size * 0.5, Color32::from_rgb(47, 36, 79));
    let head = Rect::from_center_size(c + Vec2::new(0.0, size * 0.035), Vec2::new(size * 0.57, size * 0.43));
    p.rect_stroke(head, (size * 0.10) as u8, Stroke::new((size * 0.05).max(1.0), ink), egui::StrokeKind::Inside);
    p.line_segment([c - Vec2::new(0.0, size * 0.18), c - Vec2::new(0.0, size * 0.30)], Stroke::new((size * 0.045).max(1.0), ink));
    p.circle_filled(c - Vec2::new(0.0, size * 0.31), size * 0.038, ink);
    for side in [-1.0, 1.0] { p.circle_filled(c + Vec2::new(side * size * 0.12, size * 0.025), size * 0.04, ink); }
}
/// Resolve the saved card title so earlier conversations use the same artwork.
pub fn advisor(ui: &mut egui::Ui, name: &str, size: f32) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    response.on_hover_text(name);
    if !ui.is_rect_visible(rect) { return; }
    let p = ui.painter();
    let scale = size / 32.0;
    let at = |x, y| rect.min + Vec2::new(x, y) * scale;
    let block = |x, y, w, h, r: f32, color| {
        let bounds = Rect::from_center_size(at(x, y), Vec2::new(w, h) * scale);
        p.rect_filled(bounds, (r * scale).round() as u8, color);
    };
    match name {
        "Practicality" => {
            let background = Color32::from_rgb(72, 49, 20);
            let ink = Color32::from_rgb(255, 199, 89);
            p.circle_filled(rect.center(), size * 0.5, background);
            block(16., 18., 17., 14., 4., ink);
            p.circle_filled(at(16., 13.), 7.5 * scale, ink);
            block(16., 18., 13., 8., 2., background);
            block(16., 13., 22., 2.5, 1., ink);
            block(16., 7., 2., 6., 1., background);
            for x in [13., 19.] { block(x, 18., 2., 3.5, 1., ink); }
        }
        "Strategist" => {
            let background = Color32::from_rgb(20, 52, 79);
            let ink = Color32::from_rgb(116, 210, 255);
            let stroke = Stroke::new(1.8 * scale, ink);
            p.circle_filled(rect.center(), size * 0.5, background);
            for (x, tip) in [(11., 8.), (21., 24.)] {
                p.line_segment([at(x, 11.), at(tip, 6.)], stroke);
                p.circle_filled(at(tip, 6.), 1.6 * scale, ink);
            }
            block(16., 17., 19., 15., 5., ink);
            block(16., 16., 16., 7., 3., background);
            block(16., 16., 11., 2., 1., ink);
            block(16., 22., 5., 1.5, 1., background);
        }
        "Critic" => {
            let background = Color32::from_rgb(78, 35, 50);
            let ink = Color32::from_rgb(255, 148, 148);
            let stroke = Stroke::new(1.8 * scale, ink);
            p.circle_filled(rect.center(), size * 0.5, background);
            block(15., 16., 17., 17., 5., ink);
            p.line_segment([at(10., 12.), at(14., 13.5)], Stroke::new(2. * scale, background));
            p.circle_filled(at(12., 16.), 1.4 * scale, background);
            block(15., 21., 5., 1.5, 1., background);
            p.line_segment([at(24., 18.), at(27., 22.)], stroke);
            p.circle_filled(at(21., 14.5), 6.5 * scale, background);
            p.circle_stroke(at(21., 14.5), 4.7 * scale, stroke);
            p.circle_filled(at(21., 14.5), 1.7 * scale, ink);
        }
        _ => {
            p.circle_filled(rect.center(), size * 0.5, Color32::from_rgb(47, 36, 79));
            p.text(rect.center(), egui::Align2::CENTER_CENTER, name.chars().next().unwrap_or('?'),
                egui::FontId::proportional(size * 0.55), Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picture_is_cropped_and_circular() {
        let src = image::RgbaImage::from_pixel(SIZE, SIZE, image::Rgba([255, 255, 255, 255]));
        let result = circular_mask(src);
        assert_eq!(result.dimensions(), (128, 128));
        assert_eq!(result.get_pixel(0, 0)[3], 0);
        assert_eq!(result.get_pixel(64, 64)[3], 255);
    }
}
