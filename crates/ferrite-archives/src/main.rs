//! Archives: look inside, extract, and make archives.
//!
//! `ferrite-archives FILE` opens one; `--extract-here FILE` and
//! `--compress FILES…` are what Files' menu runs.

mod archive;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};

use archive::{Format, Item};
use ferrite_ui::picker::{FilePicker, Picked, file_glyph, human_size};
use ferrite_ui::theme::text;
use ferrite_ui::widgets::{ICON_BUTTON, LIST_ROW, TOOLBAR};
use ferrite_ui::{
    App, ButtonKind, FontWeight, Glyph, Key, Rect, Ui, WindowOptions, radius, size, space,
};

struct Job {
    label: String,
    total: usize,
    done: Arc<AtomicUsize>,
    rx: Receiver<Result<PathBuf, String>>,
}

enum Mode {
    Empty,
    Browse {
        path: PathBuf,
        items: Vec<Item>,
        cwd: String,
        selected: HashSet<String>,
    },
    Compress {
        files: Vec<PathBuf>,
        name: String,
        format: Format,
        first: bool,
    },
    /// Finished extracting or packing: where the result is.
    Done {
        what: String,
        result: PathBuf,
    },
    Failed(String),
}

struct Archives {
    mode: Mode,
    job: Option<Job>,
    picker: Option<FilePicker>,
    /// Close when the job finishes well (extract-here from Files).
    quiet: bool,
    exit: bool,
}

/// Where to extract `p`: next to it, in a folder named after it — unless
/// everything is already inside one folder, then that folder goes there.
fn extract_target(p: &Path, items: &[Item]) -> PathBuf {
    let dir = p.parent().unwrap_or(Path::new(".")).to_path_buf();
    let tops: HashSet<&str> = items
        .iter()
        .map(|i| i.path.split('/').next().unwrap_or(""))
        .collect();
    let single_folder = tops.len() == 1 && items.iter().any(|i| i.dir && !i.path.contains('/'));
    if single_folder {
        // Extract into a temporary name, then it is renamed into place.
        dir
    } else {
        ferrite_desktop::unique_name(&dir, &archive::stem(p))
    }
}

impl Archives {
    fn open(&mut self, p: &Path) {
        self.mode = match archive::list(p) {
            Ok(items) => Mode::Browse {
                path: p.to_path_buf(),
                items,
                cwd: String::new(),
                selected: HashSet::new(),
            },
            Err(e) => Mode::Failed(e),
        };
    }

    fn start_extract(&mut self, p: &Path, items: &[Item], only: Option<HashSet<String>>) {
        let dest = extract_target(p, items);
        let total = items
            .iter()
            .filter(|i| {
                only.as_ref().is_none_or(|s| {
                    s.iter()
                        .any(|x| i.path == *x || i.path.starts_with(&format!("{x}/")))
                })
            })
            .count();
        let done = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = channel();
        let (src, d2, dest2) = (p.to_path_buf(), done.clone(), dest.clone());
        let tops: Vec<String> = {
            let mut t: Vec<String> = items
                .iter()
                .filter(|i| !i.path.contains('/'))
                .map(|i| i.path.clone())
                .collect();
            t.sort();
            t.dedup();
            t
        };
        let into_parent = dest == p.parent().unwrap_or(Path::new(".")).to_path_buf();
        std::thread::spawn(move || {
            let r = if into_parent {
                // One top folder: extract to a scratch folder, then move it next to the archive.
                let scratch = ferrite_desktop::unique_name(&dest2, ".extracting");
                let r = archive::extract(&src, &scratch, only.as_ref(), &|n| {
                    d2.store(n, Ordering::Relaxed)
                });
                let r = r.and_then(|_| {
                    let top = &tops[0];
                    let to = ferrite_desktop::unique_name(&dest2, top);
                    std::fs::rename(scratch.join(top), &to).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_dir_all(&scratch);
                    Ok(to)
                });
                if r.is_err() {
                    let _ = std::fs::remove_dir_all(&scratch);
                }
                r
            } else {
                archive::extract(&src, &dest2, only.as_ref(), &|n| {
                    d2.store(n, Ordering::Relaxed)
                })
                .map(|_| dest2.clone())
            };
            let _ = tx.send(r);
        });
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        self.job = Some(Job {
            label: format!("Extracting {name}"),
            total,
            done,
            rx,
        });
    }

