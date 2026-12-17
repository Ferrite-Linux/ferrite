//! Documents: read PDFs. Pages are drawn by hayro on a worker thread, at
//! the zoom they're shown at, only when they scroll into view.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use ferrite_ui::picker::{FilePicker, Picked};
use ferrite_ui::theme::text;
use ferrite_ui::widgets::{ICON_BUTTON, TOOLBAR};
use ferrite_ui::{
    App, Color, FontWeight, Glyph, Image, Key, Rect, Ui, WindowOptions, radius, space,
};

const GAP: f32 = 16.0;

enum ToWorker {
    Render {
        page: usize,
        scale: f32,
        generation: u64,
    },
}

enum FromWorker {
    Opened {
        sizes: Vec<(f32, f32)>,
    },
    Failed(String),
    Page {
        page: usize,
        scale: f32,
        generation: u64,
        image: Image,
    },
}

/// Open `path` and render pages as asked, until the app goes away.
fn worker(path: PathBuf, rx: Receiver<ToWorker>, tx: Sender<FromWorker>) {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings};

    let data = match std::fs::read(&path) {
        Ok(d) => d,
        Err(e) => {
            let _ = tx.send(FromWorker::Failed(format!("Couldn't open it: {e}")));
            return;
        }
    };
    let pdf = match Pdf::new(data) {
        Ok(p) => p,
        Err(e) => {
            let _ = tx.send(FromWorker::Failed(match format!("{e:?}") {
                s if s.contains("Encrypt") => {
                    "This PDF is password-protected, which Documents can't open yet.".into()
                }
                s => format!("This isn't a PDF Documents can read ({s})."),
            }));
            return;
        }
    };
    let pages = pdf.pages();
    let sizes: Vec<(f32, f32)> = pages.iter().map(|p| p.render_dimensions()).collect();
    if tx.send(FromWorker::Opened { sizes }).is_err() {
        return;
    }
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    while let Ok(msg) = rx.recv() {
        // Only the newest requests matter: drain, keep the last few.
        let mut batch = vec![msg];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        let current = batch
            .iter()
            .map(|ToWorker::Render { generation, .. }| *generation)
            .max()
            .unwrap_or(0);
        for ToWorker::Render {
            page,
            scale,
            generation,
        } in batch
        {
            if generation < current {
                continue;
            }
            let Some(p) = pages.get(page) else { continue };
            let pix = hayro::render(
                p,
                &cache,
                &settings,
                &render_settings,
                &PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            let (w, h) = (pix.width() as u32, pix.height() as u32);
            let data = pix.data_as_u8_slice().to_vec();
            let image = Image {
                width: w,
                height: h,
                data,
            };
            if tx
                .send(FromWorker::Page {
                    page,
                    scale,
                    generation,
                    image,
                })
                .is_err()
            {
                return;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    FitWidth,
    FitPage,
    Scale(f32),
}

struct Doc {
    path: PathBuf,
    to_worker: Sender<ToWorker>,
    from_worker: Receiver<FromWorker>,
    sizes: Vec<(f32, f32)>,
    pages: HashMap<usize, (f32, Image)>,
    asked: HashMap<usize, f32>,
    generation: u64,
    /// The zoom pages were last asked for at; a change starts a new generation.
    last_scale: f32,
    error: Option<String>,
}

struct Docs {
    doc: Option<Doc>,
    zoom: Zoom,
    picker: Option<FilePicker>,
    /// Page to jump to on the next frame.
    jump: Option<usize>,
    page_field: Option<String>,
    message: Option<(String, Instant)>,
    /// The message is good news (not an error).
    message_ok: bool,
    printing: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

impl Docs {
    fn print(&mut self) {
        if let Some(d) = &self.doc {
            self.printing = Some(ferrite_desktop::print::print_file(&d.path));
            self.message_ok = true;
            self.message = Some(("Printing…".into(), Instant::now()));
        }
    }

    fn new(path: Option<PathBuf>) -> Self {
        let mut d = Self {
            doc: None,
            zoom: Zoom::FitWidth,
            picker: None,
            jump: None,
            page_field: None,
            message: None,
            message_ok: false,
            printing: None,
        };
        if let Some(p) = path {
            d.open(&p);
        }
        d
    }

    fn open(&mut self, path: &Path) {
        let (to_tx, to_rx) = channel();
        let (from_tx, from_rx) = channel();
        let p = path.to_path_buf();
        std::thread::spawn(move || worker(p, to_rx, from_tx));
        self.doc = Some(Doc {
            path: path.to_path_buf(),
            to_worker: to_tx,
            from_worker: from_rx,
            sizes: Vec::new(),
            pages: HashMap::new(),
            asked: HashMap::new(),
            generation: 0,
            last_scale: 0.0,
            error: None,
        });
        self.jump = Some(0);
    }

    fn scale_for(&self, view: Rect) -> f32 {
        let Some(d) = &self.doc else { return 1.0 };
        let (mw, mh) = d
            .sizes
            .iter()
            .fold((1.0f32, 1.0f32), |(w, h), s| (w.max(s.0), h.max(s.1)));
        match self.zoom {
            Zoom::FitWidth => ((view.w - 2.0 * space::XL) / mw).clamp(0.1, 1.75),
            Zoom::FitPage => ((view.w - 2.0 * space::XL) / mw)
                .min((view.h - 2.0 * GAP) / mh)
                .clamp(0.1, 8.0),
            Zoom::Scale(s) => s,
        }
    }

    fn set_zoom(&mut self, z: Zoom, ui: &mut Ui, view: Rect) {
        // Keep the same spot in view.
        let old = self.scale_for(view);
        let off = ui.scroll_offset("pages");
        self.zoom = z;
        let new = self.scale_for(view);
        ui.set_scroll("pages", off * new / old);
    }
}

impl App for Docs {
    fn title(&self) -> Option<String> {
        Some(match &self.doc {
            Some(d) => format!(
                "{} — Documents",
                d.path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            None => "Documents".into(),
        })
    }

    fn poll(&mut self) -> bool {
        let mut redraw = false;
        if let Some(d) = &mut self.doc {
            while let Ok(m) = d.from_worker.try_recv() {
                match m {
                    FromWorker::Opened { sizes } => d.sizes = sizes,
                    FromWorker::Failed(e) => d.error = Some(e),
                    FromWorker::Page {
                        page,
                        scale,
                        generation,
                        image,
                    } => {
                        if generation == d.generation {
                            d.pages.insert(page, (scale, image));
                        }
                        d.asked.remove(&page);
                    }
                }
                redraw = true;
            }
        }
        if let Some(r) = self.printing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.printing = None;
            self.message_ok = r.is_ok();
            self.message = Some((r.unwrap_or_else(|e| e), Instant::now()));
            redraw = true;
        }
        if self
            .message
            .as_ref()
            .is_some_and(|m| m.1.elapsed().as_secs() >= 3)
        {
            self.message = None;
            redraw = true;
        }
        redraw
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let view = Rect::new(0.0, TOOLBAR, w, h - TOOLBAR);
        ui.fill(
            view,
            0.0,
            if t.dark {
                Color::hex(0x161514)
            } else {
                t.chrome
            },
        );
        let scale = self.scale_for(view);
        let modal = self.picker.is_some() || ui.overlay_open();

        // ---- pages ----
        let mut current = 0usize;
        let mut count = 0usize;
        if let Some(d) = &mut self.doc {
            if let Some(e) = &d.error {
                let e = e.clone();
                ui.scope(view.shrink(space::XXL), |ui| {
                    ui.empty_state("Can't open this document", &e)
                });
            } else if d.sizes.is_empty() {
                ui.text_center(
                    "Opening…",
                    view,
                    text::BODY,
                    FontWeight::Regular,
                    t.text_dim,
                );
            } else {
                count = d.sizes.len();
                // A new zoom: re-render at the new size (old images stay until then).
                if (d.last_scale - scale).abs() > 0.001 {
                    d.last_scale = scale;
                    d.generation += 1;
                    d.asked.clear();
                }
                let tops: Vec<f32> = d
                    .sizes
                    .iter()
                    .scan(GAP, |y, s| {
                        let top = *y;
                        *y += s.1 * scale + GAP;
                        Some(top)
                    })
                    .collect();
                let content_h = tops.last().copied().unwrap_or(0.0)
                    + d.sizes.last().map(|s| s.1 * scale).unwrap_or(0.0)
                    + GAP;
                if let Some(j) = self.jump.take() {
                    ui.set_scroll("pages", tops.get(j).copied().unwrap_or(0.0) - GAP);
                }
                let off = ui.scroll_update("pages", view, content_h);
                // Horizontal: centred, or scrolled when wider than the window.
                let widest = d.sizes.iter().map(|s| s.0 * scale).fold(0.0, f32::max);
                let mid = view.y + view.h / 2.0;
                for (i, s) in d.sizes.iter().enumerate() {
                    let pw = s.0 * scale;
                    let ph = s.1 * scale;
                    let x = if widest + 2.0 * space::XL <= view.w {
                        view.x + (view.w - pw) / 2.0
                    } else {
                        view.x + space::XL + (widest - pw) / 2.0
                    };
                    let y = view.y + tops[i] - off;
                    if y <= mid {
                        current = i;
                    }
                    let r = Rect::new(x, y, pw, ph);
                    let near = r.bottom() > view.y - view.h && r.y < view.bottom() + view.h;
                    if !near {
                        // Forget pages far away to keep memory down.
                        if (r.bottom() < view.y - 3.0 * view.h
                            || r.y > view.bottom() + 3.0 * view.h)
                            && d.pages.contains_key(&i)
                        {
                            d.pages.remove(&i);
                        }
                        continue;
                    }
                    let have = d.pages.get(&i).map(|(s, _)| *s);
                    if have.is_none_or(|s| (s - scale).abs() > 0.001)
                        && d.asked.get(&i).is_none_or(|s| (s - scale).abs() > 0.001)
                    {
                        let _ = d.to_worker.send(ToWorker::Render {
                            page: i,
                            scale,
                            generation: d.generation,
                        });
                        d.asked.insert(i, scale);
                    }
                    if r.bottom() < view.y || r.y > view.bottom() {
                        continue;
                    }
                    ui.shadow(r, 2.0, ferrite_ui::elevation::LOW);
                    match d.pages.get(&i) {
                        Some((_, img)) => ui.image_transformed(img, r, 0, view),
                        None => ui.fill(r, 2.0, Color::hex(0xffffff)),
                    }
                }
                ui.scrollbar("pages", view, content_h);
            }
        } else {
            ui.scope(view.shrink(space::XXL), |ui| {
                ui.empty_state(
                    "No document open",
                    "Open a PDF, or double-click one in Files.",
                )
            });
            let bw = ui.button_width("Open a document…");
            let r = Rect::new(
                view.x + (view.w - bw) / 2.0,
                view.y + view.h / 2.0 + 60.0,
                bw,
                ferrite_ui::size::CONTROL,
            );
            if ui.button_at("Open a document…", r, ferrite_ui::ButtonKind::Primary, true) {
                self.picker = Some(FilePicker::open(
                    "Open a document",
                    &["pdf"],
                    Some(ferrite_ui::picker::user_dir("DOCUMENTS")),
                ));
            }
        }

        // ---- keys ----
        if !modal {
            let line = 60.0;
            let page_h = view.h - 40.0;
            let off = ui.scroll_offset("pages");
            let mut to = None;
            if ui.input.key(Key::Down) {
                to = Some(off + line);
            }
            if ui.input.key(Key::Up) {
                to = Some(off - line);
            }
            if ui.input.key(Key::PageDown) || ui.input.text == " " && !ui.input.mods.shift {
                to = Some(off + page_h);
            }
            if ui.input.key(Key::PageUp) || ui.input.text == " " && ui.input.mods.shift {
                to = Some(off - page_h);
            }
            if ui.input.key(Key::Home) {
                self.jump = Some(0);
            }
            if ui.input.key(Key::End) && count > 0 {
                self.jump = Some(count - 1);
            }
            if ui.input.key(Key::Right) && count > 0 {
                self.jump = Some((current + 1).min(count - 1));
            }
            if ui.input.key(Key::Left) {
                self.jump = Some(current.saturating_sub(1));
            }
            if let Some(v) = to {
                ui.set_scroll("pages", v.max(0.0));
            }
            if ui.input.ctrl('=') || ui.input.ctrl('+') {
                self.set_zoom(Zoom::Scale((scale * 1.2).min(8.0)), ui, view);
            }
            if ui.input.ctrl('-') {
                self.set_zoom(Zoom::Scale((scale / 1.2).max(0.1)), ui, view);
            }
            if ui.input.ctrl('0') {
                self.set_zoom(Zoom::FitWidth, ui, view);
            }
            if ui.input.ctrl('p') {
                self.print();
            }
            if ui.input.ctrl('o') {
                self.picker = Some(FilePicker::open(
                    "Open a document",
                    &["pdf"],
                    self.doc
                        .as_ref()
                        .and_then(|d| d.path.parent().map(Path::to_path_buf)),
                ));
            }
            if let Some(f) = ui.input.pinch {
                self.set_zoom(Zoom::Scale((scale * f).clamp(0.1, 8.0)), ui, view);
            }
            // Ctrl+wheel zooms.
            if ui.input.mods.ctrl && ui.input.scroll != 0.0 {
                let f = if ui.input.scroll > 0.0 {
                    1.0 / 1.1
                } else {
                    1.1
                };
                self.set_zoom(Zoom::Scale((scale * f).clamp(0.1, 8.0)), ui, view);
            }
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
            true,
        ) {
            self.picker = Some(FilePicker::open(
                "Open a document",
                &["pdf"],
                self.doc
                    .as_ref()
                    .and_then(|d| d.path.parent().map(Path::to_path_buf))
                    .or_else(|| Some(ferrite_ui::picker::user_dir("DOCUMENTS"))),
            ));
        }
        if ui.icon_button(
            "print",
            Glyph::Printer,
            Rect::new(space::S + ow + space::S, by, b, b),
            false,
            self.doc.is_some() && self.printing.is_none(),
        ) {
            self.print();
        }
        // Page: [<] 3 of 12 [>]
        if count > 0 {
            let cx = w / 2.0;
            if ui.icon_button(
                "prev",
                Glyph::ChevronUp,
                Rect::new(cx - 100.0, by, b, b),
                false,
                current > 0,
            ) {
                self.jump = Some(current.saturating_sub(1));
            }
            let field = Rect::new(cx - 62.0, by, 52.0, b);
            match &mut self.page_field {
                Some(v) => {
                    ui.text_field_at("pagefield", field, v, "", false);
                    v.retain(|c| c.is_ascii_digit());
                    if ui.input.key(Key::Enter) {
                        if let Ok(n) = v.parse::<usize>() {
                            self.jump = Some(n.clamp(1, count) - 1);
                        }
                        self.page_field = None;
                        ui.mem.focus = None;
                    } else if ui.input.key(Key::Escape)
                        || ui.mem.focus != Some(ferrite_ui::ui::id("pagefield"))
                    {
                        self.page_field = None;
                    }
                }
                None => {
                    let (hov, c) = ui.interact_at("pagebtn", field);
                    ui.fill(
                        field,
                        radius::M,
                        if hov { t.surface_hover } else { t.field },
                    );
                    ui.text_center(
                        &(current + 1).to_string(),
                        field,
                        text::BODY,
                        FontWeight::Medium,
                        t.text,
                    );
                    if c {
                        self.page_field = Some(String::new());
                        ui.mem.focus = Some(ferrite_ui::ui::id("pagefield"));
                    }
                }
            }
            ui.draw_text(
                &format!("of {count}"),
                cx - 2.0,
                by + 7.0,
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
            );
            if ui.icon_button(
                "next",
                Glyph::ChevronDown,
                Rect::new(cx + 58.0, by, b, b),
                false,
                current + 1 < count,
            ) {
                self.jump = Some((current + 1).min(count - 1));
            }
        }
        // Zoom.
        let has = count > 0;
        let mut rx = w - space::S - b;
        if ui.icon_button("zin", Glyph::ZoomIn, Rect::new(rx, by, b, b), false, has) {
            self.set_zoom(Zoom::Scale((scale * 1.2).min(8.0)), ui, view);
        }
        rx -= 64.0;
        let zr = Rect::new(rx, by, 64.0, b);
        let (zh, zc) = ui.interact_at("zoompct", zr);
        if zh && has {
            ui.fill(zr, radius::M, t.surface_hover);
        }
        let label = match self.zoom {
            Zoom::FitWidth => "Fit width".to_string(),
            Zoom::FitPage => "Fit page".to_string(),
            Zoom::Scale(s) => format!("{:.0}%", s * 100.0),
        };
        ui.text_center(
            &label,
            zr,
            text::SMALL,
            FontWeight::Medium,
            if has { t.text_dim } else { t.text_faint },
        );
        if zc && has {
            let next = match self.zoom {
                Zoom::FitWidth => Zoom::FitPage,
                Zoom::FitPage => Zoom::Scale(1.0),
                Zoom::Scale(_) => Zoom::FitWidth,
            };
            self.set_zoom(next, ui, view);
        }
        rx -= b;
        if ui.icon_button("zout", Glyph::ZoomOut, Rect::new(rx, by, b, b), false, has) {
            self.set_zoom(Zoom::Scale((scale / 1.2).max(0.1)), ui, view);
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
        if let Some((m, _)) = &self.message {
            ui.banner(m, !self.message_ok);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let pdf = args.get(i + 2).map(PathBuf::from);
        let _ = std::fs::create_dir_all(&dir);
        let mut app = Docs::new(pdf);
        // Let the worker open and draw the first pages.
        let _ = ferrite_ui::render_png(&mut app, 1000, 760, &dir.join("documents.png"));
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            app.poll();
            let _ = ferrite_ui::render_png(&mut app, 1000, 760, &dir.join("documents.png"));
        }
        return;
    }
    let path = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|a| ferrite_desktop::uri_to_path(a).unwrap_or_else(|| PathBuf::from(a)))
        .map(|p| std::path::absolute(&p).unwrap_or(p));
    let options = WindowOptions {
        title: "Documents".into(),
        app_id: "org.ferrite.Documents".into(),
        size: (1000, 800),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(Docs::new(path)), options) {
        eprintln!("ferrite-docs: {e}");
        std::process::exit(1);
    }
}
