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
    Light,
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl FontWeight {
    fn cosmic(self) -> Weight {
        match self {
            FontWeight::Light => Weight::LIGHT,
            FontWeight::Regular => Weight::NORMAL,
            FontWeight::Medium => Weight::MEDIUM,
            FontWeight::Semibold => Weight::SEMIBOLD,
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
    mono: bool,
}

/// Shapes and rasterizes text. One per window; keeps shaped layouts cached.
pub struct TextEngine {
    fonts: FontSystem,
    glyphs: SwashCache,
    layouts: HashMap<LayoutKey, Buffer>,
    /// Inter is installed (the desktop's UI font); otherwise the system sans.
    inter: bool,
    inter_display: bool,
    /// Text outside this rectangle is not drawn (scrolling lists).
    pub clip: Option<Rect>,
    /// Every text size is multiplied by this (large text).
    pub size_scale: f32,
    /// Lay out the next calls in the monospace font.
    pub mono: bool,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEngine {
    pub fn new() -> Self {
        let mut fonts = FontSystem::new();
        // A real monospace face for code: the image ships Noto Sans Mono;
        // otherwise any face that says it is monospaced.
        let mono = [
            "Noto Sans Mono",
            "JetBrains Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Source Code Pro",
        ]
        .into_iter()
        .find(|n| {
            fonts
                .db()
                .faces()
                .any(|f| f.families.iter().any(|(m, _)| m == n))
        })
        .map(str::to_string)
        .or_else(|| {
            fonts
                .db()
                .faces()
                .find(|f| f.monospaced)
                .and_then(|f| f.families.first().map(|(n, _)| n.clone()))
        });
        if let Some(m) = mono {
            fonts.db_mut().set_monospace_family(m);
        }
        let has = |name: &str| {
            fonts
                .db()
                .faces()
                .any(|f| f.families.iter().any(|(n, _)| n == name))
        };
        let (inter, inter_display) = (has("Inter"), has("Inter Display"));
        Self {
            fonts,
            glyphs: SwashCache::new(),
            layouts: HashMap::new(),
            inter,
            inter_display,
            clip: None,
            size_scale: 1.0,
            mono: false,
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
            mono: self.mono,
        };
        if self.layouts.len() > 4096 {
            self.layouts.clear();
        }
        let fonts = &mut self.fonts;
        // Inter Display is drawn for the larger sizes it was made for.
        let family = if self.mono {
            Family::Monospace
        } else if size >= 20.0 && self.inter_display {
            Family::Name("Inter Display")
        } else if self.inter {
            Family::Name("Inter")
        } else {
            Family::SansSerif
        };
        self.layouts.entry(key.clone()).or_insert_with(|| {
            let line = if key.mono {
                1.5
            } else if size >= 20.0 {
                1.2
            } else {
                1.4
            };
            let mut buf = Buffer::new(fonts, Metrics::new(size, (size * line).round()));
            buf.set_size(max_width, None);
            let attrs = Attrs::new().family(family).weight(weight.cosmic());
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
        let size = size * self.size_scale;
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
        // At HiDPI, shape and rasterize at the pixel size.
        let k = scale();
        let (x, y, size, max_width) = (
            x * k,
            y * k,
            size * self.size_scale * k,
            max_width.map(|m| m * k),
        );
        // Shape first (borrows self.layouts), then rasterize with the cache.
        self.layout(text, size, weight, max_width);
        let key = LayoutKey {
            text: text.to_owned(),
            size_bits: size.to_bits(),
            weight,
            width_bits: max_width.unwrap_or(-1.0).to_bits(),
            mono: self.mono,
        };
        let Some(buf) = self.layouts.get_mut(&key) else {
            return;
        };
        let (pw, ph) = (pix.width() as i32, pix.height() as i32);
        let (cx0, cy0, cx1, cy1) = match self.clip {
            Some(c) => (
                (c.x * k).max(0.0) as i32,
                (c.y * k).max(0.0) as i32,
                ((c.right() * k) as i32).min(pw),
                ((c.bottom() * k) as i32).min(ph),
            ),
            None => (0, 0, pw, ph),
        };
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
                        if px < cx0 || py < cy0 || px >= cx1 || py >= cy1 {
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

thread_local! {
    static SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// Draw everything `s` times larger (HiDPI): coordinates stay logical.
pub fn set_scale(s: f32) {
    SCALE.with(|c| c.set(if s > 0.0 { s } else { 1.0 }));
}

/// The current drawing scale.
pub fn scale() -> f32 {
    SCALE.with(|c| c.get())
}

/// Logical coordinates to pixels.
fn tf() -> Transform {
    let s = scale();
    Transform::from_scale(s, s)
}

/// The logical size of a pixmap at the current scale.
pub fn logical_size(pix: &PixmapMut) -> (f32, f32) {
    let s = scale();
    (pix.width() as f32 / s, pix.height() as f32 / s)
}

/// A rounded-rectangle path.
pub fn rounded_rect(r: Rect, radius: f32) -> Option<tiny_skia::Path> {
    // Zero-area shapes (an empty progress bar, a collapsed row) draw nothing.
    if !(r.w > 0.0 && r.h > 0.0) {
        return None;
    }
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
        pix.fill_path(&path, &paint(color), FillRule::Winding, tf(), None);
    }
}

/// A rounded rectangle with its own radius per corner: top-left, top-right,
/// bottom-right, bottom-left.
/// A rounded rectangle filled with a gradient from `top` to `bottom`.
pub fn fill_rect_gradient(pix: &mut PixmapMut, r: Rect, radius: f32, top: Color, bottom: Color) {
    gradient(pix, r, radius, top, bottom, false);
}

/// A rounded rectangle filled with a gradient from `left` to `right`.
pub fn fill_rect_gradient_h(pix: &mut PixmapMut, r: Rect, radius: f32, left: Color, right: Color) {
    gradient(pix, r, radius, left, right, true);
}

fn gradient(pix: &mut PixmapMut, r: Rect, radius: f32, a: Color, b: Color, horizontal: bool) {
    let Some(path) = rounded_rect(r, radius) else {
        return;
    };
    // In logical units: fill_path's transform scales the shader too.
    let (x0, y0) = (r.x, r.y);
    let (x1, y1) = if horizontal {
        (r.x + r.w, r.y)
    } else {
        (r.x, r.y + r.h)
    };
    let Some(shader) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(x0, y0),
        tiny_skia::Point::from_xy(x1, y1),
        vec![
            tiny_skia::GradientStop::new(0.0, a.skia()),
            tiny_skia::GradientStop::new(1.0, b.skia()),
        ],
        tiny_skia::SpreadMode::Pad,
        tiny_skia::Transform::identity(),
    ) else {
        fill_rect(pix, r, radius, a);
        return;
    };
    let p = Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    };
    pix.fill_path(&path, &p, FillRule::Winding, tf(), None);
}

pub fn fill_rect_corners(pix: &mut PixmapMut, r: Rect, radii: [f32; 4], color: Color) {
    if !(r.w > 0.0 && r.h > 0.0) {
        return;
    }
    let max = (r.w / 2.0).min(r.h / 2.0);
    let [tl, tr, br, bl] = radii.map(|x| x.clamp(0.0, max));
    let (x, y, w, h) = (r.x, r.y, r.w, r.h);
    let k = 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + tl, y);
    pb.line_to(x + w - tr, y);
    pb.cubic_to(
        x + w - tr + tr * k,
        y,
        x + w,
        y + tr - tr * k,
        x + w,
        y + tr,
    );
    pb.line_to(x + w, y + h - br);
    pb.cubic_to(
        x + w,
        y + h - br + br * k,
        x + w - br + br * k,
        y + h,
        x + w - br,
        y + h,
    );
    pb.line_to(x + bl, y + h);
    pb.cubic_to(
        x + bl - bl * k,
        y + h,
        x,
        y + h - bl + bl * k,
        x,
        y + h - bl,
    );
    pb.line_to(x, y + tl);
    pb.cubic_to(x, y + tl - tl * k, x + tl - tl * k, y, x + tl, y);
    pb.close();
    if let Some(path) = pb.finish() {
        pix.fill_path(&path, &paint(color), FillRule::Winding, tf(), None);
    }
}

/// A soft drop shadow under the rounded rectangle `r` (drawn before it).
/// Approximates a gaussian blur with stacked, growing translucent shapes.
pub fn shadow(pix: &mut PixmapMut, r: Rect, radius: f32, s: crate::theme::Shadow) {
    let steps = (s.blur / 1.5).clamp(3.0, 20.0) as usize;
    let base = r;
    let per = s.alpha / steps as f32;
    for i in 0..steps {
        // Outer layers spread further and stay faint: the sum falls off smoothly.
        let f = (i as f32 + 0.5) / steps as f32;
        let grow = s.blur * f * 0.5 - s.blur * 0.1;
        let rr = Rect::new(
            base.x - grow,
            base.y - grow + s.y,
            base.w + 2.0 * grow,
            base.h + 2.0 * grow,
        );
        let a = (per * (1.0 - f).powf(0.6) * 2.0 * 255.0).clamp(0.0, 255.0) as u8;
        fill_rect(
            pix,
            rr,
            radius + grow.max(0.0),
            Color::rgb(0, 0, 0).with_alpha(a),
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
        pix.stroke_path(&path, &paint(color), &stroke, tf(), None);
    }
}

pub fn fill_circle(pix: &mut PixmapMut, cx: f32, cy: f32, radius: f32, color: Color) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
        pix.fill_path(&path, &paint(color), FillRule::Winding, tf(), None);
    }
}

pub fn stroke_circle(pix: &mut PixmapMut, cx: f32, cy: f32, radius: f32, width: f32, color: Color) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, radius) {
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pix.stroke_path(&path, &paint(color), &stroke, tf(), None);
    }
}

/// An arc of a circle from `from` to `to` degrees (0 = right, clockwise).
#[allow(clippy::too_many_arguments)]
pub fn stroke_arc(
    pix: &mut PixmapMut,
    cx: f32,
    cy: f32,
    radius: f32,
    from: f32,
    to: f32,
    width: f32,
    color: Color,
) {
    let n = (((to - from).abs() / 6.0).ceil() as usize).max(2);
    let pts: Vec<(f32, f32)> = (0..=n)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / n as f32).to_radians();
            (cx + radius * a.cos(), cy + radius * a.sin())
        })
        .collect();
    stroke_polyline(pix, &pts, width, color);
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
        pix.stroke_path(&path, &paint(color), &stroke, tf(), None);
    }
}