    fn start_create(&mut self, files: Vec<PathBuf>, name: &str, format: Format) {
        let dir = files
            .first()
            .and_then(|f| f.parent())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let out = ferrite_desktop::unique_name(&dir, &format!("{}.{}", name.trim(), format.ext()));
        let total: usize = files.iter().map(|f| count(f)).sum();
        let done = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = channel();
        let d2 = done.clone();
        let o2 = out.clone();
        std::thread::spawn(move || {
            let r = archive::create(&files, &o2, format, &|n| d2.store(n, Ordering::Relaxed))
                .map(|_| o2.clone());
            let _ = tx.send(r);
        });
        self.job = Some(Job {
            label: format!(
                "Making {}",
                out.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            total,
            done,
            rx,
        });
    }
}

fn count(p: &Path) -> usize {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => {
            1 + std::fs::read_dir(p)
                .map(|rd| rd.flatten().map(|e| count(&e.path())).sum())
                .unwrap_or(0)
        }
        Ok(_) => 1,
        Err(_) => 0,
    }
}

impl App for Archives {
    fn title(&self) -> Option<String> {
        Some(match &self.mode {
            Mode::Browse { path, .. } => format!(
                "{} — Archives",
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            Mode::Compress { .. } => "Compress — Archives".into(),
            _ => "Archives".into(),
        })
    }

    fn should_exit(&self) -> bool {
        self.exit
    }

    fn poll(&mut self) -> bool {
        let Some(job) = &self.job else { return false };
        match job.rx.try_recv() {
            Ok(r) => {
                let what = job.label.clone();
                self.job = None;
                match r {
                    Ok(p) => {
                        if self.quiet {
                            self.exit = true;
                        }
                        self.mode = Mode::Done { what, result: p };
                    }
                    Err(e) => self.mode = Mode::Failed(e),
                }
                true
            }
            Err(_) => true,
        }
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let body = Rect::new(0.0, TOOLBAR, w, h - TOOLBAR);
        ui.fill(body, 0.0, t.bg);

        // ---- a job in progress ----
        if let Some(job) = &self.job {
            let card = body.center(420.0f32.min(w - 40.0), 130.0);
            ui.fill(card, radius::L, t.surface);
            ui.draw_text(
                &format!("{}…", job.label),
                card.x + space::XL,
                card.y + space::XL,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            let done = job.done.load(Ordering::Relaxed);
            let frac = if job.total > 0 {
                (done as f32 / job.total as f32).min(1.0)
            } else {
                0.0
            };
            let bar = Rect::new(
                card.x + space::XL,
                card.y + 64.0,
                card.w - 2.0 * space::XL,
                6.0,
            );
            ui.fill(bar, 3.0, t.surface_active);
            ui.fill(Rect::new(bar.x, bar.y, bar.w * frac, bar.h), 3.0, t.accent);
            ui.draw_text(
                &format!("{done} of {} items", job.total),
                card.x + space::XL,
                card.y + 84.0,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
        }

        // ---- toolbar ----
        ui.toolbar(Rect::new(0.0, 0.0, w, TOOLBAR));
        let b = ICON_BUTTON;
        let by = (TOOLBAR - b) / 2.0;
        let ow = ui.glyph_button_width("Open");
        if ui.glyph_button(
            "open",
            Glyph::FolderOpen,
            "Open",
            Rect::new(space::S, by, ow, b),
            self.job.is_none(),
        ) {
            self.picker = Some(FilePicker::open(
                "Open an archive",
                &[
                    "zip", "tar", "gz", "tgz", "xz", "txz", "zst", "tzst", "7z", "jar",
                ],
                Some(ferrite_ui::picker::user_dir("DOWNLOAD")),
            ));
        }
        if self.job.is_some() {
            return;
        }

        match &mut self.mode {
            Mode::Empty => {
                ui.scope(body.shrink(space::XXL), |ui| ui.empty_state("No archive open", "Open a zip, tar or 7z file to look inside, or right-click files in Files to compress them."));
            }
            Mode::Failed(e) => {
                let e = e.clone();
                ui.scope(body.shrink(space::XXL), |ui| {
                    ui.empty_state("That didn't work", &e)
                });
            }
            Mode::Done { what, result } => {
                let card = body.center(460.0f32.min(w - 40.0), 150.0);
                ui.fill(card, radius::L, t.surface);
                ui.glyph(
                    Glyph::Check,
                    Rect::new(card.x + space::XL, card.y + space::XL, 24.0, 24.0),
                    t.success,
                );
                let done_label = what
                    .replacen("Extracting", "Extracted", 1)
                    .replacen("Making", "Made", 1);
                ui.text_in(
                    &done_label,
                    Rect::new(
                        card.x + space::XL + 36.0,
                        card.y + space::XL,
                        card.w - 80.0,
                        24.0,
                    ),
                    text::BODY,
                    FontWeight::Semibold,
                    t.text,
                    false,
                );
                let shown = result.to_string_lossy().replacen(
                    &ferrite_ui::picker::home().to_string_lossy().to_string(),
                    "~",
                    1,
                );
                ui.text_in(
                    &shown,
                    Rect::new(
                        card.x + space::XL + 36.0,
                        card.y + space::XL + 26.0,
                        card.w - 80.0,
                        20.0,
                    ),
                    text::SMALL,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                let r = result.clone();
                match ui.buttons_at(
                    Rect::new(
                        card.x + space::XL,
                        card.bottom() - space::XL - size::CONTROL,
                        card.w - 2.0 * space::XL,
                        size::CONTROL,
                    ),
                    &[
                        ("Close", ButtonKind::Secondary, true),
                        ("Show in Files", ButtonKind::Primary, true),
                    ],
                ) {
                    Some(0) => self.exit = true,
                    Some(_) => {
                        let target = if r.is_dir() {
                            r.clone()
                        } else {
                            r.parent().map(Path::to_path_buf).unwrap_or(r.clone())
                        };
                        let _ = ferrite_desktop::apps::spawn_detached(
                            "ferrite-files",
                            &[target.to_string_lossy().to_string()],
                        );
                        self.exit = true;
                    }
                    None => {}
                }
            }
            Mode::Compress {
                files,
                name,
                format,
                first,
            } => {
                let card = body.center(520.0f32.min(w - 40.0), 270.0);
                ui.fill(card, radius::L, t.surface);
                let x = card.x + space::XL;
                let iw = card.w - 2.0 * space::XL;
                let mut y = card.y + space::XL;
                ui.draw_text("Compress", x, y, text::TITLE3, FontWeight::Semibold, t.text);
                y += 30.0;
                let what = if files.len() == 1 {
                    files[0]
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                } else {
                    format!("{} items", files.len())
                };
                ui.text_in(
                    &what,
                    Rect::new(x, y, iw, 20.0),
                    text::SMALL,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                y += 34.0;
                if *first {
                    ui.mem.focus = Some(ferrite_ui::ui::id("name"));
                    *first = false;
                }
                let ext = format!(".{}", format.ext());
                let (ew, _) = ui.measure(&ext, text::BODY, FontWeight::Regular);
                ui.text_field_at(
                    "name",
                    Rect::new(x, y, iw - ew - space::S, size::CONTROL),
                    name,
                    "Name",
                    false,
                );
                ui.draw_text(
                    &ext,
                    x + iw - ew,
                    y + 10.0,
                    text::BODY,
                    FontWeight::Regular,
                    t.text_dim,
                );
                y += size::CONTROL + space::L;
                // Format choice.
                let fw = (iw - 3.0 * space::S) / 4.0;
                for (i, f) in Format::ALL.iter().enumerate() {
                    let r = Rect::new(x + i as f32 * (fw + space::S), y, fw, 58.0);
                    let on = *format == *f;
                    let (hov, c) = ui.interact_at(&format!("fmt{i}"), r);
                    ui.fill(
                        r,
                        radius::M,
                        if on {
                            t.accent.mix(t.surface, 0.75)
                        } else if hov {
                            t.surface_hover
                        } else {
                            t.surface_active
                        },
                    );
                    if on {
                        ui.stroke(r, radius::M, 1.5, t.accent);
                    }
                    ui.text_center(
                        &format!(".{}", f.ext()),
                        Rect::new(r.x, r.y + 8.0, r.w, 22.0),
                        text::BODY,
                        FontWeight::Semibold,
                        t.text,
                    );
                    ui.text_center(
                        f.note(),
                        Rect::new(r.x + 4.0, r.y + 30.0, r.w - 8.0, 18.0),
                        text::CAPTION,
                        FontWeight::Regular,
                        t.text_dim,
                    );
                    if c {
                        *format = *f;
                    }
                }
                let ok = !name.trim().is_empty() && !name.contains('/');
                let mut c = ui.buttons_at(
                    Rect::new(
                        x,
                        card.bottom() - space::XL - size::CONTROL,
                        iw,
                        size::CONTROL,
                    ),
                    &[
                        ("Cancel", ButtonKind::Secondary, true),
                        ("Create", ButtonKind::Primary, ok),
                    ],
                );
                if ui.input.key(Key::Enter) && ok {
                    c = Some(1);
                }
                if ui.input.key(Key::Escape) {
                    c = Some(0);
                }
                match c {
                    Some(0) => self.exit = true,
                    Some(_) => {
                        let (files, name, format) = (files.clone(), name.clone(), *format);
                        self.start_create(files, &name, format);
                    }
                    None => {}
                }
            }
            Mode::Browse {
                path,
                items,
                cwd,
                selected,
            } => {
                let path = path.clone();
                // Extract button.
                let label = if selected.is_empty() {
                    "Extract all".to_string()
                } else {
                    format!("Extract {}", selected.len())
                };
                let ew = ui.button_width(&label);
                let er = Rect::new(
                    w - space::S - ew,
                    (TOOLBAR - size::CONTROL_S) / 2.0,
                    ew,
                    size::CONTROL_S,
                );
                let mut go = None;
                if ui.button_at(&label, er, ButtonKind::Primary, true) {
                    go = Some(if selected.is_empty() {
                        None
                    } else {
                        Some(selected.clone())
                    });
                }
                // Breadcrumbs inside the archive.
                let mut x = space::S + ow + space::M;
                let up = !cwd.is_empty();
                if ui.icon_button("up", Glyph::ArrowUp, Rect::new(x, by, b, b), false, up) {
                    *cwd = cwd
                        .rsplit_once('/')
                        .map(|(a, _)| a.to_string())
                        .unwrap_or_default();
                    selected.clear();
                }
                x += b + space::S;
                let crumb = if cwd.is_empty() {
                    path.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                } else {
                    format!(
                        "{} / {}",
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        cwd.replace('/', " / ")
                    )
                };
                ui.text_in(
                    &crumb,
                    Rect::new(x, 0.0, er.x - x - space::M, TOOLBAR),
                    text::BODY,
                    FontWeight::Semibold,
                    t.text,
                    false,
                );

                // Entries in this folder: folders first.
                let prefix = if cwd.is_empty() {
                    String::new()
                } else {
                    format!("{cwd}/")
                };
                let mut here: Vec<&Item> = items
                    .iter()
                    .filter(|i| {
                        i.path
                            .strip_prefix(&prefix)
                            .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
                    })
                    .collect();
                here.sort_by(|a, b| {
                    b.dir
                        .cmp(&a.dir)
                        .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
                });
                let list = Rect::new(0.0, TOOLBAR, w, h - TOOLBAR - 28.0);
                let content_h = here.len() as f32 * LIST_ROW + space::S;
                let off = ui.scroll_update("list", list, content_h);
                ui.clip_text(Some(list));
                let mut enter = None;
                for (n, it) in here.iter().enumerate() {
                    let rr = Rect::new(
                        space::S,
                        list.y + space::XS + n as f32 * LIST_ROW - off,
                        w - 2.0 * space::S - 6.0,
                        LIST_ROW,
                    );
                    if rr.bottom() < list.y || rr.y > list.bottom() {
                        continue;
                    }
                    let on = selected.contains(&it.path);
                    let (hov, clicked) = ui.list_item(&format!("it:{}", it.path), rr, on);
                    let name = it.path.rsplit('/').next().unwrap_or(&it.path);
                    ui.glyph(
                        file_glyph(Path::new(name), it.dir),
                        Rect::new(rr.x + space::S, rr.y + 8.0, 16.0, 16.0),
                        if it.dir { t.accent } else { t.text_dim },
                    );
                    ui.text_in(
                        name,
                        Rect::new(rr.x + 36.0, rr.y, rr.w - 160.0, rr.h),
                        text::BODY,
                        FontWeight::Regular,
                        t.text,
                        false,
                    );
                    let sz = if it.dir {
                        let n = items
                            .iter()
                            .filter(|x| x.path.starts_with(&format!("{}/", it.path)) && !x.dir)
                            .count();
                        format!("{n} item{}", if n == 1 { "" } else { "s" })
                    } else {
                        human_size(it.size)
                    };
                    ui.text_in(
                        &sz,
                        Rect::new(rr.x, rr.y, rr.w - space::S, rr.h),
                        text::SMALL,
                        FontWeight::Regular,
                        t.text_dim,
                        true,
                    );
                    if clicked {
                        if ui.input.mods.ctrl {
                            if !selected.remove(&it.path) {
                                selected.insert(it.path.clone());
                            }
                        } else {
                            *selected = [it.path.clone()].into();
                        }
                    }
                    if hov && ui.input.pressed && ui.input.double_clicked() && it.dir {
                        enter = Some(it.path.clone());
                    }
                }
                ui.clip_text(None);
                ui.scrollbar("list", list, content_h);
                if let Some(d) = enter {
                    *cwd = d;
                    selected.clear();
                    ui.set_scroll("list", 0.0);
                }
                let files = items.iter().filter(|i| !i.dir).count();
                let total: u64 = items.iter().map(|i| i.size).sum();
                let fsize = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                ui.status_bar(
                    Rect::new(0.0, h - 28.0, w, 28.0),
                    &format!(
                        "{files} file{} · {} unpacked",
                        if files == 1 { "" } else { "s" },
                        human_size(total)
                    ),
                    &format!("{} packed", human_size(fsize)),
                );
                if let Some(only) = go {
                    let items = items.clone();
                    self.start_extract(&path, &items, only);
                }
            }
        }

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
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let paths: Vec<PathBuf> = args
        .iter()
        .filter(|a| !a.starts_with("--"))
        .map(|a| ferrite_desktop::uri_to_path(a).unwrap_or_else(|| PathBuf::from(a)))
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect();
    let mut app = Archives {
        mode: Mode::Empty,
        job: None,
        picker: None,
        quiet: false,
        exit: false,
    };
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mk = |p: &str, dir: bool, size: u64| Item {
            path: p.into(),
            dir,
            size,
        };
        app.mode = Mode::Browse {
            path: PathBuf::from("/home/you/Downloads/holiday-photos.zip"),
            items: vec![
                mk("holiday-photos", true, 0),
                mk("holiday-photos/beach.jpg", false, 3_400_000),
                mk("holiday-photos/dinner.jpg", false, 2_100_000),
                mk("holiday-photos/mountains", true, 0),
                mk("holiday-photos/mountains/summit.jpg", false, 4_800_000),
                mk("holiday-photos/notes.txt", false, 1_200),
                mk("holiday-photos/route.gpx", false, 88_000),
            ],
            cwd: "holiday-photos".into(),
            selected: ["holiday-photos/beach.jpg".to_string()].into(),
        };
        let _ = ferrite_ui::render_png(&mut app, 760, 520, &dir.join("archives.png"));
        app.mode = Mode::Compress {
            files: vec![PathBuf::from("/home/you/Projects")],
            name: "Projects".into(),
            format: Format::Zip,
            first: true,
        };
        let _ = ferrite_ui::render_png(&mut app, 760, 520, &dir.join("archives-compress.png"));
        return;
    }
    if args.iter().any(|a| a == "--extract-here") {
        if let Some(p) = paths.first() {
            match archive::list(p) {
                Ok(items) => {
                    app.start_extract(p, &items, None);
                    app.quiet = true;
                }
                Err(e) => app.mode = Mode::Failed(e),
            }
        }
    } else if args.iter().any(|a| a == "--compress") {
        if !paths.is_empty() {
            let name = if paths.len() == 1 {
                paths[0]
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            } else {
                "Archive".into()
            };
            app.mode = Mode::Compress {
                files: paths,
                name,
                format: Format::Zip,
                first: true,
            };
        }
    } else if let Some(p) = paths.first() {
        app.open(p);
    }
    let options = WindowOptions {
        title: "Archives".into(),
        app_id: "org.ferrite.Archives".into(),
        size: (760, 520),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-archives: {e}");
        std::process::exit(1);
    }
}
