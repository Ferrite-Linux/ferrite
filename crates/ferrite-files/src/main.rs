//! Files: Ferrite's file manager.

mod drives;
mod find;
mod navigation;
mod network;
mod preview;
mod thumbs;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Instant, SystemTime};

use ferrite_desktop::trash;
use ferrite_ui::picker::{file_glyph, human_size, places};
use ferrite_ui::theme::text;
use ferrite_ui::widgets::{LIST_ROW, TOOLBAR};
use ferrite_ui::{
    App, ButtonKind, Clip, FontWeight, Glyph, Key, MenuItem, Rect, Ui, WindowOptions, radius, size,
    space,
};

const SIDEBAR: f32 = 220.0;
const TILE: (f32, f32) = (112.0, 112.0);

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    hidden: bool,
    /// In the Trash: where it came from.
    trashed: Option<trash::Trashed>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Clone, PartialEq, Eq)]
enum Location {
    Dir(PathBuf),
    Trash,
}

enum Dialog {
    Preview(preview::Preview),
    Find(find::Find),
    Network(network::Network),
    Rename {
        path: PathBuf,
        name: String,
        first: bool,
    },
    NewFolder {
        name: String,
        first: bool,
    },
    Properties {
        path: PathBuf,
        size: Option<u64>,
        rx: Option<Receiver<u64>>,
    },
    ConfirmDelete(Vec<PathBuf>),
    ConfirmEmpty,
    OpenWith {
        path: PathBuf,
        apps: Vec<ferrite_desktop::DesktopApp>,
        always: bool,
    },
}

/// A copy or move running in the background.
struct Job {
    label: String,
    rx: Receiver<Result<usize, String>>,
}

struct Files {
    tabs: Vec<navigation::Tab>,
    active_tab: usize,
    bookmarks: Vec<PathBuf>,
    last_trash: Vec<trash::Trashed>,
    loc: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    entries: Vec<Entry>,
    selected: HashSet<PathBuf>,
    /// Last clicked item, for Shift+click ranges.
    anchor: Option<usize>,
    grid: bool,
    show_hidden: bool,
    sort: Sort,
    descending: bool,
    search: String,
    dialog: Option<Dialog>,
    message: Option<(String, bool, Instant)>,
    dir_stamp: Option<SystemTime>,
    last_check: Instant,
    thumbs: thumbs::Thumbs,
    drives: Vec<drives::Drive>,
    job: Option<Job>,
    /// Shown in screenshots instead of the real disk.
    demo: bool,
}

fn modified(meta: &std::fs::Metadata) -> Option<SystemTime> {
    meta.modified().ok()
}

fn when(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return String::new() };
    let dt: chrono::DateTime<chrono::Local> = t.into();
    let now = chrono::Local::now();
    if dt.date_naive() == now.date_naive() {
        dt.format("Today %H:%M").to_string()
    } else if (now.date_naive() - dt.date_naive()).num_days() == 1 {
        dt.format("Yesterday %H:%M").to_string()
    } else if dt.format("%Y").to_string() == now.format("%Y").to_string() {
        dt.format("%-d %b %H:%M").to_string()
    } else {
        dt.format("%-d %b %Y").to_string()
    }
}

impl Files {
    fn new(start: PathBuf) -> Self {
        let mut f = Self {
            tabs: vec![navigation::Tab::new(start.clone())],
            active_tab: 0,
            bookmarks: navigation::bookmarks(),
            last_trash: vec![],
            loc: Location::Dir(start),
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            grid: true,
            show_hidden: false,
            sort: Sort::Name,
            descending: false,
            search: String::new(),
            dialog: None,
            message: None,
            dir_stamp: None,
            last_check: Instant::now(),
            thumbs: thumbs::Thumbs::new(),
            drives: drives::list(),
            job: None,
            demo: false,
        };
        f.reload();
        f
    }

    fn dir(&self) -> Option<&Path> {
        match &self.loc {
            Location::Dir(d) => Some(d),
            Location::Trash => None,
        }
    }

    fn say(&mut self, msg: impl Into<String>, error: bool) {
        self.message = Some((msg.into(), error, Instant::now()));
    }

    fn reload(&mut self) {
        if self.demo {
            return;
        }
        let mut v = Vec::new();
        match &self.loc {
            Location::Dir(d) => {
                self.dir_stamp = std::fs::metadata(d).ok().and_then(|m| modified(&m));
                match std::fs::read_dir(d) {
                    Ok(rd) => {
                        for e in rd.flatten() {
                            let name = e.file_name().to_string_lossy().to_string();
                            let path = e.path();
                            let meta = std::fs::metadata(&path).or_else(|_| e.metadata()).ok();
                            v.push(Entry {
                                hidden: name.starts_with('.'),
                                dir: meta.as_ref().is_some_and(|m| m.is_dir()),
                                size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                                modified: meta.as_ref().and_then(modified),
                                name,
                                path,
                                trashed: None,
                            });
                        }
                    }
                    Err(e) => self.say(format!("Can't open this folder: {e}"), true),
                }
            }
            Location::Trash => {
                self.dir_stamp = std::fs::metadata(trash::dir().join("files"))
                    .ok()
                    .and_then(|m| modified(&m));
                for t in trash::list() {
                    let meta = std::fs::symlink_metadata(&t.path).ok();
                    v.push(Entry {
                        name: t
                            .original
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        path: t.path.clone(),
                        dir: meta.as_ref().is_some_and(|m| m.is_dir()),
                        size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                        modified: meta.as_ref().and_then(modified),
                        hidden: false,
                        trashed: Some(t),
                    });
                }
            }
        }
        self.entries = v;
        self.sort_entries();
        let paths: HashSet<PathBuf> = self.entries.iter().map(|e| e.path.clone()).collect();
        self.selected.retain(|p| paths.contains(p));
    }

    fn sort_entries(&mut self) {
        let sort = self.sort;
        self.entries.sort_by(|a, b| {
            let o = match sort {
                Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Sort::Size => a.size.cmp(&b.size),
                Sort::Modified => a.modified.cmp(&b.modified),
                Sort::Kind => ferrite_desktop::kind_name(&a.path, a.dir)
                    .cmp(&ferrite_desktop::kind_name(&b.path, b.dir)),
            };
            b.dir.cmp(&a.dir).then(o)
        });
        if self.descending {
            // Folders stay first.
            let split = self
                .entries
                .iter()
                .position(|e| !e.dir)
                .unwrap_or(self.entries.len());
            self.entries[..split].reverse();
            self.entries[split..].reverse();
        }
    }

