//! Drawing primitives on top of tiny-skia, and text through cosmic-text.

use std::collections::HashMap;

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::theme::Color;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    pub fn shrink(&self, by: f32) -> Rect {
        Rect::new(
            self.x + by,
            self.y + by,
            (self.w - 2.0 * by).max(0.0),
            (self.h - 2.0 * by).max(0.0),
        )
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    /// A `w`x`h` rect centered in this one.
    pub fn center(&self, w: f32, h: f32) -> Rect {
        Rect::new(
            self.x + (self.w - w) / 2.0,
            self.y + (self.h - h) / 2.0,
            w,
            h,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontWeight {
    Regular,
    Medium,
    Bold,
}

impl FontWeight {
    fn cosmic(self) -> Weight {
        match self {
            FontWeight::Regular => Weight::NORMAL,
            FontWeight::Medium => Weight::MEDIUM,
            FontWeight::Bold => Weight::BOLD,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    size_bits: u32,
    weight: FontWeight,
    width_bits: u32,
}

/// Shapes and rasterizes text. One per window; keeps shaped layouts cached.
pub struct TextEngine {
    fonts: FontSystem,
    glyphs: SwashCache,
    layouts: HashMap<LayoutKey, Buffer>,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    pub fn new() -> Self {
        Self {
            fonts: FontSystem::new(),
            glyphs: SwashCache::new(),
            layouts: HashMap::new(),
        }
    }

    fn layout(
        &mut self,
        text: &str,
        size: f32,
        weight: FontWeight,
        max_width: Option<f32>,
    ) -> &mut Buffer {
        let key = LayoutKey {
            text: text.to_owned(),
            size_bits: size.to_bits(),
            weight,
            width_bits: max_width.unwrap_or(-1.0).to_bits(),
        };
        if self.layouts.len() > 1024 {
            self.layouts.clear();
        }
        let fonts = &mut self.fonts;
        self.layouts.entry(key).or_insert_with(|| {
            let mut buf = Buffer::new(fonts, Metrics::new(size, (size * 1.35).round()));
            buf.set_size(max_width, None);
            let attrs = Attrs::new()
                .family(Family::SansSerif)
                .weight(weight.cosmic());
            buf.set_text(text, &attrs, Shaping::Advanced, None);
            buf.shape_until_scroll(fonts, false);
            buf
        })
    }

    /// Width and height the text takes, wrapped at `max_width` if given.
    pub fn measure(
        &mut self,
        text: &str,
        size: f32,
        weight: FontWeight,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        let buf = self.layout(text, size, weight, max_width);
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        for run in buf.layout_runs() {
            w = w.max(run.line_w);
            h = run.line_top + run.line_height;
        }
        (w.ceil(), h.ceil())
    }

    /// Draw text with its top-left corner at (x, y).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        pix: &mut PixmapMut,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: FontWeight,
        color: Color,
        max_width: Option<f32>,
    ) {
        // Shape first (borrows self.layouts), then rasterize with the cache.
        self.layout(text, size, weight, max_width);
        let key = LayoutKey {
            text: text.to_owned(),
            size_bits: size.to_bits(),
            weight,
            width_bits: max_width.unwrap_or(-1.0).to_bits(),
        };
        let Some(buf) = self.layouts.get_mut(&key) else {
            return;
        };
        let (pw, ph) = (pix.width() as i32, pix.height() as i32);
        let data = pix.data_mut();
        let (ox, oy) = (x.round() as i32, y.round() as i32);
        let color = cosmic_text::Color::rgba(color.r, color.g, color.b, color.a);
        buf.draw(
            &mut self.fonts,
            &mut self.glyphs,
            color,
            |gx, gy, w, h, c| {
                let a = c.a() as u32;
                if a == 0 {
                    return;
                }
                for yy in 0..h as i32 {
                    for xx in 0..w as i32 {
                        let px = ox + gx + xx;
                        let py = oy + gy + yy;
                        if px < 0 || py < 0 || px >= pw || py >= ph {
                            continue;
                        }
                        let i = ((py * pw + px) * 4) as usize;
                        // tiny-skia stores premultiplied RGBA.
                        let inv = 255 - a;
                        let blend = |s: u8, d: u8| ((s as u32 * a + d as u32 * inv) / 255) as u8;
                        data[i] = blend(c.r(), data[i]);
                        data[i + 1] = blend(c.g(), data[i + 1]);
                        data[i + 2] = blend(c.b(), data[i + 2]);
                        data[i + 3] = (a + data[i + 3] as u32 * inv / 255) as u8;
                    }
                }
            },
        );
    }
}

/// A rounded-rectangle path.
pub fn rounded_rect(r: Rect, radius: f32) -> Option<tiny_skia::Path> {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let (x, y, w, h) = (r.x, r.y, r.w, r.h);
    // Cubic approximation of a quarter circle.
    let k = rad * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + rad, y);
    pb.line_to(x + w - rad, y);
    pb.cubic_to(x + w - rad + k, y, x + w, y + rad - k, x + w, y + rad);
    pb.line_to(x + w, y + h - rad);
    pb.cubic_to(
        x + w,
        y + h - rad + k,
        x + w - rad + k,
        y + h,
        x + w - rad,
        y + h,
    );
    pb.line_to(x + rad, y + h);
    pb.cubic_to(x + rad - k, y + h, x, y + h - rad + k, x, y + h - rad);
    pb.line_to(x, y + rad);
    pb.cubic_to(x, y + rad - k, x + rad - k, y, x + rad, y);
    pb.close();
    pb.finish()
}

fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color.skia());
    p.anti_alias = true;
    p
}

pub fn fill_rect(pix: &mut PixmapMut, r: Rect, radius: f32, color: Color) {
    if let Some(path) = rounded_rect(r, radius) {
        pix.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

pub fn stroke_rect(pix: &mut PixmapMut, r: Rect, radius: f32, width: f32, color: Color) {
    let half = width / 2.0;
    let inner = Rect::new(r.x + half, r.y + half, r.w - width, r.h - width);
    if let Some(path) = rounded_rect(inner, (radius - half).max(0.0)) {
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pix.stroke_path(&path, &paint(color), &stroke, Transform::identity(), None);
    }
}

pub fn fill_circle(pix: &mut PixmapMut, cx: f32, cy: f32, radius: f32, color: Color) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
        pix.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

pub fn stroke_polyline(pix: &mut PixmapMut, points: &[(f32, f32)], width: f32, color: Color) {
    let mut pb = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        };
        pix.stroke_path(&path, &paint(color), &stroke, Transform::identity(), None);
    }
}

/// The Ferrite mark: a pointy-top hexagon with an "F" cut out of it.
/// `size` is the hexagon's height; it is drawn centered at (cx, cy).
pub fn draw_logo(pix: &mut PixmapMut, cx: f32, cy: f32, size: f32, body: Color, mark: Color) {
    let r = size / 2.0;
    let mut pb = PathBuilder::new();
    for i in 0..6 {
        let a = std::f32::consts::FRAC_PI_3 * i as f32 - std::f32::consts::FRAC_PI_2;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    if let Some(hex) = pb.finish() {
        pix.fill_path(
            &hex,
            &paint(body),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    // The F, on a grid relative to the hexagon height.
    let u = size / 13.0;
    let left = cx - 2.4 * u;
    let top = cy - 3.6 * u;
    let stem = u * 1.25;
    fill_rect(pix, Rect::new(left, top, stem, 7.2 * u), u * 0.15, mark);
    fill_rect(pix, Rect::new(left, top, 5.2 * u, stem), u * 0.15, mark);
    fill_rect(
        pix,
        Rect::new(left, top + 3.0 * u, 4.0 * u, stem),
        u * 0.15,
        mark,
    );
}

/// Draw `img` scaled into `r`.
pub fn draw_image(pix: &mut PixmapMut, img: &crate::icons::Image, r: Rect) {
    let Some(src) = tiny_skia::PixmapRef::from_bytes(&img.data, img.width, img.height) else {
        return;
    };
    let sx = r.w / img.width as f32;
    let sy = r.h / img.height as f32;
    let quality = if (sx - 1.0).abs() < 0.01 && (sy - 1.0).abs() < 0.01 {
        tiny_skia::FilterQuality::Nearest
    } else {
        tiny_skia::FilterQuality::Bicubic
    };
    pix.draw_pixmap(
        0,
        0,
        src,
        &tiny_skia::PixmapPaint {
            quality,
            ..Default::default()
        },
        Transform::from_row(sx, 0.0, 0.0, sy, r.x, r.y),
        None,
    );
}
