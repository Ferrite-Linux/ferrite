//! The pointers: the accent colour with a white outline and a soft shadow, so
//! they read on any wallpaper or window. The arrow, and the shapes that hint
//! at what the pointer does where it is (text, resizing, links…).

pub use cursor_icon::CursorIcon;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke,
    Transform,
};

use crate::icons::Image;
use crate::theme::Color;

/// How much the arrow's corners are rounded (half the rounding stroke).
const ROUND: f32 = 1.6;
/// White outline width outside the fill.
const OUTLINE: f32 = 1.7;
/// How far the shadow reaches past the outline, and how far down it sits.
const SHADOW: f32 = 3.0;
const DROP: f32 = 1.2;

pub struct Cursor {
    pub image: Image,
    /// The point it points with, in the image, in pixels.
    pub hotspot: (i32, i32),
}

/// Part of a shape, in 1x units around the hotspot.
struct Part {
    path: Path,
    /// Stroke width. Filled parts are stroked too, to round their corners.
    width: f32,
    fill: bool,
}

#[derive(Default)]
struct Shape {
    parts: Vec<Part>,
    /// Thin white lines on top (between the fingers of a hand).
    creases: Vec<Path>,
    /// Where the visible tip is: rounding pulls it in a little.
    tip: f32,
}

fn poly(points: &[(f32, f32)], close: bool) -> Path {
    let mut pb = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if close {
        pb.close();
    }
    pb.finish().expect("cursor path")
}

impl Shape {
    fn line(mut self, width: f32, points: &[(f32, f32)]) -> Self {
        self.parts.push(Part {
            path: poly(points, false),
            width,
            fill: false,
        });
        self
    }

    fn solid(mut self, width: f32, points: &[(f32, f32)]) -> Self {
        self.parts.push(Part {
            path: poly(points, true),
            width,
            fill: true,
        });
        self
    }

    fn ring(mut self, width: f32, x: f32, y: f32, r: f32) -> Self {
        self.parts.push(Part {
            path: PathBuilder::from_circle(x, y, r).expect("cursor ring"),
            width,
            fill: false,
        });
        self
    }

    fn crease(mut self, from: (f32, f32), to: (f32, f32)) -> Self {
        self.creases.push(poly(&[from, to], false));
        self
    }

    fn arrow() -> Self {
        // Tip, right wing, inner notch, bottom wing.
        let mut s = Self::default().solid(
            2.0 * ROUND,
            &[(0.0, 0.0), (17.0, 9.5), (8.2, 11.6), (3.2, 18.5)],
        );
        s.tip = -0.6;
        s
    }

    /// An arrow with a head at each end, through the hotspot.
    fn double_arrow(self, degrees: f32, half: f32, head: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let at = |x: f32, y: f32| (x * cos - y * sin, x * sin + y * cos);
        let back = half - head;
        self.line(2.2, &[at(-half, 0.0), at(half, 0.0)])
            .line(2.2, &[at(-back, -head), at(-half, 0.0), at(-back, head)])
            .line(2.2, &[at(back, -head), at(half, 0.0), at(back, head)])
    }

    /// A hand whose four fingers reach up to `tops`, and its palm.
    fn hand(tops: [f32; 4]) -> Self {
        const X: [f32; 4] = [-5.1, -1.7, 1.7, 5.1];
        let mut s = Self::default()
            .solid(3.0, &[(-5.3, 3.0), (5.3, 3.0), (4.6, 9.0), (-3.4, 9.0)])
            .line(3.4, &[(-4.6, 6.5), (-8.6, 2.6)]);
        for (x, top) in X.into_iter().zip(tops) {
            s = s.line(3.4, &[(x, top), (x, 4.0)]);
        }
        for i in 0..3 {
            let x = (X[i] + X[i + 1]) / 2.0;
            s = s.crease((x, tops[i].max(tops[i + 1])), (x, 3.0));
        }
        s
    }

