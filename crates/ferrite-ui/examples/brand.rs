//! Renders the boot splash's pictures from the same drawing code as the
//! desktop's logo:
//!   cargo run -p ferrite-ui --example brand -- DIR
//! writes DIR/logo.png (the Fe hexagon) and DIR/dot.png.

use ferrite_ui::Color;
use ferrite_ui::canvas;

/// The splash background; the logo's cut-outs are drawn in it.
const BG: u32 = 0x141110;

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let dir = std::path::Path::new(&dir);
    let size = 128.0;
    let side = 160u32;
    let mut pix = tiny_skia::Pixmap::new(side, side).unwrap();
    let c = side as f32 / 2.0;
    canvas::draw_logo(
        &mut pix.as_mut(),
        c,
        c,
        size,
        Color::hex(0xe0662a),
        Color::hex(BG),
    );
    pix.save_png(dir.join("logo.png")).unwrap();
    let mut dot = tiny_skia::Pixmap::new(12, 12).unwrap();
    canvas::fill_circle(&mut dot.as_mut(), 6.0, 6.0, 5.0, Color::hex(0xf4efec));
    dot.save_png(dir.join("dot.png")).unwrap();
}
