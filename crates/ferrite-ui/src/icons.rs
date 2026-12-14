//! App icons from the freedesktop icon theme (hicolor) and /usr/share/pixmaps,
//! SVG (rendered with resvg) or PNG.

use std::path::{Path, PathBuf};

/// Premultiplied RGBA pixels, like tiny-skia's.
#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Image {
    /// From straight (not premultiplied) RGBA bytes, e.g. a decoded PNG.
    pub fn from_rgba(width: u32, height: u32, mut data: Vec<u8>) -> Self {
        for px in data.as_chunks_mut::<4>().0 {
            let a = px[3] as u16;
            if a < 255 {
                px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
                px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
                px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
            }
        }
        Self {
            width,
            height,
            data,
        }
    }

    /// The largest rectangle with this image's aspect ratio that fits in `r`,
    /// centred.
    pub fn fit(&self, r: crate::Rect) -> crate::Rect {
        let s = (r.w / self.width.max(1) as f32).min(r.h / self.height.max(1) as f32);
        let (w, h) = (self.width as f32 * s, self.height as f32 * s);
        crate::Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h)
    }
}

const SIZES: &[&str] = &[
    "512x512", "256x256", "192x192", "128x128", "96x96", "72x72", "64x64", "48x48", "36x36",
    "32x32", "24x24", "22x22", "16x16",
];

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local/share"));
        dirs.push(home.join(".local/share/flatpak/exports/share"));
    }
    dirs.extend(
        std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".into())
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from),
    );
    dirs.push("/var/lib/flatpak/exports/share".into());
    dirs
}

/// Where the icon called `name` (an `Icon=` value) lives.
pub fn find(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let p = Path::new(name);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    let name = name.trim_end_matches(".png").trim_end_matches(".svg");
    let dirs = data_dirs();
    for d in &dirs {
        let theme = d.join("icons/hicolor");
        let svg = theme.join(format!("scalable/apps/{name}.svg"));
        if svg.exists() {
            return Some(svg);
        }
        for size in SIZES {
            let png = theme.join(format!("{size}/apps/{name}.png"));
            if png.exists() {
                return Some(png);
            }
        }
    }
    for d in &dirs {
        for ext in ["svg", "png"] {
            let f = d.join(format!("pixmaps/{name}.{ext}"));
            if f.exists() {
                return Some(f);
            }
        }
    }
    None
}

/// Load the icon `name` for drawing at `size` pixels.
pub fn load(name: &str, size: u32) -> Option<Image> {
    load_file(&find(name)?, size)
}

pub fn load_file(path: &Path, size: u32) -> Option<Image> {
    let bytes = std::fs::read(path).ok()?;
    if path.extension().is_some_and(|e| e == "svg") {
        let tree = resvg::usvg::Tree::from_data(
            &bytes,
            &resvg::usvg::Options::default(),
            &resvg::usvg::Resolvers::default(),
        )
        .ok()?;
        let (w, h) = (tree.size().width(), tree.size().height());
        let mut pix = resvg::tiny_skia::Pixmap::new(size, size)?;
        let scale = size as f32 / w.max(h);
        let (dx, dy) = (
            (size as f32 - w * scale) / 2.0,
            (size as f32 - h * scale) / 2.0,
        );
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy),
            &mut pix.as_mut(),
        );
        Some(Image {
            width: size,
            height: size,
            data: pix.take(),
        })
    } else {
        let pix = tiny_skia::Pixmap::decode_png(&bytes).ok()?;
        Some(Image {
            width: pix.width(),
            height: pix.height(),
            data: pix.take(),
        })
    }
}
