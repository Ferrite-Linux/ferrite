//! Writes the pointer in each accent, at 1x and 2x, over light and dark
//! backgrounds: `cargo run -p ferrite-ui --example cursor_preview OUT.png`.
use tiny_skia::{Pixmap, PixmapPaint, Transform};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "cursor.png".into());
    let accents = [
        0xdf6a2b, 0xd6a02d, 0x5c9e4c, 0x2f9c94, 0x3b82c4, 0x8a63d2, 0xc9507a,
    ];
    let bgs = [0x161312u32, 0x2a2522, 0xe9e4e0, 0x6b4a36];
    let cell = 72;
    let mut pix = Pixmap::new(cell * accents.len() as u32, cell * bgs.len() as u32).unwrap();
    for (row, bg) in bgs.iter().enumerate() {
        for (col, a) in accents.iter().enumerate() {
            let r = tiny_skia::Rect::from_xywh(
                (col as u32 * cell) as f32,
                (row as u32 * cell) as f32,
                cell as f32,
                cell as f32,
            )
            .unwrap();
            let mut p = tiny_skia::Paint::default();
            p.set_color_rgba8((bg >> 16) as u8, (bg >> 8) as u8, *bg as u8, 255);
            pix.fill_rect(r, &p, Transform::identity(), None);
            let c = ferrite_ui::cursor::arrow(ferrite_ui::Color::hex(*a), 2.0);
            let img = tiny_skia::Pixmap::from_vec(
                c.image.data,
                tiny_skia::IntSize::from_wh(c.image.width, c.image.height).unwrap(),
            )
            .unwrap();
            pix.draw_pixmap(
                (col as u32 * cell + 12) as i32,
                (row as u32 * cell + 12) as i32,
                img.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }
    pix.save_png(out).unwrap();
}