/// The Ferrite mark: a pointy-top hexagon with "Fe" (iron) cut out of it.
/// `size` is the hexagon's height; it is drawn centered at (cx, cy). The
/// same geometry is in docs/brand/ferrite-logo.svg and the terminal logo.
pub fn draw_logo(pix: &mut PixmapMut, cx: f32, cy: f32, size: f32, body: Color, mark: Color) {
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_3};
    let r = size / 2.0;
    let fill = |pix: &mut PixmapMut, pb: PathBuilder, color: Color, rule: FillRule| {
        if let Some(path) = pb.finish() {
            pix.fill_path(&path, &paint(color), rule, tf(), None);
        }
    };
    let mut pb = PathBuilder::new();
    for i in 0..6 {
        let a = FRAC_PI_3 * i as f32 - FRAC_PI_2;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    fill(pix, pb, body, FillRule::Winding);

    // Grid: u is 1/13 of the hexagon's height, origin at its centre.
    let u = size / 13.0;
    let p = |x: f32, y: f32| (cx + x * u, cy + y * u);
    // F
    for (x, y, w, h) in [
        (-4.0, -3.0, 1.25, 6.0),
        (-4.0, -3.0, 3.3, 1.2),
        (-4.0, -0.35, 2.7, 1.1),
    ] {
        let (x, y) = p(x, y);
        fill_rect(pix, Rect::new(x, y, w * u, h * u), u * 0.15, mark);
    }
    // e: a ring (centre ex, ey; centreline radius er; stroke es) with the
    // lower right opened up to `end`, and its bar.
    let (ex, ey, er, es, end) = (1.85f32, 0.9f32, 1.5f32, 1.1f32, 42f32.to_radians());
    let (ecx, ecy) = p(ex, ey);
    let mut pb = PathBuilder::new();
    pb.push_circle(ecx, ecy, (er + es / 2.0) * u);
    pb.push_circle(ecx, ecy, (er - es / 2.0) * u);
    fill(pix, pb, mark, FillRule::EvenOdd);
    let mut pb = PathBuilder::new();
    let ro = (er + es) * u;
    pb.move_to(ecx, ecy);
    for i in 0..=8 {
        let a = end * i as f32 / 8.0;
        pb.line_to(ecx + ro * a.cos(), ecy + ro * a.sin());
    }
    pb.close();
    fill(pix, pb, body, FillRule::Winding);
    // The bar, its right end following the ring's outer edge.
    let outer = er + es / 2.0;
    let half = es / 2.0;
    let mut pb = PathBuilder::new();
    let (x0, y0) = p(ex - er, ey - half);
    pb.move_to(x0, y0);
    let a0 = (-half / outer).asin();
    for i in 0..=8 {
        let a = a0 + (-2.0 * a0) * i as f32 / 8.0;
        pb.line_to(ecx + outer * u * a.cos(), ecy + outer * u * a.sin());
    }
    let (x1, y1) = p(ex - er, ey + half);
    pb.line_to(x1, y1);
    pb.close();
    fill(pix, pb, mark, FillRule::Winding);
}

