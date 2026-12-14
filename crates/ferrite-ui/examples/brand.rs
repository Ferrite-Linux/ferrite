//! Renders the boot splash's pictures (plymouth two-step theme) from the
//! same drawing code as the desktop's logo:
//!   cargo run -p ferrite-ui --example brand -- DIR
//! writes DIR/watermark.png (the Fe hexagon) and DIR/throbber-NNNN.png
//! (three dots pulsing in turn).

use ferrite_ui::Color;
use ferrite_ui::canvas;

/// The splash background; the logo's cut-outs are drawn in it.
const BG: u32 = 0x141110;
const FRAMES: usize = 36;

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let dir = std::path::Path::new(&dir);

    let side = 160u32;
    let mut pix = tiny_skia::Pixmap::new(side, side).unwrap();
    let c = side as f32 / 2.0;
    canvas::draw_logo(
        &mut pix.as_mut(),
        c,
        c,
        128.0,
        Color::hex(0xe0662a),
        Color::hex(BG),
    );
    pix.save_png(dir.join("watermark.png")).unwrap();

    // Each dot brightens in turn, a third of a cycle after the previous one.
    let (w, h) = (72u32, 16u32);
    for f in 0..FRAMES {
        let mut p = tiny_skia::Pixmap::new(w, h).unwrap();
        for i in 0..3 {
            let phase = f as f32 / FRAMES as f32 * std::f32::consts::TAU - i as f32 * 2.1;
            let o = (phase.sin() + 1.0) / 2.0;
            let col = Color {
                a: ((0.2 + 0.8 * o) * 255.0) as u8,
                ..Color::hex(0xf4efec)
            };
            canvas::fill_circle(&mut p.as_mut(), 12.0 + i as f32 * 24.0, 8.0, 5.0, col);
        }
        p.save_png(dir.join(format!("throbber-{:04}.png", f + 1)))
            .unwrap();
    }
}