    fn of(icon: CursorIcon) -> Self {
        use CursorIcon as I;
        let s = Self::default();
        match icon {
            I::Text => s
                .line(1.8, &[(0.0, -7.5), (0.0, 7.5)])
                .line(1.8, &[(-3.2, -9.0), (0.0, -7.8), (3.2, -9.0)])
                .line(1.8, &[(-3.2, 9.0), (0.0, 7.8), (3.2, 9.0)]),
            I::VerticalText => s
                .line(1.8, &[(-7.5, 0.0), (7.5, 0.0)])
                .line(1.8, &[(-9.0, -3.2), (-7.8, 0.0), (-9.0, 3.2)])
                .line(1.8, &[(9.0, -3.2), (7.8, 0.0), (9.0, 3.2)]),
            I::EResize | I::WResize | I::EwResize | I::ColResize => s.double_arrow(0.0, 8.8, 3.9),
            I::NResize | I::SResize | I::NsResize | I::RowResize => s.double_arrow(90.0, 8.8, 3.9),
            I::NwResize | I::SeResize | I::NwseResize => s.double_arrow(45.0, 8.8, 3.9),
            I::NeResize | I::SwResize | I::NeswResize => s.double_arrow(-45.0, 8.8, 3.9),
            I::Move | I::AllScroll | I::AllResize => {
                s.double_arrow(0.0, 11.0, 2.8).double_arrow(90.0, 11.0, 2.8)
            }
            I::Pointer => {
                // The index finger points: the hotspot is its tip.
                let mut s = Self::hand([-8.0, -0.6, 0.2, 1.4]);
                let shift = Transform::from_translate(5.1, 9.2);
                for p in &mut s.parts {
                    p.path = p.path.clone().transform(shift).expect("cursor path");
                }
                for c in &mut s.creases {
                    *c = c.clone().transform(shift).expect("cursor path");
                }
                s
            }
            I::Grab => Self::hand([-5.6, -7.6, -7.0, -4.6]),
            I::Grabbing => Self::hand([-0.4, -1.4, -1.0, 0.2]),
            I::Crosshair | I::Cell => s
                .line(1.6, &[(-8.0, 0.0), (8.0, 0.0)])
                .line(1.6, &[(0.0, -8.0), (0.0, 8.0)]),
            I::NotAllowed | I::NoDrop => s
                .ring(2.4, 0.0, 0.0, 7.2)
                .line(2.4, &[(-5.0, -5.0), (5.0, 5.0)]),
            // An hourglass.
            I::Wait => s
                .line(2.0, &[(-5.5, -8.5), (5.5, -8.5)])
                .line(2.0, &[(-5.5, 8.5), (5.5, 8.5)])
                .solid(1.6, &[(-4.0, -8.0), (4.0, -8.0), (0.0, 0.0)])
                .solid(1.6, &[(-4.0, 8.0), (4.0, 8.0), (0.0, 0.0)]),
            I::Progress => Self::arrow()
                .line(1.4, &[(13.0, 14.0), (20.0, 14.0)])
                .line(1.4, &[(13.0, 23.0), (20.0, 23.0)])
                .solid(1.0, &[(14.0, 14.3), (19.0, 14.3), (16.5, 18.5)])
                .solid(1.0, &[(14.0, 22.7), (19.0, 22.7), (16.5, 18.5)]),
            I::Copy => Self::arrow()
                .line(2.0, &[(13.0, 18.0), (20.0, 18.0)])
                .line(2.0, &[(16.5, 14.5), (16.5, 21.5)]),
            I::Help => Self::arrow()
                .line(
                    2.0,
                    &[
                        (13.6, 14.6),
                        (14.6, 13.2),
                        (17.2, 13.0),
                        (18.8, 14.6),
                        (18.2, 16.6),
                        (16.2, 17.8),
                        (16.2, 19.0),
                    ],
                )
                .line(2.2, &[(16.2, 22.4), (16.2, 22.5)]),
            I::ZoomIn | I::ZoomOut => {
                let s = s
                    .ring(2.2, 0.0, 0.0, 6.4)
                    .line(3.0, &[(5.2, 5.2), (9.6, 9.6)])
                    .line(1.6, &[(-2.8, 0.0), (2.8, 0.0)]);
                if icon == I::ZoomIn {
                    s.line(1.6, &[(0.0, -2.8), (0.0, 2.8)])
                } else {
                    s
                }
            }
            _ => Self::arrow(),
        }
    }

    fn bounds(&self) -> Rect {
        self.parts
            .iter()
            .filter_map(|p| p.path.bounds().outset(p.width / 2.0, p.width / 2.0))
            .reduce(|a, b| a.join(&b).unwrap_or(a))
            .expect("a shape has parts")
    }

