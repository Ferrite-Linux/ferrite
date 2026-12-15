//! The Open / Save dialog every Ferrite app uses, and the user's folders.

use std::path::{Path, PathBuf};

use crate::canvas::{FontWeight, Rect};
use crate::glyphs::Glyph;
use crate::theme::{size, space, text};
use crate::ui::{ButtonKind, Key, Ui};
use crate::widgets::LIST_ROW;

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

/// An XDG user folder ("DESKTOP", "DOCUMENTS", "DOWNLOAD", "MUSIC",
/// "PICTURES", "VIDEOS"), from ~/.config/user-dirs.dirs or the default name.
pub fn user_dir(kind: &str) -> PathBuf {
    let home = home();
    let cfg = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    let key = format!("XDG_{kind}_DIR=");
    for l in cfg.lines() {
        if let Some(v) = l.strip_prefix(&key) {
            let v = v
                .trim_matches('"')
                .replace("$HOME", &home.to_string_lossy());
            return PathBuf::from(v);
        }
    }
    let name = match kind {
        "DESKTOP" => "Desktop",
        "DOCUMENTS" => "Documents",
        "DOWNLOAD" => "Downloads",
        "MUSIC" => "Music",
        "PICTURES" => "Pictures",
        "VIDEOS" => "Videos",
        _ => "",
    };
    home.join(name)
}

/// Sidebar places: (label, glyph, path). Folders that don't exist are left out.
pub fn places() -> Vec<(String, Glyph, PathBuf)> {
    let mut v = vec![("Home".to_string(), Glyph::Home, home())];
    for (kind, label, g) in [
        ("DESKTOP", "Desktop", Glyph::Desktop),
        ("DOCUMENTS", "Documents", Glyph::FileText),
        ("DOWNLOAD", "Downloads", Glyph::Download),
        ("PICTURES", "Pictures", Glyph::Image),
        ("MUSIC", "Music", Glyph::Music),
        ("VIDEOS", "Videos", Glyph::Video),
    ] {
        let p = user_dir(kind);
        if p.is_dir() && p != home() {
            v.push((label.to_string(), g, p));
        }
    }
    v
}

/// A human size: "4.2 MB".
pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if n < 1000 {
        return if n == 1 {
            "1 byte".into()
        } else {
            format!("{n} bytes")
        };
    }
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", U[i])
    } else {
        format!("{v:.0} {}", U[i])
    }
}

/// The glyph for a file name.
pub fn file_glyph(path: &Path, is_dir: bool) -> Glyph {
    if is_dir {
        return Glyph::Folder;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff" | "ico"
        | "avif" => Glyph::Image,
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => Glyph::Music,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" => Glyph::Video,
        "zip" | "tar" | "gz" | "tgz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "rpm" => {
            Glyph::Archive
        }
        "pdf" | "epub" => Glyph::Book,
        "rs" | "c" | "h" | "cpp" | "py" | "js" | "ts" | "sh" | "json" | "toml" | "yaml" | "yml"
        | "html" | "css" | "go" | "java" => Glyph::Code,
        "txt" | "md" | "log" | "conf" | "ini" | "csv" => Glyph::FileText,
        _ => Glyph::File,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickMode {
    Open,
    Save,
    Folder,
}

struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    size: u64,
}

/// What the picker decided this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    Nothing,
    Cancel,
    Path(PathBuf),
}

/// State of an open file dialog.
pub struct FilePicker {
    pub mode: PickMode,
    pub title: String,
    /// Extensions to show (lowercase, no dot); empty shows every file.
    pub filter: Vec<String>,
    dir: PathBuf,
    entries: Vec<Entry>,
    selected: Option<usize>,
    /// The file name (Save).
    pub name: String,
    error: Option<String>,
    first: bool,
}

impl FilePicker {
    fn new(mode: PickMode, title: &str, dir: Option<PathBuf>) -> Self {
        let dir = dir.filter(|d| d.is_dir()).unwrap_or_else(home);
        let mut p = Self {
            mode,
            title: title.into(),
            filter: Vec::new(),
            dir: PathBuf::new(),
            entries: Vec::new(),
            selected: None,
            name: String::new(),
            error: None,
            first: true,
        };
        p.go(dir);
        p
    }

    /// Open one file, showing only `exts` (empty: everything).
    pub fn open(title: &str, exts: &[&str], dir: Option<PathBuf>) -> Self {
        let mut p = Self::new(PickMode::Open, title, dir);
        p.filter = exts.iter().map(|e| e.to_string()).collect();
        let dir = p.dir.clone();
        p.go(dir);
        p
    }

    pub fn save(title: &str, name: &str, dir: Option<PathBuf>) -> Self {
        let mut p = Self::new(PickMode::Save, title, dir);
        p.name = name.into();
        p
    }

    pub fn folder(title: &str, dir: Option<PathBuf>) -> Self {
        Self::new(PickMode::Folder, title, dir)
    }