    fn visible(&self) -> Vec<usize> {
        let q = self.search.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                (self.show_hidden || !e.hidden)
                    && (q.is_empty() || e.name.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn go(&mut self, loc: Location) {
        if loc == self.loc {
            return;
        }
        let old = std::mem::replace(&mut self.loc, loc);
        self.back.push(old);
        self.forward.clear();
        self.after_nav();
    }

    fn after_nav(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.search.clear();
        self.reload();
    }

    fn go_back(&mut self) {
        if let Some(l) = self.back.pop() {
            let cur = std::mem::replace(&mut self.loc, l);
            self.forward.push(cur);
            self.after_nav();
        }
    }

    fn go_forward(&mut self) {
        if let Some(l) = self.forward.pop() {
            let cur = std::mem::replace(&mut self.loc, l);
            self.back.push(cur);
            self.after_nav();
        }
    }

    fn go_up(&mut self) {
        if let Some(p) = self.dir().and_then(|d| d.parent()).map(Path::to_path_buf) {
            self.go(Location::Dir(p));
        }
    }

    fn selection(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    fn open(&mut self, path: &Path) {
        if self.loc == Location::Trash {
            self.say("Restore it from the Trash to open it", false);
            return;
        }
        if path.is_dir() {
            self.go(Location::Dir(path.to_path_buf()));
        } else if let Err(e) = ferrite_desktop::open_path(path) {
            self.say(e, true);
        }
    }

    fn trash_selected(&mut self) {
        let sel = self.selection();
        if sel.is_empty() {
            return;
        }
        let mut n = 0;
        for p in &sel {
            match trash::trash_with_receipt(p) {
                Ok(item) => {
                    if n == 0 {
                        self.last_trash.clear();
                    }
                    self.last_trash.push(item);
                    n += 1;
                }
                Err(e) => {
                    self.say(
                        format!("Couldn't move {} to the Trash: {e}", p.display()),
                        true,
                    );
                    self.reload();
                    return;
                }
            }
        }
        self.say(
            if n == 1 {
                "Moved to the Trash".to_string()
            } else {
                format!("Moved {n} items to the Trash")
            },
            false,
        );
        self.reload();
    }

    fn restore_selected(&mut self) {
        let items: Vec<trash::Trashed> = self
            .entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .filter_map(|e| e.trashed.clone())
            .collect();
        let mut n = 0;
        for t in &items {
            match trash::restore(t) {
                Ok(_) => n += 1,
                Err(e) => self.say(
                    format!("Couldn't restore {}: {e}", t.original.display()),
                    true,
                ),
            }
        }
        if n > 0 {
            self.say(
                format!("Restored {n} item{}", if n == 1 { "" } else { "s" }),
                false,
            );
        }
        self.reload();
    }

    fn paste(&mut self, uris: &[String], cut: bool) {
        let Some(dest) = self.dir().map(Path::to_path_buf) else {
            return;
        };
        let paths: Vec<PathBuf> = uris
            .iter()
            .filter_map(|u| ferrite_desktop::uri_to_path(u))
            .collect();
        if paths.is_empty() || self.job.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let label = format!(
            "{} {} item{}",
            if cut { "Moving" } else { "Copying" },
            paths.len(),
            if paths.len() == 1 { "" } else { "s" }
        );
        std::thread::spawn(move || {
            let mut n = 0;
            for p in paths {
                let Some(name) = p.file_name() else { continue };
                let name = name.to_string_lossy().to_string();
                if cut && p.parent() == Some(&dest) {
                    continue;
                }
                let to = ferrite_desktop::unique_name(&dest, &name);
                if to.starts_with(&p) {
                    let _ = tx.send(Err("Can't put a folder inside itself".into()));
                    return;
                }
                let r = if cut {
                    ferrite_desktop::move_path(&p, &to)
                } else {
                    ferrite_desktop::copy_recursive(&p, &to)
                };
                if let Err(e) = r {
                    let _ = tx.send(Err(format!("{name}: {e}")));
                    return;
                }
                n += 1;
            }
            let _ = tx.send(Ok(n));
        });
        self.job = Some(Job { label, rx });
    }

    fn breadcrumbs(&self) -> Vec<(String, PathBuf)> {
        let Some(dir) = self.dir() else {
            return vec![("Trash".into(), PathBuf::new())];
        };
        let home = ferrite_ui::picker::home();
        let (mut base, rest, root_label) = if dir.starts_with(&home) {
            (
                home.clone(),
                dir.strip_prefix(&home).unwrap().to_path_buf(),
                "Home".to_string(),
            )
        } else {
            (
                PathBuf::from("/"),
                dir.strip_prefix("/").unwrap_or(dir).to_path_buf(),
                "Computer".to_string(),
            )
        };
        let mut v = vec![(root_label, base.clone())];
        for c in rest.components() {
            base.push(c);
            v.push((c.as_os_str().to_string_lossy().to_string(), base.clone()));
        }
        v
    }
}

impl App for Files {
    fn title(&self) -> Option<String> {
        Some(match &self.loc {
            Location::Trash => "Trash".into(),
            Location::Dir(d) => d
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Computer".into()),
        })
    }

    fn poll(&mut self) -> bool {
        let mut redraw = self.thumbs.poll();
        if let Some(Dialog::Network(n)) = &mut self.dialog {
            redraw |= n.poll();
        }
        if let Some(Dialog::Find(find)) = &mut self.dialog {
            redraw |= find.poll();
        }
        if let Some(Dialog::Preview(preview)) = &mut self.dialog {
            redraw |= preview.poll();
        }
        if let Some(job) = &self.job
            && let Ok(r) = job.rx.try_recv()
        {
            match r {
                Ok(n) => self.say(
                    format!("Done: {n} item{}", if n == 1 { "" } else { "s" }),
                    false,
                ),
                Err(e) => self.say(e, true),
            }
            self.job = None;
            self.reload();
            redraw = true;
        }
        if let Some(Dialog::Properties {
            size, rx: Some(rx), ..
        }) = &mut self.dialog
            && let Ok(n) = rx.try_recv()
        {
            *size = Some(n);
            redraw = true;
        }
        // Watch the folder (and the drives) about once a second.
        if self.last_check.elapsed().as_millis() > 900 && !self.demo {
            self.last_check = Instant::now();
            let stamp = match &self.loc {
                Location::Dir(d) => std::fs::metadata(d).ok().and_then(|m| modified(&m)),
                Location::Trash => std::fs::metadata(trash::dir().join("files"))
                    .ok()
                    .and_then(|m| modified(&m)),
            };
            if stamp != self.dir_stamp {
                self.reload();
                redraw = true;
            }
            let d = drives::list();
            if d.iter()
                .map(|d| (&d.device, &d.mount))
                .ne(self.drives.iter().map(|d| (&d.device, &d.mount)))
            {
                self.drives = d;
                redraw = true;
            }
        }
        if self
            .message
            .as_ref()
            .is_some_and(|m| m.2.elapsed().as_secs() >= 4)
        {
            self.message = None;
            redraw = true;
        }
        redraw || self.job.is_some()
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let top = if self.tabs.len() > 1 {
            TOOLBAR + 36.
        } else {
            TOOLBAR
        };
        let content = Rect::new(SIDEBAR, top, w - SIDEBAR, h - top - 28.0);

        // Open after drawing dialogs so the initial Space cannot also close it.
        let preview = self.dialog.is_none()
            && !ui.overlay_open()
            && ui.input.text == " "
            && ui.mem.focus != Some(ferrite_ui::ui::id("search"));
        // ---- keyboard ----
        if !ui.overlay_open() && self.dialog.is_none() {
            let typing = ui.mem.focus == Some(ferrite_ui::ui::id("search"));
            if ui.input.ctrl('t') {
                self.new_tab(ui);
            }
            if ui.input.mods.ctrl && (ui.input.key(Key::Tab) || ui.input.key(Key::ShiftTab)) {
                let step = if ui.input.mods.shift || ui.input.key(Key::ShiftTab) {
                    self.tabs.len() - 1
                } else {
                    1
                };
                let index = (self.active_tab + step) % self.tabs.len();
                self.tab_event(ui, ferrite_ui::TabEvent::Select(index));
            }
            if ui.input.ctrl('w') {
                self.tab_event(ui, ferrite_ui::TabEvent::Close(self.active_tab));
            }
            if ui.input.ctrl('d') {
                self.toggle_bookmark();
            }
            if ui.input.ctrl('z') && !typing && !self.last_trash.is_empty() {
                self.undo_trash();
            }
            let k = |k: Key| ui.input.key(k);
            if k(Key::Backspace) && !typing
                || ui.input.keys.contains(&Key::Left) && ui.input.mods.alt
            {
                self.go_back();
            }
            if k(Key::F5) {
                self.reload();
            }
            if ui.input.keys.contains(&Key::Up) && ui.input.mods.alt {
                self.go_up();
            }
            if ui.input.ctrl('h') {
                self.show_hidden = !self.show_hidden;
            }
            if ui.input.ctrl('f') && ui.input.mods.shift {
                self.find_files();
            } else if ui.input.ctrl('l') || ui.input.ctrl('f') {
                ui.mem.focus = Some(ferrite_ui::ui::id("search"));
            }
            if !typing {
                if ui.input.ctrl('a') {
                    self.selected = self
                        .visible()
                        .iter()
                        .map(|&i| self.entries[i].path.clone())
                        .collect();
                }
                if ui.input.ctrl('c') || ui.input.ctrl('x') {
                    let sel = self.selection();
                    if !sel.is_empty() && self.loc != Location::Trash {
                        ui.mem.clipboard_out = Some(Clip::Files {
                            paths: sel,
                            cut: ui.input.ctrl('x'),
                        });
                        self.say(
                            if ui.input.ctrl('x') {
                                "Cut — paste to move"
                            } else {
                                "Copied"
                            },
                            false,
                        );
                    }
                }
                if let Some(p) = ui.input.paste.clone()
                    && !p.uris.is_empty()
                {
                    self.paste(&p.uris, p.cut);
                }
                if k(Key::Delete) {
                    if self.loc == Location::Trash || ui.input.mods.shift {
                        let sel = self.selection();
                        if !sel.is_empty() {
                            self.dialog = Some(Dialog::ConfirmDelete(sel));
                        }
                    } else {
                        self.trash_selected();
                    }
                }
                if k(Key::F2)
                    && let Some(p) = self.selection().first()
                {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    self.dialog = Some(Dialog::Rename {
                        path: p.clone(),
                        name,
                        first: true,
                    });
                }
                if ui.input.ctrl('n') && ui.input.mods.shift && self.dir().is_some() {
                    self.dialog = Some(Dialog::NewFolder {
                        name: "New folder".into(),
                        first: true,
                    });
                }
                if k(Key::Enter) {
                    let sel = self.selection();
                    if sel.len() == 1 {
                        self.open(&sel[0]);
                    }
                }
                // Arrow keys move the selection.
                let cols = if self.grid {
                    ((content.w - 2.0 * space::L) / TILE.0).floor().max(1.0) as isize
                } else {
                    1
                };
                let step = [
                    (Key::Right, 1),
                    (Key::Left, -1),
                    (Key::Down, cols),
                    (Key::Up, -cols),
                ]
                .into_iter()
                .find(|(key, _)| ui.input.key(*key) && !(ui.input.mods.alt))
                .map(|(_, s)| s);
                if let Some((step, vis)) = step
                    .map(|step| (step, self.visible()))
                    .filter(|(_, vis)| !vis.is_empty())
                {
                    let cur = self.anchor.and_then(|a| vis.iter().position(|&i| i == a));
                    let next = match cur {
                        Some(c) => (c as isize + step).clamp(0, vis.len() as isize - 1) as usize,
                        None => 0,
                    };
                    self.selected = [self.entries[vis[next]].path.clone()].into();
                    self.anchor = Some(vis[next]);
                    let (top, ih) = if self.grid {
                        ((next as isize / cols) as f32 * TILE.1, TILE.1)
                    } else {
                        (next as f32 * LIST_ROW, LIST_ROW)
                    };
                    ui.scroll_into_view("files", top, ih + space::L, content.h - 40.0);
                }
            }
            if k(Key::Escape) {
                if !self.search.is_empty() {
                    self.search.clear();
                } else {
                    self.selected.clear();
                }
            }
        }

        // ---- content ----
        let count = self.draw_content(ui, content);

        if self.tabs.len() > 1 {
            self.draw_tabs(ui, Rect::new(SIDEBAR, TOOLBAR, w - SIDEBAR, 36.));
        }
        // ---- toolbar ----
        let tb = Rect::new(SIDEBAR, 0.0, w - SIDEBAR, TOOLBAR);
        ui.toolbar(tb);
        let b = ferrite_ui::widgets::ICON_BUTTON;
        let by = (TOOLBAR - b) / 2.0;
        let mut x = tb.x + space::S;
        if ui.icon_button(
            "back",
            Glyph::ChevronLeft,
            Rect::new(x, by, b, b),
            false,
            !self.back.is_empty(),
        ) {
            self.go_back();
        }
        x += b + 2.0;
        if ui.icon_button(
            "fwd",
            Glyph::ChevronRight,
            Rect::new(x, by, b, b),
            false,
            !self.forward.is_empty(),
        ) {
            self.go_forward();
        }
        x += b + space::S;
        // Breadcrumbs.
        let search_w = 220.0;
        let right_x = w - space::S - 2.0 * (b + 2.0) - search_w - space::S;
        let crumbs = self.breadcrumbs();
        let widths: Vec<f32> = crumbs
            .iter()
            .map(|(n, _)| ui.measure(n, text::BODY, FontWeight::Medium).0 + 2.0 * space::S)
            .collect();
        let sep = 14.0;
        // Keep the last crumbs that fit.
        let mut start = 0;
        while start + 1 < crumbs.len()
            && widths[start..].iter().sum::<f32>() + sep * (crumbs.len() - start) as f32
                > right_x - x
        {
            start += 1;
        }
        for (i, (name, path)) in crumbs.iter().enumerate().skip(start) {
            let r = Rect::new(x, by, widths[i], b);
            let last = i + 1 == crumbs.len();
            let (hovered, clicked) = ui.interact_at(&format!("crumb:{i}"), r);
            if hovered && !last {
                ui.fill(r, radius::M, t.surface_hover);
            }
            ui.text_in(
                name,
                Rect::new(r.x + space::S, r.y, r.w - space::S, r.h),
                text::BODY,
                if last {
                    FontWeight::Semibold
                } else {
                    FontWeight::Medium
                },
                if last { t.text } else { t.text_dim },
                false,
            );
            if clicked && !last && !path.as_os_str().is_empty() {
                self.go(Location::Dir(path.clone()));
            }
            x += widths[i];
            if !last {
                ui.glyph(
                    Glyph::ChevronRight,
                    Rect::new(x, by + 9.0, sep, sep),
                    t.text_faint,
                );
                x += sep;
            }
        }
        let mut rx = w - space::S - b;
        if ui.icon_button("menu", Glyph::More, Rect::new(rx, by, b, b), false, true) {
            ui.open_menu("view", Some((rx - 160.0, TOOLBAR - 4.0)));
        }
        rx -= b + 2.0;
        if ui.icon_button(
            "view",
            if self.grid { Glyph::List } else { Glyph::Grid },
            Rect::new(rx, by, b, b),
            false,
            true,
        ) {
            self.grid = !self.grid;
        }
        rx -= search_w + space::S;
        ui.search_field(
            "search",
            Rect::new(rx, by, search_w, b),
            &mut self.search,
            "Search this folder",
        );

        // ---- sidebar ----
        self.draw_sidebar(ui, Rect::new(0.0, 0.0, SIDEBAR, h));

        // ---- status bar ----
        let n_sel = self.selected.len();
        let left = if let Some(job) = &self.job {
            format!("{}…", job.label)
        } else if n_sel > 0 {
            let bytes: u64 = self
                .entries
                .iter()
                .filter(|e| self.selected.contains(&e.path) && !e.dir)
                .map(|e| e.size)
                .sum();
            format!(
                "{n_sel} selected{}",
                if bytes > 0 {
                    format!(" · {}", human_size(bytes))
                } else {
                    String::new()
                }
            )
        } else {
            format!("{} item{}", count, if count == 1 { "" } else { "s" })
        };
        let right = match self.dir() {
            Some(d) => free_space(d)
                .map(|f| format!("{} free", human_size(f)))
                .unwrap_or_default(),
            None => String::new(),
        };
        ui.status_bar(
            Rect::new(SIDEBAR, h - 28.0, w - SIDEBAR, 28.0),
            &left,
            &right,
        );

        // ---- menus and dialogs ----
        self.menus(ui);
        self.dialogs(ui);
        if preview
            && self.dialog.is_none()
            && let [path] = self.selection().as_slice()
            && path.is_file()
        {
            self.dialog = Some(Dialog::Preview(preview::Preview::new(path.clone())));
        }
        if let Some((m, err, _)) = &self.message {
            ui.banner(m, *err);
        }
    }
}

fn free_space(p: &Path) -> Option<u64> {
    // statvfs via `df` keeps us free of libc bindings.
    let out = std::process::Command::new("df")
        .args(["--output=avail", "-B1"])
        .arg(p)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .nth(1)?
        .trim()
        .parse()
        .ok()
}

impl Files {
    fn draw_sidebar(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        ui.fill(r, 0.0, t.chrome);
        ui.fill(Rect::new(r.right() - 1.0, 0.0, 1.0, r.h), 0.0, t.separator);
        let sidebar_h = space::M
            + 44.
            + (places().len() + self.bookmarks.len() + self.drives.len() + 3) as f32 * 36.
            + space::M
            + 24.
            + if self.bookmarks.is_empty() { 0. } else { 24. };
        let mut y = space::M - ui.scroll_update("places", r, sidebar_h);
        let ix = space::S;
        let iw = r.w - 2.0 * space::S;
        ui.text_in(
            "Files",
            Rect::new(ix + space::M, y, iw, 32.0),
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
            false,
        );
        y += 44.0;
        let cur = self.dir().map(Path::to_path_buf);
        for (label, g, path) in places() {
            if ui.sidebar_item(
                &format!("place:{label}"),
                g,
                &label,
                Rect::new(ix, y, iw, 34.0),
                cur.as_ref() == Some(&path),
            ) {
                self.go(Location::Dir(path));
            }
            y += 36.0;
        }
        if ui.sidebar_item(
            "network",
            Glyph::Wifi,
            "Network",
            Rect::new(ix, y, iw, 34.),
            false,
        ) {
            self.dialog = Some(Dialog::Network(network::Network::new()));
        }
        y += 36.;
        if ui.sidebar_item(
            "place:trash",
            Glyph::Trash,
            "Trash",
            Rect::new(ix, y, iw, 34.0),
            self.loc == Location::Trash,
        ) {
            self.go(Location::Trash);
        }
        y += 36.0 + space::M;
        if !self.bookmarks.is_empty() {
            ui.sidebar_heading("Bookmarks", Rect::new(ix, y, iw, 20.));
            y += 24.;
            for (i, path) in self.bookmarks.clone().into_iter().enumerate() {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                if ui.sidebar_item(
                    &format!("bookmark{i}"),
                    Glyph::Star,
                    &name,
                    Rect::new(ix, y, iw, 34.),
                    cur.as_ref() == Some(&path),
                ) {
                    self.go(Location::Dir(path));
                }
                y += 36.;
            }
        }
        ui.sidebar_heading("Devices", Rect::new(ix, y, iw, 20.0));
        y += 24.0;
        if ui.sidebar_item(
            "place:/",
            Glyph::Disk,
            "Computer",
            Rect::new(ix, y, iw, 34.0),
            cur.as_deref() == Some(Path::new("/")),
        ) {
            self.go(Location::Dir("/".into()));
        }
        y += 36.0;
        for d in self.drives.clone() {
            let rr = Rect::new(ix, y, iw, 34.0);
            let selected = d
                .mount
                .as_ref()
                .is_some_and(|m| cur.as_ref().is_some_and(|c| c.starts_with(m)));
            if ui.sidebar_item(
                &format!("drive:{}", d.device),
                Glyph::Usb,
                &d.label,
                Rect::new(rr.x, rr.y, rr.w - 30.0, rr.h),
                selected,
            ) {
                match &d.mount {
                    Some(m) => self.go(Location::Dir(m.clone())),
                    None => match drives::mount(&d.device) {
                        Ok(m) => {
                            self.drives = drives::list();
                            self.go(Location::Dir(m));
                        }
                        Err(e) => self.say(e, true),
                    },
                }
            }
            if d.mount.is_some()
                && ui.icon_button(
                    &format!("eject:{}", d.device),
                    Glyph::Eject,
                    Rect::new(rr.right() - 30.0, rr.y + 3.0, 28.0, 28.0),
                    false,
                    true,
                )
            {
                if cur
                    .as_ref()
                    .is_some_and(|c| d.mount.as_ref().is_some_and(|m| c.starts_with(m)))
                {
                    self.go(Location::Dir(ferrite_ui::picker::home()));
                }
                match drives::eject(&d) {
                    Ok(()) => self.say(format!("{} can be removed", d.label), false),
                    Err(e) => self.say(e, true),
                }
                self.drives = drives::list();
            }
            y += 36.0;
        }
    }

    fn draw_content(&mut self, ui: &mut Ui, r: Rect) -> usize {
        let t = ui.theme.clone();
        ui.fill(r, 0.0, t.bg);
        if self.loc == Location::Trash && !self.entries.is_empty() {
            // A bar with the Trash's actions.
            let bar = Rect::new(r.x, r.y, r.w, 44.0);
            ui.fill(bar, 0.0, t.surface);
            ui.text_in(
                "Items in the Trash are deleted when you empty it.",
                Rect::new(bar.x + space::L, bar.y, bar.w, bar.h),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            let bw = ui.button_width("Empty Trash");
            if ui.button_at(
                "Empty Trash",
                Rect::new(bar.right() - space::L - bw, bar.y + 8.0, bw, 28.0),
                ButtonKind::Danger,
                true,
            ) {
                self.dialog = Some(Dialog::ConfirmEmpty);
            }
            let rw = ui.button_width("Restore");
            if ui.button_at(
                "Restore",
                Rect::new(
                    bar.right() - space::L - bw - space::S - rw,
                    bar.y + 8.0,
                    rw,
                    28.0,
                ),
                ButtonKind::Secondary,
                !self.selected.is_empty(),
            ) {
                self.restore_selected();
            }
        }
        let top_pad = if self.loc == Location::Trash && !self.entries.is_empty() {
            44.0
        } else {
            0.0
        };
        let view = Rect::new(r.x, r.y + top_pad, r.w, r.h - top_pad);
        // Keyboard navigation and Trash actions can both replace the entries.
        let vis = self.visible();
        if vis.is_empty() {
            let (title, detail) = if !self.search.is_empty() {
                ("No matches", "Nothing in this folder has that in its name.")
            } else if self.loc == Location::Trash {
                (
                    "The Trash is empty",
                    "Things you delete wait here until you empty it.",
                )
            } else {
                (
                    "This folder is empty",
                    "Paste or drop files here, or make a new folder.",
                )
            };
            ui.scope(view.shrink(space::XXL), |ui| ui.empty_state(title, detail));
            self.background_clicks(ui, view);
            return 0;
        }
        let pad = space::L;
        let mut clicked_item = false;
        // Keep indices valid until the last row or tile has been drawn.
        let mut open = None;
        if self.grid {
            let cols = ((view.w - 2.0 * pad) / TILE.0).floor().max(1.0) as usize;
            let cw = (view.w - 2.0 * pad) / cols as f32;
            let rows = vis.len().div_ceil(cols);
            let content_h = rows as f32 * TILE.1 + 2.0 * pad;
            let off = ui.scroll_update("files", view, content_h);
            ui.clip_text(Some(view));
            for (n, &i) in vis.iter().enumerate() {
                let (row, col) = (n / cols, n % cols);
                let cell = Rect::new(
                    view.x + pad + col as f32 * cw,
                    view.y + pad + row as f32 * TILE.1 - off,
                    cw,
                    TILE.1,
                );
                if cell.bottom() < view.y || cell.y > view.bottom() {
                    continue;
                }
                let tile = Rect::new(
                    cell.x + (cw - TILE.0 + 8.0) / 2.0,
                    cell.y,
                    TILE.0 - 8.0,
                    TILE.1 - 8.0,
                );
                clicked_item |= self.item(ui, i, tile, true, &mut open);
            }
            ui.clip_text(None);
            ui.scrollbar("files", view, content_h);
        } else {
            // Column header.
            let hdr = Rect::new(view.x, view.y, view.w, 30.0);
            let list = Rect::new(view.x, hdr.bottom(), view.w, view.h - 30.0);
            let content_h = vis.len() as f32 * LIST_ROW + pad;
            let off = ui.scroll_update("files", list, content_h);
            ui.clip_text(Some(list));
            for (n, &i) in vis.iter().enumerate() {
                let rr = Rect::new(
                    view.x + space::S,
                    list.y + space::XS + n as f32 * LIST_ROW - off,
                    view.w - 2.0 * space::S - 6.0,
                    LIST_ROW,
                );
                if rr.bottom() < list.y || rr.y > list.bottom() {
                    continue;
                }
                clicked_item |= self.item(ui, i, rr, false, &mut open);
            }
            ui.clip_text(None);
            ui.fill(hdr, 0.0, t.bg);
            ui.fill(
                Rect::new(hdr.x, hdr.bottom() - 1.0, hdr.w, 1.0),
                0.0,
                t.separator,
            );
            let cols = self.columns(hdr);
            for (label, sort, cr) in cols {
                let (hov, clk) = ui.interact_at(&format!("col:{label}"), cr);
                let on = self.sort == sort;
                ui.text_in(
                    label,
                    Rect::new(cr.x + space::S, cr.y, cr.w, cr.h),
                    text::CAPTION,
                    FontWeight::Semibold,
                    if on || hov { t.text } else { t.text_dim },
                    false,
                );
                if on {
                    let lw = ui.measure(label, text::CAPTION, FontWeight::Semibold).0;
                    ui.glyph(
                        if self.descending {
                            Glyph::ChevronDown
                        } else {
                            Glyph::ArrowUp
                        },
                        Rect::new(cr.x + space::S + lw + 4.0, cr.y + 9.0, 12.0, 12.0),
                        t.text_dim,
                    );
                }
                if clk {
                    if on {
                        self.descending = !self.descending;
                    } else {
                        self.sort = sort;
                        self.descending = false;
                    }
                    self.sort_entries();
                }
            }
            ui.scrollbar("files", list, content_h);
        }
        if let Some(path) = open {
            self.open(&path);
        } else if !clicked_item {
            self.background_clicks(ui, view);
        }
        vis.len()
    }

    fn columns(&self, r: Rect) -> Vec<(&'static str, Sort, Rect)> {
        let size_w = 100.0;
        let kind_w = 140.0;
        let date_w = 150.0;
        let name_w = r.w - size_w - kind_w - date_w - 2.0 * space::S;
        let x = r.x + space::S;
        vec![
            ("Name", Sort::Name, Rect::new(x, r.y, name_w, r.h)),
            ("Size", Sort::Size, Rect::new(x + name_w, r.y, size_w, r.h)),
            (
                "Kind",
                Sort::Kind,
                Rect::new(x + name_w + size_w, r.y, kind_w, r.h),
            ),
            (
                "Modified",
                Sort::Modified,
                Rect::new(x + name_w + size_w + kind_w, r.y, date_w, r.h),
            ),
        ]
    }

    /// Clicks on empty space: clear the selection; right-click: folder menu.
    fn background_clicks(&mut self, ui: &mut Ui, view: Rect) {
        if ui.is_hovered(view) {
            if ui.input.pressed && !ui.input.mods.ctrl && !ui.input.mods.shift {
                self.selected.clear();
                self.anchor = None;
            }
            if ui.input.secondary {
                self.selected.clear();
                ui.open_menu("folder", None);
            }
        }
    }

    /// One file, as a tile or a list row. Returns true if the pointer acted on it.
    fn item(
        &mut self,
        ui: &mut Ui,
        i: usize,
        r: Rect,
        tile: bool,
        open: &mut Option<PathBuf>,
    ) -> bool {
        let t = ui.theme.clone();
        let e = self.entries[i].clone();
        let selected = self.selected.contains(&e.path);
        let (hovered, clicked) = ui.list_item(&format!("item:{}", e.path.display()), r, selected);
        let _ = clicked;
        let mut acted = false;
        if hovered && ui.input.pressed {
            acted = true;
            let m = ui.input.mods;
            if m.ctrl {
                if !self.selected.remove(&e.path) {
                    self.selected.insert(e.path.clone());
                }
                self.anchor = Some(i);
            } else if m.shift && self.anchor.is_some() {
                let vis = self.visible();
                let a = vis
                    .iter()
                    .position(|&x| Some(x) == self.anchor)
                    .unwrap_or(0);
                let b = vis.iter().position(|&x| x == i).unwrap_or(0);
                let (lo, hi) = (a.min(b), a.max(b));
                self.selected = vis[lo..=hi]
                    .iter()
                    .map(|&x| self.entries[x].path.clone())
                    .collect();
            } else {
                if !selected {
                    self.selected = [e.path.clone()].into();
                }
                self.anchor = Some(i);
            }
            if ui.input.double_clicked() {
                *open = Some(e.path.clone());
            }
        }
        if hovered && ui.input.secondary {
            acted = true;
            if !selected {
                self.selected = [e.path.clone()].into();
                self.anchor = Some(i);
            }
            ui.open_menu("item", None);
        }
        let dim = e.hidden;
        let name_color = if dim { t.text_dim } else { t.text };
        let g = file_glyph(&e.path, e.dir);
        let thumb = if !e.dir && g == Glyph::Image {
            self.thumbs.get(&e.path, e.modified).cloned()
        } else {
            None
        };
        if tile {
            let icon = Rect::new(r.x + (r.w - 56.0) / 2.0, r.y + 10.0, 56.0, 56.0);
            match &thumb {
                Some(img) => {
                    let fr = img.fit(icon);
                    ui.image(img, fr);
                    ui.stroke(fr, 2.0, 1.0, t.border);
                }
                None => self.big_icon(ui, &e, icon),
            }
            let name = Rect::new(r.x + 4.0, icon.bottom() + 8.0, r.w - 8.0, 32.0);
            let shown = middle_ellipsis(ui, &e.name, name.w);
            let (nw, _) = ui.measure(&shown, text::SMALL, FontWeight::Regular);
            ui.draw_text(
                &shown,
                name.x + (name.w - nw) / 2.0,
                name.y,
                text::SMALL,
                FontWeight::Regular,
                name_color,
            );
        } else {
            let hdr = Rect::new(r.x - space::S, r.y, r.w + 2.0 * space::S + 6.0, r.h);
            let cols = self.columns(hdr);
            let gs = 18.0;
            let ir = Rect::new(r.x + space::S, r.y + (r.h - gs) / 2.0, gs, gs);
            match &thumb {
                Some(img) => {
                    let fr = img.fit(ir);
                    ui.image(img, fr);
                }
                None => {
                    let c = if e.dir {
                        folder_hue(&e.path).map_or(t.accent, |(h, _)| h.color())
                    } else {
                        ferrite_ui::widgets::glyph_hue(g).map_or(t.text_dim, |h| h.color())
                    };
                    ui.glyph(g, ir, c)
                }
            }
            let nr = cols[0].2;
            ui.text_in(
                &e.name,
                Rect::new(r.x + 36.0, r.y, nr.w - 40.0, r.h),
                text::BODY,
                FontWeight::Regular,
                name_color,
                false,
            );
            let size = if e.dir {
                String::new()
            } else {
                human_size(e.size)
            };
            ui.text_in(
                &size,
                Rect::new(cols[1].2.x + space::S, r.y, cols[1].2.w, r.h),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            let kind = ferrite_desktop::kind_name(&e.path, e.dir);
            ui.text_in(
                &kind,
                Rect::new(cols[2].2.x + space::S, r.y, cols[2].2.w - space::S, r.h),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            let date = match &e.trashed {
                Some(tr) => tr.deleted.clone(),
                None => when(e.modified),
            };
            ui.text_in(
                &date,
                Rect::new(cols[3].2.x + space::S, r.y, cols[3].2.w, r.h),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
        }
        acted
    }

    /// A large file icon: a folder or a page with the type's glyph.
    fn big_icon(&self, ui: &mut Ui, e: &Entry, r: Rect) {
        let t = ui.theme.clone();
        if e.dir {
            // Folder: back flap, front panel. Well-known folders have their
            // own colour and emblem; the rest are in the accent colour.
            let (color, emblem) = match folder_hue(&e.path) {
                Some((h, g)) => (h.color(), Some(g)),
                None => (t.accent, None),
            };
            let back = Rect::new(r.x + 2.0, r.y + 8.0, r.w - 4.0, r.h - 14.0);
            let dark = color.mix(ferrite_ui::Color::hex(0), 0.28);
            ui.fill(
                Rect::new(back.x, back.y - 5.0, back.w * 0.42, 12.0),
                4.0,
                dark,
            );
            ui.fill(back, 6.0, dark);
            let front = Rect::new(back.x, back.y + 8.0, back.w, back.h - 8.0);
            ferrite_ui::canvas::fill_rect_gradient(
                ui.pix,
                front,
                6.0,
                color.mix(ferrite_ui::Color::hex(0xffffff), 0.12),
                color,
            );
            ui.fill(
                Rect::new(front.x + 3.0, front.y, front.w - 6.0, 1.0),
                0.0,
                ferrite_ui::Color::hex(0xffffff).with_alpha(70),
            );
            if let Some(g) = emblem {
                let es = (front.h * 0.42).round();
                ui.glyph(
                    g,
                    front.center(es, es),
                    ferrite_ui::Color::hex(0xffffff).with_alpha(220),
                );
            }
            return;
        }
        let page = Rect::new(r.x + 9.0, r.y + 2.0, r.w - 18.0, r.h - 4.0);
        ui.fill(page, 5.0, t.surface_active);
        ui.stroke(page, 5.0, 1.0, t.border.mix(t.text, 0.1));
        let g = file_glyph(&e.path, false);
        let kind = ferrite_ui::widgets::glyph_hue(g).map(|h| h.color());
        ui.glyph(g, page.center(22.0, 22.0), kind.unwrap_or(t.text_dim));
        let ext = e
            .path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_uppercase();
        if !ext.is_empty() && ext.len() <= 5 {
            let (ew, _) = ui.measure(&ext, 9.0, FontWeight::Bold);
            let tag = Rect::new(
                page.x + (page.w - ew - 8.0) / 2.0,
                page.bottom() - 14.0,
                ew + 8.0,
                11.0,
            );
            ui.fill(tag, 3.0, kind.unwrap_or(t.accent));
            ui.draw_text(
                &ext,
                tag.x + 4.0,
                tag.y - 1.0,
                9.0,
                FontWeight::Bold,
                ferrite_ui::Color::hex(0xffffff),
            );
        }
    }

    fn menus(&mut self, ui: &mut Ui) {
        let sel = self.selection();
        let in_trash = self.loc == Location::Trash;
        if ui.menu_open("item") {
            let one = sel.len() == 1;
            let dir_sel = one && sel[0].is_dir();
            let items = if in_trash {
                vec![
                    MenuItem::new("Restore").glyph(Glyph::Undo),
                    MenuItem::new("Delete forever")
                        .glyph(Glyph::Trash)
                        .danger()
                        .separator(),
                ]
            } else {
                vec![
                    MenuItem::new("Open")
                        .glyph(if dir_sel {
                            Glyph::FolderOpen
                        } else {
                            Glyph::ArrowRight
                        })
                        .enabled(one),
                    MenuItem::new("Open with…").enabled(one && !dir_sel),
                    MenuItem::new("Copy")
                        .glyph(Glyph::Copy)
                        .shortcut("Ctrl+C")
                        .separator(),
                    MenuItem::new("Cut").glyph(Glyph::Cut).shortcut("Ctrl+X"),
                    MenuItem::new("Rename…")
                        .glyph(Glyph::Pencil)
                        .shortcut("F2")
                        .enabled(one),
                    MenuItem::new("Compress…").glyph(Glyph::Archive),
                    MenuItem::new("Extract here")
                        .glyph(Glyph::Extract)
                        .enabled(one && is_archive(&sel[0])),
                    MenuItem::new("Copy path").separator(),
                    MenuItem::new("Properties").glyph(Glyph::Info).enabled(one),
                    MenuItem::new("Move to Trash")
                        .glyph(Glyph::Trash)
                        .shortcut("Delete")
                        .danger()
                        .separator(),
                ]
            };
            if let Some(i) = ui.menu("item", &items) {
                if in_trash {
                    match i {
                        0 => self.restore_selected(),
                        _ => self.dialog = Some(Dialog::ConfirmDelete(sel.clone())),
                    }
                } else {
                    match i {
                        0 => self.open(&sel[0]),
                        1 => {
                            let mime = ferrite_desktop::mime_type(&sel[0]);
                            let mut apps = ferrite_desktop::apps_for(&mime);
                            if apps.is_empty() {
                                apps = ferrite_desktop::apps::all_apps()
                                    .into_iter()
                                    .filter(|a| !a.mime_types.is_empty())
                                    .collect();
                            }
                            self.dialog = Some(Dialog::OpenWith {
                                path: sel[0].clone(),
                                apps,
                                always: false,
                            });
                        }
                        2 | 3 => {
                            ui.mem.clipboard_out = Some(Clip::Files {
                                paths: sel.clone(),
                                cut: i == 3,
                            });
                            self.say(
                                if i == 3 {
                                    "Cut — paste to move"
                                } else {
                                    "Copied"
                                },
                                false,
                            );
                        }
                        4 => {
                            let name = sel[0]
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            self.dialog = Some(Dialog::Rename {
                                path: sel[0].clone(),
                                name,
                                first: true,
                            });
                        }
                        5 => {
                            let args: Vec<String> = std::iter::once("--compress".to_string())
                                .chain(sel.iter().map(|p| p.to_string_lossy().to_string()))
                                .collect();
                            if let Err(e) =
                                ferrite_desktop::apps::spawn_detached("ferrite-archives", &args)
                            {
                                self.say(format!("Couldn't start Archives: {e}"), true);
                            }
                        }
                        6 => {
                            let args = vec![
                                "--extract-here".to_string(),
                                sel[0].to_string_lossy().to_string(),
                            ];
                            if let Err(e) =
                                ferrite_desktop::apps::spawn_detached("ferrite-archives", &args)
                            {
                                self.say(format!("Couldn't start Archives: {e}"), true);
                            }
                        }
                        7 => {
                            ui.mem.clipboard_out = Some(Clip::Text(
                                sel.iter()
                                    .map(|p| p.to_string_lossy().to_string())
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            ));
                            self.say("Path copied", false);
                        }
                        8 => {
                            let (tx, rx) = channel();
                            let p = sel[0].clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(ferrite_desktop::disk_usage(&p));
                            });
                            self.dialog = Some(Dialog::Properties {
                                path: sel[0].clone(),
                                size: None,
                                rx: Some(rx),
                            });
                        }
                        _ => self.trash_selected(),
                    }
                }
            }
        }
        if ui.menu_open("folder") {
            let items = if in_trash {
                vec![
                    MenuItem::new("Empty Trash")
                        .glyph(Glyph::Trash)
                        .danger()
                        .enabled(!self.entries.is_empty()),
                ]
            } else {
                vec![
                    MenuItem::new("New folder…")
                        .glyph(Glyph::Folder)
                        .shortcut("Shift+Ctrl+N"),
                    MenuItem::new("Paste")
                        .glyph(Glyph::Paste)
                        .shortcut("Ctrl+V"),
                    MenuItem::new("Open terminal here")
                        .glyph(Glyph::Code)
                        .separator(),
                    MenuItem::new(if self.show_hidden {
                        "Hide hidden files"
                    } else {
                        "Show hidden files"
                    })
                    .shortcut("Ctrl+H"),
                ]
            };
            if let Some(i) = ui.menu("folder", &items) {
                if in_trash {
                    self.dialog = Some(Dialog::ConfirmEmpty);
                } else {
                    match i {
                        0 => {
                            self.dialog = Some(Dialog::NewFolder {
                                name: "New folder".into(),
                                first: true,
                            })
                        }
                        1 => ui.mem.paste_request = true,
                        2 => {
                            if let Some(d) = self.dir() {
                                let args = vec![
                                    "--working-directory".to_string(),
                                    d.to_string_lossy().to_string(),
                                ];
                                if let Err(e) =
                                    ferrite_desktop::apps::spawn_detached("alacritty", &args)
                                {
                                    self.say(format!("Couldn't start the terminal: {e}"), true);
                                }
                            }
                        }
                        _ => self.show_hidden = !self.show_hidden,
                    }
                }
            }
        }
        if ui.menu_open("view") {
            let items = vec![
                MenuItem::new("New folder…")
                    .glyph(Glyph::Folder)
                    .enabled(!in_trash),
                MenuItem::new(if self.show_hidden {
                    "Hide hidden files"
                } else {
                    "Show hidden files"
                })
                .shortcut("Ctrl+H")
                .separator(),
                MenuItem::new("Sort by name")
                    .glyph(if self.sort == Sort::Name {
                        Glyph::Check
                    } else {
                        Glyph::Sort
                    })
                    .separator(),
                MenuItem::new("Sort by size").glyph(if self.sort == Sort::Size {
                    Glyph::Check
                } else {
                    Glyph::Sort
                }),
                MenuItem::new("Sort by date").glyph(if self.sort == Sort::Modified {
                    Glyph::Check
                } else {
                    Glyph::Sort
                }),
                MenuItem::new("Reload")
                    .glyph(Glyph::Refresh)
                    .shortcut("F5")
                    .separator(),
                MenuItem::new("New tab")
                    .glyph(Glyph::Plus)
                    .shortcut("Ctrl+T"),
                MenuItem::new(
                    if self
                        .dir()
                        .is_some_and(|p| self.bookmarks.iter().any(|b| b == p))
                    {
                        "Remove bookmark"
                    } else {
                        "Bookmark folder"
                    },
                )
                .glyph(Glyph::Star)
                .enabled(!in_trash)
                .shortcut("Ctrl+D"),
                MenuItem::new("Undo move to Trash")
                    .glyph(Glyph::Undo)
                    .enabled(!self.last_trash.is_empty())
                    .shortcut("Ctrl+Z"),
                MenuItem::new("Find in subfolders")
                    .enabled(!in_trash)
                    .shortcut("Ctrl+Shift+F"),
            ];
            match ui.menu("view", &items) {
                Some(0) => {
                    self.dialog = Some(Dialog::NewFolder {
                        name: "New folder".into(),
                        first: true,
                    })
                }
                Some(1) => self.show_hidden = !self.show_hidden,
                Some(2) => {
                    self.sort = Sort::Name;
                    self.sort_entries();
                }
                Some(3) => {
                    self.sort = Sort::Size;
                    self.descending = true;
                    self.sort_entries();
                }
                Some(4) => {
                    self.sort = Sort::Modified;
                    self.descending = true;
                    self.sort_entries();
                }
                Some(6) => self.new_tab(ui),
                Some(7) => self.toggle_bookmark(),
                Some(8) => self.undo_trash(),
                Some(9) => self.find_files(),
                Some(_) => self.reload(),
                None => {}
            }
        }
    }

    fn find_files(&mut self) {
        if let Some(dir) = self.dir() {
            self.dialog = Some(Dialog::Find(find::Find::new(
                dir.to_owned(),
                self.show_hidden,
            )));
        }
    }

    fn dialogs(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        match &mut dialog {
            Dialog::Network(net) => {
                let (closed, path) = net.show(ui);
                keep = !closed;
                if let Some(p) = path {
                    self.go(Location::Dir(p));
                }
            }
            Dialog::Find(find) => {
                let (closed, path) = find.show(ui);
                keep = !closed;
                if let Some(path) = path
                    && let Some(parent) = path.parent()
                {
                    self.go(Location::Dir(parent.into()));
                    self.search.clear();
                    self.selected.clear();
                    self.selected.insert(path);
                }
            }
            Dialog::Preview(preview) => keep = !preview.show(ui),
            Dialog::Rename { path, name, first } => {
                let path = path.clone();
                let res = ui.dialog(420.0, 190.0, |ui, r| {
                    ui.draw_text(
                        "Rename",
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    if *first {
                        ui.mem.focus = Some(ferrite_ui::ui::id("rename"));
                        *first = false;
                    }
                    ui.text_field_at(
                        "rename",
                        Rect::new(r.x, r.y + 40.0, r.w, size::CONTROL),
                        name,
                        "Name",
                        false,
                    );
                    let ok = !name.trim().is_empty() && !name.contains('/');
                    let mut c = ui.buttons_at(
                        Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL),
                        &[
                            ("Cancel", ButtonKind::Secondary, true),
                            ("Rename", ButtonKind::Primary, ok),
                        ],
                    );
                    if ui.input.key(Key::Escape) {
                        c = Some(0);
                    }
                    if ui.input.key(Key::Enter) && ok {
                        c = Some(1);
                    }
                    c
                });
                match res {
                    Some(0) => keep = false,
                    Some(_) => {
                        let to = path.with_file_name(name.trim());
                        if to != path && to.exists() {
                            self.say("Something with that name is already here", true);
                        } else {
                            match std::fs::rename(&path, &to) {
                                Ok(()) => {
                                    self.selected = [to].into();
                                    self.reload();
                                    keep = false;
                                }
                                Err(e) => self.say(format!("Couldn't rename: {e}"), true),
                            }
                        }
                    }
                    None => {}
                }
            }
            Dialog::NewFolder { name, first } => {
                let res = ui.dialog(420.0, 190.0, |ui, r| {
                    ui.draw_text(
                        "New folder",
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    if *first {
                        ui.mem.focus = Some(ferrite_ui::ui::id("newfolder"));
                        *first = false;
                    }
                    ui.text_field_at(
                        "newfolder",
                        Rect::new(r.x, r.y + 40.0, r.w, size::CONTROL),
                        name,
                        "Folder name",
                        false,
                    );
                    let ok = !name.trim().is_empty() && !name.contains('/');
                    let mut c = ui.buttons_at(
                        Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL),
                        &[
                            ("Cancel", ButtonKind::Secondary, true),
                            ("Create", ButtonKind::Primary, ok),
                        ],
                    );
                    if ui.input.key(Key::Escape) {
                        c = Some(0);
                    }
                    if ui.input.key(Key::Enter) && ok {
                        c = Some(1);
                    }
                    c
                });
                match res {
                    Some(0) => keep = false,
                    Some(_) => {
                        if let Some(d) = self.dir() {
                            let p = d.join(name.trim());
                            match std::fs::create_dir(&p) {
                                Ok(()) => {
                                    self.reload();
                                    self.selected = [p].into();
                                    keep = false;
                                }
                                Err(e) => self.say(format!("Couldn't make the folder: {e}"), true),
                            }
                        }
                    }
                    None => {}
                }
            }
            Dialog::Properties { path, size, .. } => {
                let meta = std::fs::metadata(&*path).ok();
                let rows: Vec<(String, String)> = vec![
                    (
                        "Name".into(),
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    ),
                    (
                        "Kind".into(),
                        ferrite_desktop::kind_name(path, path.is_dir()),
                    ),
                    (
                        "Size".into(),
                        size.map(human_size).unwrap_or_else(|| "Counting…".into()),
                    ),
                    (
                        "Where".into(),
                        path.parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    ),
                    ("Modified".into(), when(meta.as_ref().and_then(modified))),
                    (
                        "Permissions".into(),
                        meta.map(|m| {
                            perms(std::os::unix::fs::PermissionsExt::mode(&m.permissions()))
                        })
                        .unwrap_or_default(),
                    ),
                ];
                let close = ui.dialog(460.0, 330.0, |ui, r| {
                    ui.draw_text(
                        "Properties",
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    let mut y = r.y + 44.0;
                    for (k, v) in &rows {
                        ui.text_in(
                            k,
                            Rect::new(r.x, y, 110.0, 30.0),
                            text::BODY,
                            FontWeight::Regular,
                            t.text_dim,
                            false,
                        );
                        ui.text_in(
                            v,
                            Rect::new(r.x + 110.0, y, r.w - 110.0, 30.0),
                            text::BODY,
                            FontWeight::Regular,
                            t.text,
                            false,
                        );
                        y += 32.0;
                    }
                    let bw = ui.button_width("Close");
                    ui.button_at(
                        "Close",
                        Rect::new(
                            r.right() - bw,
                            r.bottom() - size::CONTROL,
                            bw,
                            size::CONTROL,
                        ),
                        ButtonKind::Primary,
                        true,
                    ) || ui.input.key(Key::Escape)
                        || ui.input.key(Key::Enter)
                });
                keep = !close;
            }
            Dialog::ConfirmDelete(paths) => {
                let msg = if paths.len() == 1 {
                    format!(
                        "“{}” will be deleted forever. This can't be undone.",
                        paths[0]
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    )
                } else {
                    format!(
                        "{} items will be deleted forever. This can't be undone.",
                        paths.len()
                    )
                };
                match ui.alert(
                    "Delete forever?",
                    &msg,
                    &[
                        ("Cancel", ButtonKind::Secondary),
                        ("Delete", ButtonKind::Danger),
                    ],
                    0,
                ) {
                    Some(1) => {
                        let mut err = None;
                        for p in paths.iter() {
                            let r = match self
                                .entries
                                .iter()
                                .find(|e| &e.path == p)
                                .and_then(|e| e.trashed.clone())
                            {
                                Some(tr) => trash::delete(&tr),
                                None => ferrite_desktop::remove_recursive(p),
                            };
                            if let Err(e) = r {
                                err = Some(e);
                            }
                        }
                        if let Some(e) = err {
                            self.say(format!("Couldn't delete everything: {e}"), true);
                        }
                        self.reload();
                        keep = false;
                    }
                    Some(_) => keep = false,
                    None => {}
                }
            }
            Dialog::ConfirmEmpty => {
                match ui.alert(
                    "Empty the Trash?",
                    "Everything in the Trash will be deleted forever. This can't be undone.",
                    &[
                        ("Cancel", ButtonKind::Secondary),
                        ("Empty Trash", ButtonKind::Danger),
                    ],
                    0,
                ) {
                    Some(1) => {
                        if let Err(e) = trash::empty() {
                            self.say(format!("Couldn't empty the Trash: {e}"), true);
                        }
                        self.reload();
                        keep = false;
                    }
                    Some(_) => keep = false,
                    None => {}
                }
            }
            Dialog::OpenWith { path, apps, always } => {
                let path = path.clone();
                let rows = apps.len().min(7) as f32;
                let res = ui.dialog(420.0, 150.0 + rows * 40.0 + 40.0, |ui, r| {
                    ui.draw_text(
                        "Open with",
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    let mut y = r.y + 40.0;
                    let mut chosen = None;
                    if apps.is_empty() {
                        ui.text_in(
                            "No app on this computer opens this kind of file. Osmium can find one.",
                            Rect::new(r.x, y, r.w, 40.0),
                            text::BODY,
                            FontWeight::Regular,
                            t.text_dim,
                            false,
                        );
                    }
                    for (i, a) in apps.iter().take(7).enumerate() {
                        let rr = Rect::new(r.x - space::S, y, r.w + 2.0 * space::S, 38.0);
                        let (_, c) = ui.list_item(&format!("app:{}", a.id), rr, false);
                        match ferrite_ui::icons::load(&a.icon, 24) {
                            Some(img) => {
                                ui.image(&img, Rect::new(rr.x + space::S, rr.y + 7.0, 24.0, 24.0))
                            }
                            None => ui.letter_tile(
                                &a.name,
                                Rect::new(rr.x + space::S, rr.y + 7.0, 24.0, 24.0),
                            ),
                        }
                        ui.text_in(
                            &a.name,
                            Rect::new(rr.x + 44.0, rr.y, rr.w - 50.0, rr.h),
                            text::BODY,
                            FontWeight::Regular,
                            t.text,
                            false,
                        );
                        if c {
                            chosen = Some(i);
                        }
                        y += 40.0;
                    }
                    let mut v = *always;
                    ui.scope(
                        Rect::new(r.x - space::L, y + space::S, r.w + 2.0 * space::L, 48.0),
                        |ui| {
                            if ui.switch_row("Always use this app", "", &mut v) {}
                        },
                    );
                    *always = v;
                    let cancel = ui.button_at(
                        "Cancel",
                        Rect::new(
                            r.right() - 100.0,
                            r.bottom() - size::CONTROL,
                            100.0,
                            size::CONTROL,
                        ),
                        ButtonKind::Secondary,
                        true,
                    ) || ui.input.key(Key::Escape);
                    (chosen, cancel)
                });
                match res {
                    (Some(i), _) => {
                        let app = apps[i].clone();
                        if *always {
                            let _ = ferrite_desktop::apps::set_default(
                                &ferrite_desktop::mime_type(&path),
                                &app.id,
                            );
                        }
                        if let Err(e) = ferrite_desktop::launch(&app, &[path]) {
                            self.say(format!("Couldn't start {}: {e}", app.name), true);
                        }
                        keep = false;
                    }
                    (None, true) => keep = false,
                    _ => {}
                }
            }
        }
        if keep {
            self.dialog = Some(dialog);
        }
    }
}

fn perms(mode: u32) -> String {
    let who = |shift: u32| {
        let b = (mode >> shift) & 7;
        match (b & 4 != 0, b & 2 != 0) {
            (true, true) => "read and write",
            (true, false) => "read only",
            (false, true) => "write only",
            _ => "none",
        }
    };
    format!("You: {}, others: {}", who(6), who(0))
}

fn is_archive(p: &Path) -> bool {
    let n = p.to_string_lossy().to_lowercase();
    [
        ".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".7z", ".gz", ".xz",
        ".zst",
    ]
    .iter()
    .any(|e| n.ends_with(e))
}

/// "A very long fi…name.png": keep the end (the extension) visible.
fn middle_ellipsis(ui: &mut Ui, name: &str, w: f32) -> String {
    if ui.measure(name, text::SMALL, FontWeight::Regular).0 <= w {
        return name.to_string();
    }
    let chars: Vec<char> = name.chars().collect();
    let tail = 6.min(chars.len());
    let mut head = chars.len() - tail;
    loop {
        let s: String = chars[..head]
            .iter()
            .chain(['…'].iter())
            .chain(chars[chars.len() - tail..].iter())
            .collect();
        if head == 0 || ui.measure(&s, text::SMALL, FontWeight::Regular).0 <= w {
            return s;
        }
        head -= 1;
    }
}

fn demo() -> Files {
    let mut f = Files::new(PathBuf::from("/nonexistent"));
    f.demo = true;
    f.message = None;
    f.loc = Location::Dir(ferrite_ui::picker::home().join("Documents"));
    let now = SystemTime::now();
    let mk = |name: &str, dir: bool, size: u64, mins: u64| Entry {
        name: name.into(),
        path: ferrite_ui::picker::home().join("Documents").join(name),
        dir,
        size,
        modified: Some(now - std::time::Duration::from_secs(mins * 60)),
        hidden: false,
        trashed: None,
    };
    f.entries = vec![
        mk("Projects", true, 0, 30),
        mk("Receipts", true, 0, 3000),
        mk("Thesis", true, 0, 9000),
        mk("budget-2027.csv", false, 18_200, 50),
        mk("ferrite-notes.md", false, 4_100, 5),
        mk("holiday.jpg", false, 2_400_000, 900),
        mk("invoice-0042.pdf", false, 310_000, 2000),
        mk("main.rs", false, 9_800, 120),
        mk("photos.zip", false, 84_000_000, 4000),
        mk("podcast.mp3", false, 31_000_000, 6000),
        mk("talk.mp4", false, 412_000_000, 8000),
    ];
    f.sort_entries();
    f.selected = [f.entries[4].path.clone()].into();
    f.drives = vec![drives::Drive {
        device: "/dev/sdb1".into(),
        label: "SanDisk 32 GB".into(),
        mount: Some("/run/media/you/SANDISK".into()),
    }];
    f
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = demo();
        let _ = ferrite_ui::render_png(&mut app, 1100, 700, &dir.join("files-grid.png"));
        app.tabs.push(navigation::Tab::new(
            ferrite_ui::picker::home().join("Downloads"),
        ));
        app.tabs.push(navigation::Tab::new(
            ferrite_ui::picker::home().join("Music"),
        ));
        let _ = ferrite_ui::render_png(&mut app, 1100, 700, &dir.join("files-tabs.png"));
        app.tabs.truncate(1);
        app.grid = false;
        let _ = ferrite_ui::render_png(&mut app, 1100, 700, &dir.join("files-list.png"));
        return;
    }
    let start = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|a| ferrite_desktop::uri_to_path(a).unwrap_or_else(|| PathBuf::from(a)))
        .map(|p| {
            if p.is_dir() {
                p
            } else {
                p.parent().map(Path::to_path_buf).unwrap_or(p)
            }
        })
        .unwrap_or_else(ferrite_ui::picker::home);
    let app = Files::new(start);
    let options = WindowOptions {
        title: "Files".into(),
        app_id: "org.ferrite.Files".into(),
        size: (1100, 700),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-files: {e}");
        std::process::exit(1);
    }
}

/// Colour and emblem of the folders everyone has (Documents, Pictures...).
fn folder_hue(path: &Path) -> Option<(ferrite_ui::Hue, Glyph)> {
    use ferrite_ui::Hue;
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    if path.parent() != Some(home.as_path()) {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    Some(match name {
        "Documents" => (Hue::Ocean, Glyph::FileText),
        "Pictures" => (Hue::Violet, Glyph::Image),
        "Music" => (Hue::Rose, Glyph::Music),
        "Videos" => (Hue::Amber, Glyph::Video),
        "Downloads" => (Hue::Teal, Glyph::Download),
        "Desktop" => (Hue::Slate, Glyph::Desktop),
        "Public" => (Hue::Moss, Glyph::Users),
        "Templates" => (Hue::Slate, Glyph::File),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_ui::{Input, TextEngine, Theme, UiMemory, draw_frame};

    #[test]
    fn open_empty_downloads_and_return() {
        let root = std::env::temp_dir().join(format!("ferrite-files-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let downloads = root.join("Downloads");
        let pictures = root.join("Pictures");
        std::fs::create_dir(&downloads).unwrap();
        std::fs::create_dir(&pictures).unwrap();

        let mut files = Files::new(root.clone());
        let mut pixels = vec![0; 1100 * 700 * 4];
        let mut text = TextEngine::new();
        let mut mem = UiMemory::default();
        let mut frame = |app: &mut Files, input: Input| {
            draw_frame(
                app,
                &mut pixels,
                1100,
                700,
                &mut text,
                &input,
                &mut mem,
                &Theme::default(),
            );
        };
        for grid in [true, false] {
            files.grid = grid;
            for keyboard in [false, true] {
                assert_eq!(files.entries.len(), 2);
                let input = if keyboard {
                    files.selected.insert(downloads.clone());
                    Input {
                        keys: vec![Key::Enter],
                        ..Input::default()
                    }
                } else {
                    Input {
                        pointer: Some((SIDEBAR + 60.0, TOOLBAR + 50.0)),
                        pressed: true,
                        clicks: 2,
                        ..Input::default()
                    }
                };
                frame(&mut files, input);
                frame(&mut files, Input::default());
                assert_eq!(files.dir(), Some(downloads.as_path()));
                assert!(files.entries.is_empty() && files.selected.is_empty());
                frame(
                    &mut files,
                    Input {
                        keys: vec![Key::Backspace],
                        ..Input::default()
                    },
                );
                assert_eq!(files.dir(), Some(root.as_path()));
            }
        }
        frame(
            &mut files,
            Input {
                keys: vec![Key::Ctrl('t')],
                ..Input::default()
            },
        );
        assert_eq!(files.tabs.len(), 2);
        files.go(Location::Dir(downloads.clone()));
        frame(
            &mut files,
            Input {
                keys: vec![Key::Ctrl('w')],
                ..Input::default()
            },
        );
        assert_eq!(files.tabs.len(), 1);
        assert_eq!(files.dir(), Some(root.as_path()));
        for dir in [downloads, pictures, root] {
            std::fs::remove_dir(dir).unwrap();
        }
    }
}