/// Draw `img` scaled into `r`.
/// Draw `img` stretched into `dst` (its size after turning), turned
/// `turns` quarter turns clockwise, only where it overlaps `clip`. Sharp
/// pixels when enlarged a lot, smooth otherwise.
pub fn draw_image_in(
    pix: &mut PixmapMut,
    img: &crate::icons::Image,
    dst: Rect,
    turns: u8,
    clip: Rect,
) {
    let Some(src) = tiny_skia::PixmapRef::from_bytes(&img.data, img.width, img.height) else {
        return;
    };
    let (lw, lh) = logical_size(pix);
    let x0 = dst.x.max(clip.x).max(0.0);
    let y0 = dst.y.max(clip.y).max(0.0);
    let x1 = dst.right().min(clip.right()).min(lw);
    let y1 = dst.bottom().min(clip.bottom()).min(lh);
    let Some(vis) = tiny_skia::Rect::from_ltrb(x0, y0, x1, y1) else {
        return;
    };
    let (iw, ih) = (img.width as f32, img.height as f32);
    let (s, t) = match turns % 4 {
        0 => {
            let (sx, sy) = (dst.w / iw, dst.h / ih);
            (sx, Transform::from_row(sx, 0.0, 0.0, sy, dst.x, dst.y))
        }
        1 => {
            let s = dst.h / iw;
            (s, Transform::from_row(0.0, s, -s, 0.0, dst.right(), dst.y))
        }
        2 => {
            let s = dst.w / iw;
            (
                s,
                Transform::from_row(-s, 0.0, 0.0, -s, dst.right(), dst.bottom()),
            )
        }
        _ => {
            let s = dst.w / ih;
            (s, Transform::from_row(0.0, -s, s, 0.0, dst.x, dst.bottom()))
        }
    };
    let k = scale();
    let s = s * k;
    let t = t.post_scale(k, k);
    let quality = if s >= 2.0 || (s - 1.0).abs() < 0.01 {
        tiny_skia::FilterQuality::Nearest
    } else {
        tiny_skia::FilterQuality::Bilinear
    };
    let paint = tiny_skia::Paint {
        shader: tiny_skia::Pattern::new(src, tiny_skia::SpreadMode::Pad, quality, 1.0, t),
        ..Default::default()
    };
    let Some(vis) = tiny_skia::Rect::from_ltrb(
        vis.left() * k,
        vis.top() * k,
        vis.right() * k,
        vis.bottom() * k,
    ) else {
        return;
    };
    pix.fill_rect(vis, &paint, Transform::identity(), None);
}

pub fn draw_image(pix: &mut PixmapMut, img: &crate::icons::Image, r: Rect) {
    let Some(src) = tiny_skia::PixmapRef::from_bytes(&img.data, img.width, img.height) else {
        return;
    };
    let k = scale();
    let sx = r.w / img.width as f32 * k;
    let sy = r.h / img.height as f32 * k;
    let r = Rect::new(r.x * k, r.y * k, r.w * k, r.h * k);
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