    fn go(&mut self, dir: PathBuf) {
        let mut entries = Vec::new();
        match std::fs::read_dir(&dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') {
                        continue;
                    }
                    let path = e.path();
                    let meta = std::fs::metadata(&path).ok();
                    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
                    if !is_dir {
                        if self.mode == PickMode::Folder {
                            continue;
                        }
                        let ext = path
                            .extension()
                            .and_then(|x| x.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        if !self.filter.is_empty() && !self.filter.contains(&ext) {
                            continue;
                        }
                    }
                    entries.push(Entry {
                        name,
                        path,
                        dir: is_dir,
                        size: meta.map(|m| m.len()).unwrap_or(0),
                    });
                }
                self.error = None;
            }
            Err(e) => self.error = Some(format!("Can't open this folder: {e}")),
        }
        entries.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.entries = entries;
        self.dir = dir;
        self.selected = None;
    }

    fn choose(&mut self) -> Picked {
        match self.mode {
            PickMode::Save => {
                let name = self.name.trim();
                if name.is_empty() {
                    return Picked::Nothing;
                }
                Picked::Path(self.dir.join(name))
            }
            PickMode::Folder => Picked::Path(
                self.selected
                    .and_then(|i| self.entries.get(i))
                    .map(|e| e.path.clone())
                    .unwrap_or_else(|| self.dir.clone()),
            ),
            PickMode::Open => match self.selected.and_then(|i| self.entries.get(i)) {
                Some(e) if e.dir => {
                    let p = e.path.clone();
                    self.go(p);
                    Picked::Nothing
                }
                Some(e) => Picked::Path(e.path.clone()),
                None => Picked::Nothing,
            },
        }
    }
}

