//! Renders the pictures of GRUB's theme from the desktop's own drawing code:
//!   cargo run -p ferrite-ui --example grub_theme -- system_files/usr/share/ferrite/grub
//! theme.txt beside them is written by hand. The fonts come from Inter:
//!   grub2-mkfont -s 18 -n "Ferrite" -r 0x20-0x17f,0x2010-0x2026,0x2190-0x2193 -o inter-18.pf2 Inter-Medium.ttf
//! (and -s 14 with Inter-Regular.ttf).

use ferrite_ui::canvas::{self, Rect};
use ferrite_ui::{Color, wallpaper};
use tiny_skia::Pixmap;

const ACCENT: u32 = 0xe0662a;

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let dir = std::path::Path::new(&dir);
    let save = |p: &Pixmap, name: &str| p.save_png(dir.join(name)).unwrap();

    // Small: it's blurred anyway, and GRUB takes long to read large ones.
    let (w, h) = (960, 540);
    let small = wallpaper::render_preset(w / 24, h / 24, &ferrite_config::WALLPAPERS[0]);
    let img = wallpaper::backdrop(&small, w, h);
    let mut bg = Pixmap::new(w, h).unwrap();
    bg.data_mut().copy_from_slice(&img.data);
    save(&bg, "background.png");

    let side = 144;
    let mut logo = Pixmap::new(side, side).unwrap();
    let c = side as f32 / 2.0;
    canvas::draw_logo(
        &mut logo.as_mut(),
        c,
        c,
        120.0,
        Color::hex(ACCENT),
        Color::hex(0x17110f),
    );
    save(&logo, "logo.png");

    // Rounded boxes GRUB stretches: corners, edges and the middle.
    nine(dir, "select", Color::hex(ACCENT), 10, 10.0);
    nine(dir, "item", Color::TRANSPARENT, 10, 10.0);
    nine(dir, "menu", Color::hex(0x0c0908).with_alpha(150), 16, 16.0);
    // GRUB makes the countdown as high as text: only its top edge shows.
    line(dir, "bar", Color::hex(0xffffff).with_alpha(36));
    line(dir, "fill", Color::hex(ACCENT));
}

/// A thin line at the top of a box of any height.
fn line(dir: &std::path::Path, name: &str, color: Color) {
    let save = |part: &str, w, h, color| {
        let mut pix = Pixmap::new(w, h).unwrap();
        let r = Rect::new(0.0, 0.0, w as f32, h as f32);
        canvas::fill_rect(&mut pix.as_mut(), r, 0.0, color);
        pix.save_png(dir.join(format!("{name}_{part}.png")))
            .unwrap();
    };
    save("n", 1, 4, color);
    save("c", 1, 1, Color::TRANSPARENT);
}

/// A rounded box cut into the nine pieces of GRUB's styled boxes.
fn nine(dir: &std::path::Path, name: &str, color: Color, corner: u32, radius: f32) {
    let side = corner * 2 + 1;
    let mut pix = Pixmap::new(side, side).unwrap();
    let r = Rect::new(0.0, 0.0, side as f32, side as f32);
    canvas::fill_rect(&mut pix.as_mut(), r, radius, color);
    let cut = [(0, corner), (corner, 1), (corner + 1, corner)];
    let names = [["nw", "n", "ne"], ["w", "c", "e"], ["sw", "s", "se"]];
    for (row, (y, h)) in names.iter().zip(cut) {
        for (part, (x, w)) in row.iter().zip(cut) {
            let rect = tiny_skia::IntRect::from_xywh(x as i32, y as i32, w, h).unwrap();
            pix.clone_rect(rect)
                .unwrap()
                .save_png(dir.join(format!("{name}_{part}.png")))
                .unwrap();
        }
    }
}
