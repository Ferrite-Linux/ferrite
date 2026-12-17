//! Images: look through the pictures in a folder.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use ferrite_ui::picker::{FilePicker, Picked, human_size};
use ferrite_ui::theme::text;
use ferrite_ui::widgets::{ICON_BUTTON, TOOLBAR};
use ferrite_ui::{
    App, Clip, Color, FontWeight, Glyph, Image, Key, MenuItem, Rect, Ui, WindowOptions, radius,
    space,
};

const EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "pnm", "ppm", "pgm", "tga",
    "qoi", "hdr",
];
/// The longest side of the copy drawn when the picture is shown smaller than life.
const PREVIEW: u32 = 2560;

struct Loaded {
    path: PathBuf,
    full: Image,
    /// A smaller copy for drawing at "fit" sizes (None if the picture is small).
    preview: Option<Image>,
    bytes: u64,
    format: String,
}

enum View {
    Fit,
    /// Zoom factor (1.0 = one image pixel per screen pixel) and the centre
    /// of the view in image pixels.
    Zoom {
        z: f32,
        cx: f32,
        cy: f32,
    },
}

struct Viewer {
    folder: Vec<PathBuf>,
    index: usize,
    img: Option<Loaded>,
    loading: Option<(PathBuf, Receiver<Result<Loaded, String>>)>,
    error: Option<String>,
    view: View,
    /// Quarter turns clockwise, not saved until asked.
    turns: u8,
    drag: Option<(f32, f32)>,
    info: bool,
    picker: Option<FilePicker>,
    confirm_save: bool,
    message: Option<(String, bool, Instant)>,
    printing: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn siblings(p: &Path) -> Vec<PathBuf> {
    let Some(dir) = p.parent() else {
        return vec![p.to_path_buf()];
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| is_image(p) && p.is_file())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    if !v.iter().any(|x| x == p) {
        v.push(p.to_path_buf());
    }
    v
}

fn decode(path: &Path) -> Result<Loaded, String> {
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("Couldn't open it: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("Couldn't read it: {e}"))?;
    let format = reader
        .format()
        .map(|f| format!("{f:?}").to_uppercase())
        .unwrap_or_else(|| "Image".into());
    let img = reader
        .decode()
        .map_err(|e| format!("This picture can't be shown: {e}"))?;
    let preview = (img.width().max(img.height()) > PREVIEW).then(|| {
        let p = img
            .resize(PREVIEW, PREVIEW, image::imageops::FilterType::Triangle)
            .to_rgba8();
        let (w, h) = p.dimensions();
        Image::from_rgba(w, h, p.into_raw())
    });
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(Loaded {
        path: path.to_path_buf(),
        full: Image::from_rgba(w, h, rgba.into_raw()),
        preview,
        bytes,
        format,
    })
}

impl Viewer {
    fn new(path: Option<PathBuf>) -> Self {
        let mut v = Self {
            folder: Vec::new(),
            index: 0,
            img: None,
            loading: None,
            error: None,
            view: View::Fit,
            turns: 0,
            drag: None,
            info: false,
            picker: None,
            confirm_save: false,
            message: None,
            printing: None,
        };
        if let Some(p) = path {
            v.open(&p);
        }
        v
    }

    fn open(&mut self, p: &Path) {
        self.folder = siblings(p);
        self.index = self.folder.iter().position(|x| x == p).unwrap_or(0);
        self.load();
    }

    fn load(&mut self) {
        let Some(p) = self.folder.get(self.index).cloned() else {
            self.img = None;
            return;
        };
        let (tx, rx) = channel();
        let q = p.clone();
        std::thread::spawn(move || {
            let _ = tx.send(decode(&q));
        });
        self.loading = Some((p, rx));
        self.view = View::Fit;
        self.turns = 0;
        self.error = None;
    }

    fn step(&mut self, d: isize) {
        if self.folder.len() < 2 || self.turns != 0 && !self.ask_save() {
            return;
        }
        let n = self.folder.len() as isize;
        self.index = ((self.index as isize + d).rem_euclid(n)) as usize;
        self.load();
    }

    /// Unsaved rotation: ask first. True if it's fine to move on.
    fn ask_save(&mut self) -> bool {
        self.confirm_save = true;
        false
    }

    fn print(&mut self) {
        if let Some(p) = self.current() {
            self.printing = Some(ferrite_desktop::print::print_file(p));
            self.say("Printing…", false);
        }
    }

    fn say(&mut self, m: impl Into<String>, err: bool) {
        self.message = Some((m.into(), err, Instant::now()));
    }

    fn current(&self) -> Option<&Path> {
        self.folder.get(self.index).map(PathBuf::as_path)
    }

    /// The picture's size after rotation.
    fn dims(&self) -> (f32, f32) {
        let Some(l) = &self.img else {
            return (1.0, 1.0);
        };
        let (w, h) = (l.full.width as f32, l.full.height as f32);
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }

    fn fit_zoom(&self, area: Rect) -> f32 {
        let (w, h) = self.dims();
        let m = 2.0 * space::L;
        ((area.w - m) / w).min((area.h - m) / h).clamp(0.001, 1.0)
    }

    fn zoom_at(&mut self, area: Rect, factor: f32, at: (f32, f32)) {
        let (w, h) = self.dims();
        let (z, cx, cy) = match self.view {
            View::Fit => (self.fit_zoom(area), w / 2.0, h / 2.0),
            View::Zoom { z, cx, cy } => (z, cx, cy),
        };
        let nz = (z * factor).clamp(0.02, 32.0);
        // Keep the image point under `at` where it is.
        let ix = cx + (at.0 - area.x - area.w / 2.0) / z;
        let iy = cy + (at.1 - area.y - area.h / 2.0) / z;
        let ncx = ix - (at.0 - area.x - area.w / 2.0) / nz;
        let ncy = iy - (at.1 - area.y - area.h / 2.0) / nz;
        self.view = if nz <= self.fit_zoom(area) * 1.001 {
            View::Fit
        } else {
            View::Zoom {
                z: nz,
                cx: ncx,
                cy: ncy,
            }
        };
    }

    fn save_rotation(&mut self) {
        let Some(l) = &self.img else { return };
        let path = l.path.clone();
        let turns = self.turns;
        let result = (|| -> Result<(), String> {
            let img = image::open(&path).map_err(|e| e.to_string())?;
            let img = match turns {
                1 => img.rotate90(),
                2 => img.rotate180(),
                3 => img.rotate270(),
                _ => img,
            };
            img.save(&path).map_err(|e| e.to_string())
        })();
        match result {
            Ok(()) => {
                self.say("Rotation saved", false);
                self.load();
            }
            Err(e) => self.say(format!("Couldn't save: {e}"), true),
        }
    }

    fn trash(&mut self) {
        let Some(p) = self.current().map(Path::to_path_buf) else {
            return;
        };
        match ferrite_desktop::trash::trash(&p) {
            Ok(()) => {
                self.say("Moved to the Trash", false);
                self.folder.remove(self.index);
                if self.folder.is_empty() {
                    self.img = None;
                } else {
                    self.index = self.index.min(self.folder.len() - 1);
                    self.load();
                }
            }
            Err(e) => self.say(format!("Couldn't move it to the Trash: {e}"), true),
        }
    }
}

impl App for Viewer {
    fn title(&self) -> Option<String> {
        Some(match self.current() {
            Some(p) => format!(
                "{} — Images",
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            None => "Images".into(),
        })
    }

    fn poll(&mut self) -> bool {
        let mut redraw = false;
        if let Some((p, rx)) = &self.loading
            && let Ok(r) = rx.try_recv()
        {
            if self.current() == Some(p.as_path()) {
                match r {
                    Ok(l) => {
                        self.img = Some(l);
                        self.error = None;
                    }
                    Err(e) => {
                        self.img = None;
                        self.error = Some(e);
                    }
                }
            }
            self.loading = None;
            redraw = true;
        }
        if let Some(r) = self.printing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.printing = None;
            match r {
                Ok(m) => self.say(m, false),
                Err(e) => self.say(e, true),
            }
            redraw = true;
        }
        if self
            .message
            .as_ref()
            .is_some_and(|m| m.2.elapsed().as_secs() >= 3)
        {
            self.message = None;
            redraw = true;
        }
        redraw
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let side = if self.info && self.img.is_some() {
            260.0
        } else {
            0.0
        };
        let area = Rect::new(0.0, TOOLBAR, w - side, h - TOOLBAR);
        let modal = self.picker.is_some() || self.confirm_save || ui.overlay_open();

        // ---- the picture ----
        ui.fill(area, 0.0, Color::hex(0x0e0d0c));
        if let Some(l) = &self.img {
            let (iw, ih) = self.dims();
            let (z, cx, cy) = match self.view {
                View::Fit => (self.fit_zoom(area), iw / 2.0, ih / 2.0),
                View::Zoom { z, cx, cy } => (z, cx, cy),
            };
            let dw = iw * z;
            let dh = ih * z;
            let x = area.x + area.w / 2.0 - cx * z;
            let y = area.y + area.h / 2.0 - cy * z;
            let dst = Rect::new(x, y, dw, dh);
            // A checkerboard behind transparent pictures.
            if l.format == "PNG" || l.format == "WEBP" || l.format == "GIF" || l.format == "ICO" {
                let vis = Rect::new(
                    dst.x.max(area.x),
                    dst.y.max(area.y),
                    (dst.right().min(area.right()) - dst.x.max(area.x)).max(0.0),
                    (dst.bottom().min(area.bottom()) - dst.y.max(area.y)).max(0.0),
                );
                ui.fill(vis, 0.0, Color::hex(0x2a2826));
            }
            let src = match &l.preview {
                Some(p)
                    if z * (l.full.width.max(l.full.height) as f32)
                        <= p.width.max(p.height) as f32 * 1.05 =>
                {
                    p
                }
                _ => &l.full,
            };
            ui.clip_text(Some(area));
            draw_rotated(ui, src, dst, self.turns, area);
            ui.clip_text(None);
        } else if self.loading.is_some() {
            ui.text_center(
                "Opening…",
                area,
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
            );
        } else if let Some(e) = &self.error {
            ui.scope(area.shrink(space::XXL), |ui| {
                ui.empty_state("Can't show this picture", e)
            });
        } else {
            ui.scope(area.shrink(space::XXL), |ui| {
                ui.empty_state(
                    "No picture open",
                    "Open one, or double-click a picture in Files.",
                )
            });
            let bw = ui.button_width("Open a picture…");
            let r = Rect::new(
                area.x + (area.w - bw) / 2.0,
                area.y + area.h / 2.0 + 60.0,
                bw,
                ferrite_ui::size::CONTROL,
            );
            if ui.button_at("Open a picture…", r, ferrite_ui::ButtonKind::Primary, true) {
                self.picker = Some(FilePicker::open(
                    "Open a picture",
                    EXTS,
                    Some(ferrite_ui::picker::user_dir("PICTURES")),
                ));
            }
        }

        // ---- pointer ----
        // One finger moves the picture; the wheel's zoom is for two.
        ui.touch_drag(area, ferrite_ui::Drag::Any);
        if !modal && let Some(p) = ui.input.pointer {
            let inside = area.contains(p);
            if inside && ui.input.scroll != 0.0 && self.img.is_some() {
                let f = if ui.input.scroll > 0.0 {
                    1.0 / 1.15
                } else {
                    1.15
                };
                // Plain wheel zooms; with nothing to zoom it changes picture.
                self.zoom_at(area, f, p);
            }
            if let Some(f) = ui.input.pinch
                && inside
                && self.img.is_some()
            {
                self.zoom_at(area, f, p);
            }
            if inside && ui.input.pressed {
                if ui.input.double_clicked() {
                    self.view = match self.view {
                        View::Fit => {
                            let (iw, ih) = self.dims();
                            let _ = (iw, ih);
                            self.zoom_at(area, 1.0 / self.fit_zoom(area).max(0.0001), p);
                            std::mem::replace(&mut self.view, View::Fit)
                        }
                        View::Zoom { .. } => View::Fit,
                    };
                } else {
                    self.drag = Some(p);
                }
            }
            if ui.input.down
                && let Some(d) = self.drag
                && let View::Zoom { z, cx, cy } = &mut self.view
            {
                *cx -= (p.0 - d.0) / *z;
                *cy -= (p.1 - d.1) / *z;
                self.drag = Some(p);
            }
        }
        if !ui.input.down {
            self.drag = None;
        }

        // ---- keys ----
        if !modal {
            let k = |key: Key| ui.input.key(key);
            if k(Key::Right) || k(Key::Down) || k(Key::PageDown) || ui.input.text == " " {
                self.step(1);
            }
            if k(Key::Left) || k(Key::Up) || k(Key::PageUp) || k(Key::Backspace) {
                self.step(-1);
            }
            if k(Key::Home) && !self.folder.is_empty() {
                self.index = 0;
                self.load();
            }
            if k(Key::End) && !self.folder.is_empty() {
                self.index = self.folder.len() - 1;
                self.load();
            }
            let centre = (area.x + area.w / 2.0, area.y + area.h / 2.0);
            match ui.input.text.as_str() {
                "+" | "=" => self.zoom_at(area, 1.25, centre),
                "-" => self.zoom_at(area, 0.8, centre),
                "0" | "f" => self.view = View::Fit,
                "1" => {
                    let fz = self.fit_zoom(area);
                    self.view = View::Fit;
                    self.zoom_at(area, 1.0 / fz.max(0.0001), centre);
                }
                "r" => self.turns = (self.turns + 1) % 4,
                "R" => self.turns = (self.turns + 3) % 4,
                "i" => self.info = !self.info,
                _ => {}
            }
            if k(Key::Delete) {
                self.trash();
            }
            if ui.input.ctrl('o') {
                let dir = self
                    .current()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
                    .or_else(|| Some(ferrite_ui::picker::user_dir("PICTURES")));
                self.picker = Some(FilePicker::open("Open a picture", EXTS, dir));
            }
            if ui.input.ctrl('c')
                && let Some(p) = self.current()
            {
                ui.mem.clipboard_out = Some(Clip::Files {
                    paths: vec![p.to_path_buf()],
                    cut: false,
                });
                self.say("Copied", false);
            }
            if ui.input.ctrl('p') {
                self.print();
            }
            if ui.input.ctrl('s') && self.turns != 0 {
                self.save_rotation();
            }
            if k(Key::Escape) && !matches!(self.view, View::Fit) {
                self.view = View::Fit;
            }
        }

        // ---- previous / next arrows on the picture ----
        if self.folder.len() > 1 && !modal && ui.input.pointer.is_some_and(|p| area.contains(p)) {
            for (i, (g, x)) in [
                (Glyph::ChevronLeft, area.x + space::L),
                (Glyph::ChevronRight, area.right() - space::L - 44.0),
            ]
            .into_iter()
            .enumerate()
            {
                let r = Rect::new(x, area.y + area.h / 2.0 - 22.0, 44.0, 44.0);
                let (hov, c) = ui.interact_at(&format!("nav{i}"), r);
                ui.fill(
                    r,
                    22.0,
                    Color::hex(0x000000).with_alpha(if hov { 170 } else { 110 }),
                );
                ui.glyph(g, r.center(22.0, 22.0), Color::hex(0xffffff));
                if c {
                    self.drag = None;
                    self.step(if i == 0 { -1 } else { 1 });
                }
            }
        }

        // ---- toolbar ----
        ui.toolbar(Rect::new(0.0, 0.0, w, TOOLBAR));
        let b = ICON_BUTTON;
        let by = (TOOLBAR - b) / 2.0;
        let mut x = space::S;
        let ow = ui.glyph_button_width("Open");
        if ui.glyph_button(
            "open",
            Glyph::FolderOpen,
            "Open",
            Rect::new(x, by, ow, b),
            true,
        ) {
            let dir = self
                .current()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .or_else(|| Some(ferrite_ui::picker::user_dir("PICTURES")));
            self.picker = Some(FilePicker::open("Open a picture", EXTS, dir));
        }
        x += ow + space::S;
        let has = self.img.is_some();
        if ui.icon_button(
            "rotl",
            Glyph::RotateLeft,
            Rect::new(x, by, b, b),
            false,
            has,
        ) {
            self.turns = (self.turns + 3) % 4;
        }
        x += b + 2.0;
        if ui.icon_button(
            "rotr",
            Glyph::RotateRight,
            Rect::new(x, by, b, b),
            false,
            has,
        ) {
            self.turns = (self.turns + 1) % 4;
        }
        x += b + space::S;
        if self.turns != 0 {
            let sw = ui.button_width("Save rotation");
            if ui.button_at(
                "Save rotation",
                Rect::new(x, by, sw, b),
                ferrite_ui::ButtonKind::Primary,
                true,
            ) {
                self.save_rotation();
            }
        }
        // Middle: name and position.
        if let Some(p) = self.current() {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mid = Rect::new(w * 0.3, 0.0, w * 0.4, TOOLBAR);
            let (nw, _) = ui.measure(&name, text::BODY, FontWeight::Semibold);
            ui.draw_text(
                &name,
                mid.x + (mid.w - nw.min(mid.w)) / 2.0,
                6.0,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            let sub = format!("{} of {}", self.index + 1, self.folder.len());
            let (sw, _) = ui.measure(&sub, text::CAPTION, FontWeight::Regular);
            ui.draw_text(
                &sub,
                mid.x + (mid.w - sw) / 2.0,
                25.0,
                text::CAPTION,
                FontWeight::Regular,
                t.text_faint,
            );
        }
        let mut rx = w - space::S - b;
        if ui.icon_button("menu", Glyph::More, Rect::new(rx, by, b, b), false, has) {
            ui.open_menu("menu", Some((rx - 190.0, TOOLBAR - 4.0)));
        }
        rx -= b + 2.0;
        if ui.icon_button("info", Glyph::Info, Rect::new(rx, by, b, b), self.info, has) {
            self.info = !self.info;
        }
        rx -= b + space::S;
        // Zoom: −  100%  +
        let pct = match self.view {
            View::Fit => "Fit".to_string(),
            View::Zoom { z, .. } => format!("{:.0}%", z * 100.0),
        };
        let centre = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        if ui.icon_button("zin", Glyph::ZoomIn, Rect::new(rx, by, b, b), false, has) {
            self.zoom_at(area, 1.25, centre);
        }
        rx -= 56.0;
        let zr = Rect::new(rx, by, 56.0, b);
        let (zh, zc) = ui.interact_at("zpct", zr);
        if zh {
            ui.fill(zr, radius::M, t.surface_hover);
        }
        ui.text_center(
            &pct,
            zr,
            text::SMALL,
            FontWeight::Medium,
            if has { t.text_dim } else { t.text_faint },
        );
        if zc && has {
            self.view = match self.view {
                View::Fit => {
                    let fz = self.fit_zoom(area);
                    self.zoom_at(area, 1.0 / fz.max(0.0001), centre);
                    std::mem::replace(&mut self.view, View::Fit)
                }
                _ => View::Fit,
            };
        }
        rx -= b;
        if ui.icon_button("zout", Glyph::ZoomOut, Rect::new(rx, by, b, b), false, has) {
            self.zoom_at(area, 0.8, centre);
        }

        // ---- info panel ----
        if side > 0.0
            && let Some(l) = &self.img
        {
            let r = Rect::new(w - side, TOOLBAR, side, h - TOOLBAR);
            ui.fill(r, 0.0, t.chrome);
            ui.fill(Rect::new(r.x, r.y, 1.0, r.h), 0.0, t.separator);
            let meta = std::fs::metadata(&l.path).ok();
            let modified = meta
                .and_then(|m| m.modified().ok())
                .map(|m| {
                    chrono::DateTime::<chrono::Local>::from(m)
                        .format("%-d %B %Y, %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            let rows = [
                (
                    "Name",
                    l.path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                ),
                (
                    "Size",
                    format!("{} × {} pixels", l.full.width, l.full.height),
                ),
                ("File", format!("{} · {}", l.format, human_size(l.bytes))),
                ("Modified", modified),
                (
                    "Folder",
                    l.path
                        .parent()
                        .map(|p| {
                            p.to_string_lossy().replacen(
                                &ferrite_ui::picker::home().to_string_lossy().to_string(),
                                "~",
                                1,
                            )
                        })
                        .unwrap_or_default(),
                ),
            ];
            let mut y = r.y + space::L;
            for (k, v) in rows {
                if v.is_empty() {
                    continue;
                }
                ui.draw_text(
                    k,
                    r.x + space::L,
                    y,
                    text::CAPTION,
                    FontWeight::Semibold,
                    t.text_faint,
                );
                ui.text_in(
                    &v,
                    Rect::new(r.x + space::L, y + 16.0, r.w - 2.0 * space::L, 24.0),
                    text::BODY,
                    FontWeight::Regular,
                    t.text,
                    false,
                );
                y += 52.0;
            }
        }

        // ---- menu ----
        if ui.menu_open("menu") {
            let items = vec![
                MenuItem::new("Open with…").glyph(Glyph::ArrowRight),
                MenuItem::new("Show in Files").glyph(Glyph::Folder),
                MenuItem::new("Copy").glyph(Glyph::Copy).shortcut("Ctrl+C"),
                MenuItem::new("Print")
                    .glyph(Glyph::Printer)
                    .shortcut("Ctrl+P")
                    .separator(),
                MenuItem::new("Rotate right")
                    .glyph(Glyph::RotateRight)
                    .shortcut("R"),
                MenuItem::new("Save rotation")
                    .glyph(Glyph::Save)
                    .shortcut("Ctrl+S")
                    .enabled(self.turns != 0),
                MenuItem::new("Move to Trash")
                    .glyph(Glyph::Trash)
                    .shortcut("Delete")
                    .danger()
                    .separator(),
            ];
            match ui.menu("menu", &items) {
                Some(0) => {
                    if let Some(p) = self.current().map(Path::to_path_buf) {
                        // Files has the full chooser.
                        let _ = ferrite_desktop::apps::spawn_detached(
                            "ferrite-files",
                            &[p.parent().unwrap_or(&p).to_string_lossy().to_string()],
                        );
                    }
                }
                Some(1) => {
                    if let Some(p) = self.current().and_then(|p| p.parent()) {
                        let _ = ferrite_desktop::apps::spawn_detached(
                            "ferrite-files",
                            &[p.to_string_lossy().to_string()],
                        );
                    }
                }
                Some(2) => {
                    if let Some(p) = self.current() {
                        ui.mem.clipboard_out = Some(Clip::Files {
                            paths: vec![p.to_path_buf()],
                            cut: false,
                        });
                    }
                }
                Some(3) => self.print(),
                Some(4) => self.turns = (self.turns + 1) % 4,
                Some(5) => self.save_rotation(),
                Some(_) => self.trash(),
                None => {}
            }
        }

        // ---- dialogs ----
        if let Some(p) = &mut self.picker {
            match ui.file_picker(p) {
                Picked::Cancel => self.picker = None,
                Picked::Path(path) => {
                    self.picker = None;
                    self.open(&path);
                }
                Picked::Nothing => {}
            }
        }
        if self.confirm_save {
            match ui.alert(
                "Save the rotation?",
                "The picture is turned but not saved yet.",
                &[
                    ("Don't save", ferrite_ui::ButtonKind::Danger),
                    ("Cancel", ferrite_ui::ButtonKind::Secondary),
                    ("Save", ferrite_ui::ButtonKind::Primary),
                ],
                1,
            ) {
                Some(0) => {
                    self.confirm_save = false;
                    self.turns = 0;
                }
                Some(1) => self.confirm_save = false,
                Some(_) => {
                    self.confirm_save = false;
                    self.save_rotation();
                }
                None => {}
            }
        }
        if let Some((m, err, _)) = &self.message {
            ui.banner(m, *err);
        }
    }
}

/// Draw `img` into `dst` (already the rotated size) turned `turns` quarter turns.
fn draw_rotated(ui: &mut Ui, img: &Image, dst: Rect, turns: u8, clip: Rect) {
    ui.image_transformed(img, dst, turns, clip);
}

fn demo() -> Viewer {
    // A generated picture: a warm gradient with circles.
    let (w, h) = (1600u32, 1000u32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let sun = ((fx - 0.62).powi(2) + (fy - 0.42).powi(2)).sqrt();
            let glow = (1.0 - (sun * 3.2).min(1.0)).powf(1.6);
            let hills = if fy > 0.62 + 0.06 * (fx * 9.0).sin() {
                1.0
            } else {
                0.0
            };
            let r = (40.0 + 200.0 * (1.0 - fy) + 120.0 * glow) * (1.0 - 0.6 * hills);
            let g = (25.0 + 90.0 * (1.0 - fy) + 110.0 * glow) * (1.0 - 0.6 * hills);
            let b = (60.0 + 60.0 * fy + 30.0 * glow) * (1.0 - 0.5 * hills);
            px[i] = r.min(255.0) as u8;
            px[i + 1] = g.min(255.0) as u8;
            px[i + 2] = b.min(255.0) as u8;
            px[i + 3] = 255;
        }
    }
    let path = ferrite_ui::picker::home().join("Pictures/Sunset over the hills.jpg");
    let mut v = Viewer::new(None);
    v.folder = (1..=24)
        .map(|i| path.with_file_name(format!("photo-{i:02}.jpg")))
        .collect();
    v.folder[6] = path.clone();
    v.index = 6;
    v.img = Some(Loaded {
        path,
        full: Image::from_rgba(w, h, px),
        preview: None,
        bytes: 2_431_000,
        format: "JPEG".into(),
    });
    v.info = true;
    v
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = demo();
        let _ = ferrite_ui::render_png(&mut app, 1100, 700, &dir.join("images.png"));
        return;
    }
    let path = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|a| ferrite_desktop::uri_to_path(a).unwrap_or_else(|| PathBuf::from(a)))
        .map(|p| std::path::absolute(&p).unwrap_or(p));
    let options = WindowOptions {
        title: "Images".into(),
        app_id: "org.ferrite.Images".into(),
        size: (1100, 720),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(Viewer::new(path)), options) {
        eprintln!("ferrite-images: {e}");
        std::process::exit(1);
    }
}