impl<'a, 'p> Ui<'a, 'p> {
    /// Draw the file dialog. Returns what the user decided.
    pub fn file_picker(&mut self, p: &mut FilePicker) -> Picked {
        let t = self.theme;
        let mut result = Picked::Nothing;
        let (ww, wh) = crate::canvas::logical_size(self.pix);
        let w = (ww - 80.0).clamp(360.0, 820.0);
        let h = (wh - 80.0).clamp(300.0, 560.0);
        self.dialog(w, h, |ui, r| {
            // Title row.
            ui.draw_text(
                &p.title,
                r.x,
                r.y - 4.0,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            let top = r.y + 32.0;
            let side_w = if r.w > 560.0 { 168.0 } else { 0.0 };
            // Places.
            if side_w > 0.0 {
                let mut y = top;
                for (label, g, path) in places() {
                    let rr = Rect::new(r.x - space::S, y, side_w, 32.0);
                    if ui.sidebar_item(&format!("place:{label}"), g, &label, rr, p.dir == path) {
                        p.go(path);
                    }
                    y += 34.0;
                }
                let rr = Rect::new(r.x - space::S, y, side_w, 32.0);
                if ui.sidebar_item(
                    "place:/",
                    Glyph::Disk,
                    "Computer",
                    rr,
                    p.dir == Path::new("/"),
                ) {
                    p.go("/".into());
                }
            }
            let cx = r.x + side_w + if side_w > 0.0 { space::M } else { 0.0 };
            let cw = r.right() - cx;
            // Path bar: up, then the folder's path.
            let bar = Rect::new(cx, top, cw, size::CONTROL_S + 4.0);
            let up_enabled = p.dir.parent().is_some();
            if ui.icon_button(
                "picker/up",
                Glyph::ArrowUp,
                Rect::new(bar.x, bar.y, bar.h, bar.h),
                false,
                up_enabled,
            ) && let Some(parent) = p.dir.parent()
            {
                p.go(parent.to_path_buf());
            }
            let shown =
                p.dir
                    .to_string_lossy()
                    .replacen(&home().to_string_lossy().to_string(), "~", 1);
            ui.text_in(
                &shown,
                Rect::new(
                    bar.x + bar.h + space::S,
                    bar.y,
                    bar.w - bar.h - space::S,
                    bar.h,
                ),
                text::SMALL,
                FontWeight::Medium,
                t.text_dim,
                false,
            );
            // The list.
            let bottom_h = size::CONTROL
                + space::L
                + if p.mode == PickMode::Save {
                    size::CONTROL + space::M
                } else {
                    0.0
                };
            let list = Rect::new(
                cx,
                bar.bottom() + space::S,
                cw,
                r.bottom() - bar.bottom() - space::S - bottom_h,
            );
            ui.fill(list, 8.0, t.field);
            ui.stroke(list, 8.0, 1.0, t.border);
            let inner = list.shrink(space::XS);
            let content_h = p.entries.len() as f32 * LIST_ROW;
            let off = ui.scroll_update("picker/list", inner, content_h);
            let first = (off / LIST_ROW) as usize;
            let last = (((off + inner.h) / LIST_ROW).ceil() as usize + 1).min(p.entries.len());
            ui.clip_text(Some(inner));
            let mut open_now = false;
            for i in first..last {
                let e = &p.entries[i];
                let rr = Rect::new(
                    inner.x,
                    inner.y + i as f32 * LIST_ROW - off,
                    inner.w - 8.0,
                    LIST_ROW,
                );
                if rr.bottom() < inner.y || rr.y > inner.bottom() {
                    continue;
                }
                let (_, clicked) =
                    ui.list_item(&format!("picker/{}", e.name), rr, p.selected == Some(i));
                let g = file_glyph(&e.path, e.dir);
                ui.glyph(
                    g,
                    Rect::new(rr.x + space::S, rr.y + 8.0, 16.0, 16.0),
                    if e.dir { t.accent } else { t.text_dim },
                );
                ui.text_in(
                    &e.name,
                    Rect::new(
                        rr.x + 34.0,
                        rr.y,
                        rr.w - if e.dir { 42.0 } else { 112.0 },
                        rr.h,
                    ),
                    text::BODY,
                    FontWeight::Regular,
                    t.text,
                    false,
                );
                if !e.dir {
                    ui.text_in(
                        &human_size(e.size),
                        Rect::new(rr.x, rr.y, rr.w - space::S, rr.h),
                        text::SMALL,
                        FontWeight::Regular,
                        t.text_faint,
                        true,
                    );
                }
                if clicked {
                    p.selected = Some(i);
                    if !e.dir && p.mode == PickMode::Save {
                        p.name = e.name.clone();
                    }
                }
                if ui.input.double_clicked() && ui.is_hovered(rr) {
                    p.selected = Some(i);
                    open_now = true;
                }
            }
            ui.clip_text(None);
            // Paint over rows that scrolled outside the list's frame.
            ui.fill(Rect::new(list.x, list.y - 6.0, list.w, 6.0), 0.0, t.surface);
            ui.fill(
                Rect::new(list.x, list.bottom(), list.w, 6.0),
                0.0,
                t.surface,
            );
            ui.stroke(list, 8.0, 1.0, t.border);
            ui.scrollbar("picker/list", inner, content_h);
            if p.entries.is_empty() {
                let msg = p.error.clone().unwrap_or_else(|| "Nothing here".into());
                ui.text_center(&msg, list, text::BODY, FontWeight::Regular, t.text_faint);
            }
            if open_now {
                let is_dir = p
                    .selected
                    .and_then(|i| p.entries.get(i))
                    .is_some_and(|e| e.dir);
                if is_dir {
                    let path = p.entries[p.selected.unwrap()].path.clone();
                    p.go(path);
                } else {
                    result = p.choose();
                }
            }
            // Name field (Save).
            let mut y = list.bottom() + space::L;
            if p.mode == PickMode::Save {
                if p.first {
                    ui.mem.focus = Some(crate::ui::id("picker/name"));
                }
                ui.text_field_at(
                    "picker/name",
                    Rect::new(cx, y, cw, size::CONTROL),
                    &mut p.name,
                    "File name",
                    false,
                );
                y += size::CONTROL + space::M;
            }
            p.first = false;
            let label = match p.mode {
                PickMode::Open => "Open",
                PickMode::Save => "Save",
                PickMode::Folder => "Choose",
            };
            let ready = match p.mode {
                PickMode::Save => !p.name.trim().is_empty(),
                PickMode::Folder => true,
                PickMode::Open => p.selected.is_some(),
            };
            match ui.buttons_at(
                Rect::new(cx, y, cw, size::CONTROL),
                &[
                    ("Cancel", ButtonKind::Secondary, true),
                    (label, ButtonKind::Primary, ready),
                ],
            ) {
                Some(0) => result = Picked::Cancel,
                Some(_) => {
                    let r = p.choose();
                    if r != Picked::Nothing {
                        result = r;
                    }
                }
                None => {}
            }
            if ui.input.keys.contains(&Key::Escape) {
                result = Picked::Cancel;
            }
            if ui.input.keys.contains(&Key::Enter) && ready && result == Picked::Nothing {
                result = p.choose();
            }
            // Arrow keys move through the list.
            let n = p.entries.len();
            if n > 0 {
                if ui.input.keys.contains(&Key::Down) {
                    p.selected = Some(p.selected.map(|i| (i + 1).min(n - 1)).unwrap_or(0));
                    ui.scroll_into_view(
                        "picker/list",
                        p.selected.unwrap() as f32 * LIST_ROW,
                        LIST_ROW,
                        inner.h,
                    );
                }
                if ui.input.keys.contains(&Key::Up) {
                    p.selected = Some(p.selected.map(|i| i.saturating_sub(1)).unwrap_or(0));
                    ui.scroll_into_view(
                        "picker/list",
                        p.selected.unwrap() as f32 * LIST_ROW,
                        LIST_ROW,
                        inner.h,
                    );
                }
            }
        });
        result
    }
}
