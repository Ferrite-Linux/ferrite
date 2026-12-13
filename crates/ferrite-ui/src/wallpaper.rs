//! The built-in wallpapers: a dark gradient, two soft glows and a faint
//! Ferrite mark. The compositor draws them full size; Settings draws the same
//! thing as thumbnails.

use tiny_skia::{
    Color as SColor, FillRule, GradientStop, LinearGradient, Mask, Paint, Pixmap, Point,
    RadialGradient, Rect as SRect, SpreadMode, Transform,
};

use crate::canvas::{self, Rect};
use crate::icons::Image;
use crate::theme::Color;

/// Draw the wallpaper with these colours at `w`x`h`.
pub fn render(w: u32, h: u32, top: u32, bottom: u32, glow: u32) -> Pixmap {
    let mut pix = Pixmap::new(w.max(1), h.max(1)).expect("wallpaper size");
    let (fw, fh) = (w as f32, h as f32);
    let full = SRect::from_xywh(0.0, 0.0, fw, fh).unwrap();
    let rgba = |c: u32, a: f32| {
        SColor::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, (a * 255.0) as u8)
    };
    let glow2 = Color::hex(glow).mix(Color::hex(0), 0.4);
    let glow2 = (glow2.r as u32) << 16 | (glow2.g as u32) << 8 | glow2.b as u32;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.shader = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(fw * 0.3, fh),
        vec![
            GradientStop::new(0.0, rgba(top, 1.0)),
            GradientStop::new(1.0, rgba(bottom, 1.0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap();
    pix.fill_rect(full, &paint, Transform::identity(), None);
    for (x, y, r, c, a) in [
        (0.82, 1.05, 0.75, glow, 0.30),
        (0.10, -0.10, 0.55, glow2, 0.18),
    ] {
        if let Some(shader) = RadialGradient::new(
            Point::from_xy(fw * x, fh * y),
            0.0,
            Point::from_xy(fw * x, fh * y),
            fw * r,
            vec![
                GradientStop::new(0.0, rgba(c, a)),
                GradientStop::new(1.0, rgba(c, 0.0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = shader;
            pix.fill_rect(full, &paint, Transform::identity(), None);
        }
    }
    // The Ferrite mark, drawn opaque on its own layer and blended in faintly.
    let size = fh.min(fw) * 0.28;
    let side = (size * 1.4).ceil() as u32;
    if let Some(mut mark) = Pixmap::new(side.max(1), side.max(1)) {
        let c = side as f32 / 2.0;
        canvas::draw_logo(
            &mut mark.as_mut(),
            c,
            c,
            size,
            Color::hex(glow),
            Color::hex(bottom),
        );
        pix.draw_pixmap(
            (fw / 2.0 - c) as i32,
            (fh * 0.46 - c) as i32,
            mark.as_ref(),
            &tiny_skia::PixmapPaint {
                opacity: 0.08,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
    pix
}

/// A PNG file scaled to cover `w`x`h`.
pub fn render_file(w: u32, h: u32, path: &str) -> Option<Pixmap> {
    let img = Pixmap::load_png(path).ok()?;
    let mut pix = Pixmap::new(w.max(1), h.max(1))?;
    let scale = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let dx = (w as f32 - img.width() as f32 * scale) / 2.0;
    let dy = (h as f32 - img.height() as f32 * scale) / 2.0;
    pix.draw_pixmap(
        0,
        0,
        img.as_ref(),
        &tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bicubic,
            ..Default::default()
        },
        Transform::from_row(scale, 0.0, 0.0, scale, dx, dy),
        None,
    );
    Some(pix)
}

/// `pix` with its corners rounded off, as an [`Image`].
pub fn rounded(mut pix: Pixmap, radius: f32) -> Image {
    let (w, h) = (pix.width(), pix.height());
    if let Some(mut mask) = Mask::new(w, h)
        && let Some(path) = canvas::rounded_rect(Rect::new(0.0, 0.0, w as f32, h as f32), radius)
    {
        mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
        pix.apply_mask(&mask);
    }
    Image {
        width: w,
        height: h,
        data: pix.take(),
    }
}

/// A full-size, heavily blurred and darkened copy of `small` (a wallpaper
/// drawn tiny): the backdrop of the lock and login screens.
pub fn backdrop(small: &Pixmap, w: u32, h: u32) -> Image {
    let mut pix = Pixmap::new(w.max(1), h.max(1)).expect("backdrop size");
    pix.draw_pixmap(
        0,
        0,
        small.as_ref(),
        &tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bicubic,
            ..Default::default()
        },
        Transform::from_scale(
            w as f32 / small.width() as f32,
            h as f32 / small.height() as f32,
        ),
        None,
    );
    let mut dim = Paint::default();
    dim.set_color_rgba8(8, 6, 5, 150);
    pix.fill_rect(
        SRect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap(),
        &dim,
        Transform::identity(),
        None,
    );
    Image {
        width: pix.width(),
        height: pix.height(),
        data: pix.take(),
    }
}