    /// Draw every part, `grow` wider all round.
    fn paint(&self, pix: &mut Pixmap, color: Color, grow: f32, at: Transform) {
        let paint = paint(color);
        for p in &self.parts {
            if p.fill {
                pix.fill_path(&p.path, &paint, FillRule::Winding, at, None);
            }
            pix.stroke_path(&p.path, &paint, &stroke(p.width + 2.0 * grow), at, None);
        }
    }
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Default::default()
    }
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(c.skia());
    p.anti_alias = true;
    p
}

/// The pointer `icon` in `fill` at `scale` (1 for normal screens, 2 for
/// HiDPI). Icons without a shape of their own are the arrow.
pub fn draw(icon: CursorIcon, fill: Color, scale: f32) -> Cursor {
    let shape = Shape::of(icon);
    let b = shape.bounds();
    let pad = OUTLINE + SHADOW + DROP;
    // Where the hotspot is in the image: on a whole pixel, so it's exact.
    let (ox, oy) = (
        ((pad - b.left()) * scale).ceil(),
        ((pad - b.top()) * scale).ceil(),
    );
    // Even sizes: the compositor shows the image at half of them.
    let even = |v: f32| (v.ceil() as u32 + 1).next_multiple_of(2);
    let (w, h) = (
        even(ox + (b.right() + pad) * scale),
        even(oy + (b.bottom() + pad) * scale),
    );
    let mut pix = Pixmap::new(w, h).expect("cursor size");
    let at = Transform::from_scale(scale, scale).post_translate(ox, oy);

    // Soft shadow: the outlined shape, a little lower, in widening layers.
    // Each is drawn whole before it's faded, so overlapping parts don't show.
    for (grow, alpha) in [(SHADOW, 12u8), (1.9, 22), (0.9, 36)] {
        let mut layer = Pixmap::new(w, h).expect("cursor size");
        shape.paint(
            &mut layer,
            Color::rgb(0, 0, 0),
            OUTLINE + grow,
            at.post_translate(0.0, DROP * scale),
        );
        let faded = PixmapPaint {
            opacity: alpha as f32 / 255.0,
            ..Default::default()
        };
        pix.draw_pixmap(0, 0, layer.as_ref(), &faded, Transform::identity(), None);
    }
    let white = Color::hex(0xffffff);
    shape.paint(&mut pix, white, OUTLINE, at);
    shape.paint(&mut pix, fill, 0.0, at);
    for c in &shape.creases {
        pix.stroke_path(c, &paint(white), &stroke(0.8), at, None);
    }

    let tip = shape.tip * scale;
    Cursor {
        image: Image {
            width: w,
            height: h,
            data: pix.take(),
        },
        hotspot: ((ox + tip).round() as i32, (oy + tip).round() as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every shape is drawn inside its image and is there at its hotspot.
    #[test]
    fn shapes_fit_and_point() {
        use CursorIcon as I;
        for icon in [
            I::Default,
            I::Text,
            I::Pointer,
            I::EwResize,
            I::NsResize,
            I::NwseResize,
            I::NeswResize,
            I::Grab,
            I::Grabbing,
            I::Move,
            I::Crosshair,
            I::NotAllowed,
            I::Wait,
            I::Progress,
            I::Copy,
            I::Help,
            I::ZoomIn,
        ] {
            for scale in [0.8, 1.6, 4.8] {
                let c = draw(icon, Color::hex(0xdf6a2b), scale);
                let (w, h) = (c.image.width as i32, c.image.height as i32);
                let alpha = |x: i32, y: i32| c.image.data[((y * w + x) * 4 + 3) as usize];
                assert!((0..w).contains(&c.hotspot.0) && (0..h).contains(&c.hotspot.1));
                assert!(alpha(c.hotspot.0, c.hotspot.1) > 200, "{icon:?} at {scale}");
                for x in 0..w {
                    assert!(alpha(x, 0) < 40 && alpha(x, h - 1) < 40, "{icon:?} cut off");
                }
                for y in 0..h {
                    assert!(alpha(0, y) < 40 && alpha(w - 1, y) < 40, "{icon:?} cut off");
                }
            }
        }
    }
}
