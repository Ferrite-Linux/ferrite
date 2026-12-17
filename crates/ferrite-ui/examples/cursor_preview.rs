//! Writes the arrow in each accent, then every other pointer shape, over light
//! and dark backgrounds: `cargo run -p ferrite-ui --example cursor_preview OUT.png`.
use ferrite_ui::{Color, CursorIcon as I, cursor};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "cursor.png".into());
    let accents = [
        0xdf6a2b, 0xd6a02d, 0x5c9e4c, 0x2f9c94, 0x3b82c4, 0x8a63d2, 0xc9507a,
    ];
    let shapes = [
        I::Text,
        I::Pointer,
        I::EwResize,
        I::NsResize,
        I::NwseResize,
        I::NeswResize,
        I::Move,
        I::Grab,
        I::Grabbing,
        I::Crosshair,
        I::NotAllowed,
        I::Wait,
        I::Progress,
        I::Copy,
        I::Help,
        I::ZoomIn,
        I::ZoomOut,
    ];
    let cells: Vec<(I, u32)> = accents
        .iter()
        .map(|a| (I::Default, *a))
        .chain(shapes.iter().map(|s| (*s, accents[0])))
        .collect();
    let bgs = [0x161312u32, 0xe9e4e0, 0x6b4a36];
    let cell = 88;
    let cols = 8;
    let rows = cells.len().div_ceil(cols);
    let mut pix = Pixmap::new(cell * cols as u32, cell * (rows * bgs.len()) as u32).expect("size");
    for (b, bg) in bgs.iter().enumerate() {
        for (i, (icon, accent)) in cells.iter().enumerate() {
            let x = (i % cols) as f32 * cell as f32;
            let y = (b * rows + i / cols) as f32 * cell as f32;
            let r = tiny_skia::Rect::from_xywh(x, y, cell as f32, cell as f32).expect("cell");
            let mut p = tiny_skia::Paint::default();
            p.set_color_rgba8((bg >> 16) as u8, (bg >> 8) as u8, *bg as u8, 255);
            pix.fill_rect(r, &p, Transform::identity(), None);
            let c = cursor::draw(*icon, Color::hex(*accent), 2.0);
            let (w, h) = (c.image.width, c.image.height);
            let size = tiny_skia::IntSize::from_wh(w, h).expect("size");
            let img = Pixmap::from_vec(c.image.data, size).expect("image");
            pix.draw_pixmap(
                x as i32 + (cell as i32 - w as i32) / 2,
                y as i32 + (cell as i32 - h as i32) / 2,
                img.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }
    pix.save_png(out).expect("write");
}
