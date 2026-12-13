//! Ferrite's line icons. All are drawn on a 24-unit grid with round caps and
//! one stroke weight, so they look like one family at any size.

use tiny_skia::PixmapMut;

use crate::canvas::{self, Rect};
use crate::theme::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Palette,
    Display,
    Keyboard,
    Wifi,
    Bell,
    Clock,
    Info,
    Power,
    Lock,
    LogOut,
    Restart,
    Gear,
    Search,
    Close,
    Minimize,
    Maximize,
    Restore,
    ChevronRight,
    ChevronDown,
    ChevronLeft,
    Check,
    Refresh,
    User,
    Disk,
    Ethernet,
    Apps,
    Warning,
}

/// Draw `g` filling the square `r` in `color`.
pub fn draw(pix: &mut PixmapMut, g: Glyph, r: Rect, color: Color) {
    let s = r.w.min(r.h) / 24.0;
    let (ox, oy) = (r.x + (r.w - 24.0 * s) / 2.0, r.y + (r.h - 24.0 * s) / 2.0);
    let p = |x: f32, y: f32| (ox + x * s, oy + y * s);
    let w = (1.75 * s).max(1.3);
    let line = |pix: &mut PixmapMut, pts: &[(f32, f32)]| {
        let pts: Vec<(f32, f32)> = pts.iter().map(|&(x, y)| p(x, y)).collect();
        canvas::stroke_polyline(pix, &pts, w, color);
    };
    let rect = |pix: &mut PixmapMut, x: f32, y: f32, rw: f32, rh: f32, rad: f32| {
        let (x, y) = p(x, y);
        canvas::stroke_rect(pix, Rect::new(x, y, rw * s, rh * s), rad * s, w, color);
    };
    let circle = |pix: &mut PixmapMut, x: f32, y: f32, rad: f32| {
        let (x, y) = p(x, y);
        canvas::stroke_circle(pix, x, y, rad * s, w, color);
    };
    let dot = |pix: &mut PixmapMut, x: f32, y: f32, rad: f32| {
        let (x, y) = p(x, y);
        canvas::fill_circle(pix, x, y, rad * s, color);
    };
    let arc = |pix: &mut PixmapMut, x: f32, y: f32, rad: f32, a: f32, b: f32| {
        let (x, y) = p(x, y);
        canvas::stroke_arc(pix, x, y, rad * s, a, b, w, color);
    };
    match g {
        Glyph::Palette => {
            arc(pix, 12.0, 12.0, 9.0, 60.0, 360.0 + 20.0);
            line(
                pix,
                &[(16.2, 20.0), (15.0, 17.5), (16.5, 15.5), (20.4, 15.1)],
            );
            dot(pix, 7.5, 11.0, 1.3);
            dot(pix, 10.5, 7.2, 1.3);
            dot(pix, 15.0, 7.5, 1.3);
        }
        Glyph::Display => {
            rect(pix, 3.0, 4.0, 18.0, 12.5, 2.0);
            line(pix, &[(12.0, 16.5), (12.0, 20.0)]);
            line(pix, &[(8.0, 20.0), (16.0, 20.0)]);
        }
        Glyph::Keyboard => {
            rect(pix, 2.5, 6.0, 19.0, 12.0, 2.5);
            for x in [7.0, 10.5, 14.0, 17.5] {
                dot(pix, x, 10.0, 0.9);
            }
            line(pix, &[(8.0, 14.0), (16.0, 14.0)]);
        }
        Glyph::Wifi => {
            arc(pix, 12.0, 19.0, 14.0, 225.0, 315.0);
            arc(pix, 12.0, 19.0, 9.5, 225.0, 315.0);
            arc(pix, 12.0, 19.0, 5.0, 225.0, 315.0);
            dot(pix, 12.0, 19.0, 1.3);
        }
        Glyph::Bell => {
            line(
                pix,
                &[
                    (6.0, 16.5),
                    (6.0, 10.5),
                    (7.0, 7.3),
                    (9.3, 5.2),
                    (12.0, 4.5),
                    (14.7, 5.2),
                    (17.0, 7.3),
                    (18.0, 10.5),
                    (18.0, 16.5),
                ],
            );
            line(pix, &[(4.5, 16.5), (19.5, 16.5)]);
            line(pix, &[(10.0, 19.8), (14.0, 19.8)]);
        }
        Glyph::Clock => {
            circle(pix, 12.0, 12.0, 9.0);
            line(pix, &[(12.0, 7.0), (12.0, 12.0), (15.5, 14.0)]);
        }
        Glyph::Info => {
            circle(pix, 12.0, 12.0, 9.0);
            line(pix, &[(12.0, 11.0), (12.0, 16.5)]);
            dot(pix, 12.0, 7.8, 1.2);
        }
        Glyph::Power => {
            arc(pix, 12.0, 12.8, 8.0, -50.0, 230.0);
            line(pix, &[(12.0, 3.5), (12.0, 11.0)]);
        }
        Glyph::Lock => {
            rect(pix, 5.0, 10.5, 14.0, 10.0, 2.5);
            line(pix, &[(8.0, 10.5), (8.0, 7.5)]);
            arc(pix, 12.0, 7.5, 4.0, 180.0, 360.0);
            line(pix, &[(16.0, 7.5), (16.0, 10.5)]);
            dot(pix, 12.0, 15.5, 1.3);
        }
        Glyph::LogOut => {
            line(
                pix,
                &[
                    (10.0, 4.0),
                    (5.5, 4.0),
                    (4.0, 5.5),
                    (4.0, 18.5),
                    (5.5, 20.0),
                    (10.0, 20.0),
                ],
            );
            line(pix, &[(10.0, 12.0), (20.0, 12.0)]);
            line(pix, &[(16.5, 8.5), (20.0, 12.0), (16.5, 15.5)]);
        }
        Glyph::Restart => {
            arc(pix, 12.0, 12.0, 8.0, -70.0, 220.0);
            line(pix, &[(14.0, 2.8), (15.0, 4.6), (13.0, 6.4)]);
        }
        Glyph::Gear => {
            circle(pix, 12.0, 12.0, 3.0);
            // Eight teeth around a ring.
            arc(pix, 12.0, 12.0, 7.0, 0.0, 360.0);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                line(
                    pix,
                    &[
                        (12.0 + 7.0 * a.cos(), 12.0 + 7.0 * a.sin()),
                        (12.0 + 9.5 * a.cos(), 12.0 + 9.5 * a.sin()),
                    ],
                );
            }
        }
        Glyph::Search => {
            circle(pix, 10.5, 10.5, 6.5);
            line(pix, &[(15.5, 15.5), (20.0, 20.0)]);
        }
        Glyph::Close => {
            line(pix, &[(6.0, 6.0), (18.0, 18.0)]);
            line(pix, &[(18.0, 6.0), (6.0, 18.0)]);
        }
        Glyph::Minimize => line(pix, &[(6.0, 12.0), (18.0, 12.0)]),
        Glyph::Maximize => rect(pix, 6.0, 6.0, 12.0, 12.0, 2.0),
        Glyph::Restore => {
            rect(pix, 5.0, 8.0, 11.0, 11.0, 2.0);
            line(pix, &[(8.5, 5.0), (17.0, 5.0), (19.0, 7.0), (19.0, 15.5)]);
        }
        Glyph::ChevronRight => line(pix, &[(9.5, 6.0), (15.5, 12.0), (9.5, 18.0)]),
        Glyph::ChevronLeft => line(pix, &[(14.5, 6.0), (8.5, 12.0), (14.5, 18.0)]),
        Glyph::ChevronDown => line(pix, &[(6.0, 9.5), (12.0, 15.5), (18.0, 9.5)]),
        Glyph::Check => line(pix, &[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)]),
        Glyph::Refresh => {
            arc(pix, 12.0, 12.0, 7.5, -40.0, 250.0);
            line(pix, &[(19.5, 4.0), (18.2, 7.4), (14.8, 6.6)]);
        }
        Glyph::User => {
            circle(pix, 12.0, 8.0, 4.0);
            arc(pix, 12.0, 21.0, 7.5, 200.0, 340.0);
        }
        Glyph::Disk => {
            rect(pix, 3.0, 6.0, 18.0, 12.0, 2.5);
            line(pix, &[(3.0, 13.0), (21.0, 13.0)]);
            dot(pix, 17.0, 15.6, 1.1);
        }
        Glyph::Ethernet => {
            rect(pix, 5.0, 5.0, 14.0, 11.0, 2.0);
            line(pix, &[(9.0, 16.0), (9.0, 19.5), (15.0, 19.5), (15.0, 16.0)]);
            line(pix, &[(9.0, 9.0), (9.0, 11.0)]);
            line(pix, &[(12.0, 9.0), (12.0, 11.0)]);
            line(pix, &[(15.0, 9.0), (15.0, 11.0)]);
        }
        Glyph::Apps => {
            for (x, y) in [(4.0, 4.0), (13.5, 4.0), (4.0, 13.5), (13.5, 13.5)] {
                rect(pix, x, y, 6.5, 6.5, 1.8);
            }
        }
        Glyph::Warning => {
            line(pix, &[(12.0, 3.5), (21.0, 19.5), (3.0, 19.5), (12.0, 3.5)]);
            line(pix, &[(12.0, 9.5), (12.0, 13.5)]);
            dot(pix, 12.0, 16.5, 1.1);
        }
    }
}
