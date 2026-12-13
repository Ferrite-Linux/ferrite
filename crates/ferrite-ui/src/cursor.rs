//! The pointer: a rounded arrowhead filled with the accent colour, a white
//! outline and a soft shadow, so it reads on any wallpaper or window.

use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

use crate::icons::Image;
use crate::theme::Color;

/// Arrowhead in 1x units, tip at (0, 0): tip, right wing, inner notch,
/// bottom wing.
const SHAPE: [(f32, f32); 4] = [(0.0, 0.0), (17.0, 9.5), (8.2, 11.6), (3.2, 18.5)];
/// How much the corners are rounded (half the rounding stroke).
const ROUND: f32 = 1.6;
/// White outline width outside the rounded fill.
const OUTLINE: f32 = 1.7;
/// Room around the shape for the outline and the shadow.
const PAD: f32 = 5.0;

pub struct Cursor {
    pub image: Image,
    /// Where the tip is in the image, in pixels.
    pub hotspot: (i32, i32),
}

/// The pointer in `fill` at `scale` (1 for normal screens, 2 for HiDPI).
pub fn arrow(fill: Color, scale: f32) -> Cursor {
    let size = ((18.5 + 2.0 * PAD) * scale).ceil() as u32 + 2;
    let mut pix = Pixmap::new(size, size).expect("cursor size");
    // The tip sits PAD in from the corner; the rounding pulls the visible tip
    // in a little, so the hotspot follows the visible tip.
    let origin = PAD * scale;
    let path = shape(origin, origin, scale);

    let stroke = |w: f32| Stroke {
        width: w * scale,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Default::default()
    };
    let paint = |c: Color| {
        let mut p = Paint::default();
        p.set_color(c.skia());
        p.anti_alias = true;
        p
    };

    // Soft shadow: the outlined shape, a little lower, in widening layers.
    for (grow, alpha) in [(3.0, 12u8), (1.9, 22), (0.9, 36)] {
        let shadow = shape(origin, origin + 1.2 * scale, scale);
        let c = Color::rgb(0, 0, 0).with_alpha(alpha);
        pix.fill_path(
            &shadow,
            &paint(c),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        pix.stroke_path(
            &shadow,
            &paint(c),
            &stroke(2.0 * (ROUND + OUTLINE + grow)),
            Transform::identity(),
            None,
        );
    }
    // White outline, then the rounded accent fill on top.
    let white = Color::hex(0xffffff);
    pix.fill_path(
        &path,
        &paint(white),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    pix.stroke_path(
        &path,
        &paint(white),
        &stroke(2.0 * (ROUND + OUTLINE)),
        Transform::identity(),
        None,
    );
    pix.fill_path(
        &path,
        &paint(fill),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    pix.stroke_path(
        &path,
        &paint(fill),
        &stroke(2.0 * ROUND),
        Transform::identity(),
        None,
    );

    let hot = (origin - 0.6 * scale).round() as i32;
    Cursor {
        image: Image {
            width: pix.width(),
            height: pix.height(),
            data: pix.take(),
        },
        hotspot: (hot, hot),
    }
}

fn shape(x: f32, y: f32, scale: f32) -> Path {
    let mut pb = PathBuilder::new();
    for (i, (px, py)) in SHAPE.iter().enumerate() {
        let (px, py) = (x + px * scale, y + py * scale);
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.close();
    pb.finish().expect("cursor path")
}
