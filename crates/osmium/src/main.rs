//! Osmium: find, install and update software on Ferrite.

mod backend;
mod catalog;
mod drivers;
#[path = "../../ferrite-cli/src/image_update.rs"]
mod image_update;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use backend::{Job, Progress, State};
use catalog::{App as Entry, CATEGORIES, Source};
use ferrite_ui::theme::text;
use ferrite_ui::widgets::TOOLBAR;
use ferrite_ui::{
    App, ButtonKind, Color, FontWeight, Glyph, Image, Key, Rect, Ui, WindowOptions, radius, size,
    space,
};

const SIDEBAR: f32 = 220.0;
const CARD_W: f32 = 300.0;
const CARD_H: f32 = 92.0;

/// Shown first on Explore, when the catalogue has them.
const FEATURED: &[&str] = &[
    "org.mozilla.firefox",
    "org.gimp.GIMP",
    "org.inkscape.Inkscape",
    "org.blender.Blender",
    "org.kde.krita",
    "org.libreoffice.LibreOffice",
    "libreoffice-writer",
    "io.mpv.Mpv",
    "mpv",
    "org.mozilla.Thunderbird",
    "com.obsproject.Studio",
    "org.audacityteam.Audacity",
    "org.keepassxc.KeePassXC",
    "org.darktable.Darktable",
    "com.valvesoftware.Steam",
    "org.videolan.VLC",
];

#[derive(Clone, PartialEq)]
enum Page {
    Explore,
    Category(usize),
    Installed,
    Updates,
    Drivers,
    Details(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Available,
    Installed,
    /// Installed, but only after the next restart (or removed until then).
    Pending,
    Busy,
}

/// Fedora packages found by a search: (name, summary).
type PkgResult = Result<Vec<(String, String)>, String>;

struct Running {
    job: Job,
    rx: Receiver<Progress>,
    line: String,
    /// How far along, when the job says.
    fraction: Option<f32>,
    started: Instant,
}

struct Osmium {
    apps: Vec<Entry>,
    results: (String, Vec<usize>),
    groups: Vec<std::sync::Arc<[usize]>>,
    picks: Vec<usize>,
    catalog_rx: Option<Receiver<Vec<Entry>>>,
    /// Flathub being added, or its list of apps brought up to date, in the
    /// background: did it work?
    flathub_rx: Option<Receiver<bool>>,
    /// That didn't work (no network, most likely).
    flathub_failed: bool,
    state: State,
    state_rx: Option<Receiver<State>>,
    page: Page,
    history: Vec<Page>,
    query: String,
    icons: HashMap<PathBuf, Option<Image>>,
    queue: Vec<Job>,
    running: Option<Running>,
    parallel: Option<Running>,
    /// Packages outside the catalogue matching the search.
    pkg_search: Option<(String, Option<PkgResult>)>,
    pkg_rx: Option<Receiver<PkgResult>>,
    updates: Option<Result<String, String>>,
    /// The Drivers page's look at the hardware, once done.
    drivers: Option<drivers::Scan>,
    drivers_rx: Option<Receiver<drivers::Scan>>,
    confirm_job: Option<Job>,
    message: Option<(String, bool, Instant)>,
    demo: bool,
    /// `ferrite restart` is installing the update; the computer restarts next.
    restarting: bool,
}

impl Osmium {
    fn new() -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut apps = catalog::load();
            apps.sort_by_key(|a| a.name.to_lowercase());
            let _ = tx.send(apps);
        });
        let mut o = Self {
            apps: Vec::new(),
            results: Default::default(),
            groups: vec![],
            picks: vec![],
            catalog_rx: Some(rx),
            flathub_rx: None,
            flathub_failed: false,
            state: State::default(),
            state_rx: None,
            page: Page::Explore,
            history: Vec::new(),
            query: String::new(),
            icons: HashMap::new(),
            queue: Vec::new(),
            running: None,
            parallel: None,
            pkg_search: None,
            pkg_rx: None,
            updates: None,
            drivers: None,
            drivers_rx: None,
            confirm_job: None,
            message: None,
            demo: false,
            restarting: false,
        };
        o.refresh_state();
        if backend::has_flatpak() && catalog::flathub_is_old() {
            o.set_up_flathub();
        }
        o
    }

    fn refresh_state(&mut self) {
        if self.demo {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(backend::state());
        });
        self.state_rx = Some(rx);
    }

    fn say(&mut self, m: impl Into<String>, err: bool) {
        self.message = Some((m.into(), err, Instant::now()));
    }

    fn go(&mut self, p: Page) {
        if p != self.page {
            let old = std::mem::replace(&mut self.page, p);
            self.history.push(old);
        }
    }

    fn back(&mut self) {
        if let Some(p) = self.history.pop() {
            self.page = p;
        }
    }

    /// Look at the hardware again (in the background).
    fn scan_drivers(&mut self) {
        if self.demo || self.drivers_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(drivers::scan());
        });
        self.drivers_rx = Some(rx);
    }

    fn active(&self) -> impl Iterator<Item = &Running> {
        self.running.iter().chain(self.parallel.iter())
    }

    /// Flathub is simply there: nobody is asked whether to add it.
    fn set_up_flathub(&mut self) {
        if self.flathub_rx.is_some() {
            return;
        }
        let (done, rx) = channel();
        std::thread::spawn(move || {
            let (tx, events) = channel();
            backend::perform(Job::SetUpFlathub, tx);
            let ok = events.iter().any(|e| matches!(e, Progress::Done(Ok(_))));
            let _ = done.send(ok);
        });
        self.flathub_rx = Some(rx);
        self.flathub_failed = false;
    }

    fn load_catalog(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut apps = catalog::load();
            apps.sort_by_key(|a| a.name.to_lowercase());
            let _ = tx.send(apps);
        });
        self.catalog_rx = Some(rx);
    }

    fn enqueue(&mut self, job: Job) {
        if self.queue.contains(&job) || self.active().any(|r| r.job == job) {
            return;
        }
        if let Job::InstallRpm(ids) | Job::InstallFlatpak(ids) = &job
            && ids.iter().any(|id| self.busy_with(id))
        {
            return;
        }
        self.queue.push(job);
        self.start_next();
    }
    fn start_next(&mut self) {
        while self.parallel.is_none() {
            let Some(job) = Job::take_next(&mut self.queue, self.running.as_ref().map(|r| &r.job))
            else {
                break;
            };
            let (tx, rx) = channel();
            let j = job.clone();
            std::thread::spawn(move || backend::perform(j, tx));
            let run = Running {
                job,
                rx,
                line: String::new(),
                fraction: None,
                started: Instant::now(),
            };
            if self.running.is_none() {
                self.running = Some(run)
            } else {
                self.parallel = Some(run)
            }
        }
    }

    fn busy_with(&self, subject: &str) -> bool {
        self.active().any(|r| r.job.concerns(subject))
            || self.queue.iter().any(|j| j.concerns(subject))
    }

    fn status(&self, a: &Entry) -> Status {
        if self.busy_with(&a.package) {
            return Status::Busy;
        }
        match a.source {
            Source::Fedora => {
                let now = self.state.rpms.contains(&a.package);
                let next = (now && !self.state.hidden.contains(&a.package))
                    || self.state.layered.contains(&a.package);
                match (now, next) {
                    (true, true) => Status::Installed,
                    (false, false) => Status::Available,
                    _ => Status::Pending,
                }
            }
            Source::Flathub => {
                if self.state.flatpaks.contains(&a.package) {
                    Status::Installed
                } else {
                    Status::Available
                }
            }
        }
    }

    fn install(&mut self, a: &Entry) {
        self.enqueue(match a.source {
            Source::Fedora => Job::InstallRpm(vec![a.package.clone()]),
            Source::Flathub => Job::InstallFlatpak(vec![a.package.clone()]),
        });
    }

    fn remove_job(&self, a: &Entry) -> Job {
        match a.source {
            Source::Fedora => Job::RemoveRpm {
                name: a.package.clone(),
                layered: self.state.layered.contains(&a.package),
            },
            Source::Flathub => Job::RemoveFlatpak(a.package.clone()),
        }
    }

    fn open(&mut self, a: &Entry) {
        let r = match a.source {
            Source::Flathub => {
                ferrite_desktop::apps::spawn_detached("flatpak", &["run".into(), a.package.clone()])
                    .map_err(|e| e.to_string())
            }
            Source::Fedora => {
                let id = if a.desktop_id.is_empty() {
                    format!("{}.desktop", a.id.trim_end_matches(".desktop"))
                } else {
                    a.desktop_id.clone()
                };
                match ferrite_desktop::apps::all_apps()
                    .into_iter()
                    .find(|d| d.id == id || d.id == format!("{id}.desktop"))
                {
                    Some(d) => ferrite_desktop::launch(&d, &[]).map_err(|e| e.to_string()),
                    None => {
                        Err("It's installed, but has no window to open (try the launcher).".into())
                    }
                }
            }
        };
        if let Err(e) = r {
            self.say(e, true);
        }
    }

    fn icon(&mut self, p: &Option<PathBuf>) -> Option<Image> {
        let p = p.as_ref()?;
        self.icons
            .entry(p.clone())
            .or_insert_with(|| {
                let img = image::open(p).ok()?.to_rgba8();
                let (w, h) = img.dimensions();
                Some(Image::from_rgba(w, h, img.into_raw()))
            })
            .clone()
    }

    fn index_catalog(&mut self) {
        self.results = Default::default();
        self.picks = self.featured();
        self.groups = CATEGORIES
            .iter()
            .map(|(_, cats)| {
                self.apps
                    .iter()
                    .enumerate()
                    .filter(|(_, app)| catalog::in_category(app, cats))
                    .map(|(i, _)| i)
                    .collect()
            })
            .collect();
    }
    fn featured(&self) -> Vec<usize> {
        let mut v = Vec::new();
        for f in FEATURED {
            let want = f.to_lowercase();
            if let Some(i) = self.apps.iter().position(|a| {
                let id = a.id.to_lowercase();
                let id = id.trim_end_matches(".desktop");
                id == want || a.package == *f
            }) && !v.contains(&i)
            {
                v.push(i);
            }
            if v.len() >= 6 {
                break;
            }
        }
        v
    }
}

impl App for Osmium {
    fn title(&self) -> Option<String> {
        Some("Osmium".into())
    }

    fn poll(&mut self) -> bool {
        let mut redraw = false;
        if let Some(rx) = &self.catalog_rx
            && let Ok(apps) = rx.try_recv()
        {
            self.apps = apps;
            self.index_catalog();
            self.catalog_rx = None;
            redraw = true;
        }
        if let Some(rx) = &self.flathub_rx
            && let Ok(ok) = rx.try_recv()
        {
            self.flathub_rx = None;
            self.flathub_failed = !ok;
            if ok {
                self.load_catalog();
            }
            redraw = true;
        }
        if let Some(rx) = &self.state_rx
            && let Ok(s) = rx.try_recv()
        {
            self.state = s;
            self.state_rx = None;
            redraw = true;
        }
        if let Some(rx) = &self.pkg_rx
            && let Ok(r) = rx.try_recv()
        {
            if let Some((_, slot)) = &mut self.pkg_search {
                *slot = Some(r);
            }
            self.pkg_rx = None;
            redraw = true;
        }
        if let Some(rx) = &self.drivers_rx
            && let Ok(scan) = rx.try_recv()
        {
            self.drivers = Some(scan);
            self.drivers_rx = None;
            redraw = true;
        }
        let mut finished = vec![];
        for slot in [&mut self.running, &mut self.parallel] {
            let Some(run) = slot else { continue };
            let mut done = None;
            loop {
                match run.rx.try_recv() {
                    Ok(Progress::Line(l)) => run.line = l,
                    Ok(Progress::Fraction(f)) => run.fraction = Some(f),
                    Ok(Progress::Done(r)) => {
                        done = Some(r);
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) if !self.demo => {
                        done = Some(Err("Package worker stopped.".into()));
                        break;
                    }
                    Err(_) => break,
                }
                redraw = true;
            }
            if let Some(result) = done {
                redraw = true;
                finished.push((slot.take().unwrap().job, result));
            }
        }
        if self.running.is_none() {
            self.running = self.parallel.take();
        }
        let changed = !finished.is_empty();
        for (job, r) in finished {
            // Invalidate any snapshot taken before this install, so Open
            // becomes usable immediately without waiting for rpm -qa.
            if let Ok((_, restart)) = &r {
                match &job {
                    Job::InstallRpm(ids) => {
                        self.state.layered.extend(ids.iter().cloned());
                        if !restart {
                            self.state.rpms.extend(ids.iter().cloned());
                        }
                    }
                    Job::InstallFlatpak(ids) => self.state.flatpaks.extend(ids.iter().cloned()),
                    _ => {}
                }
            }
            match (&job, r) {
                (Job::CheckUpdates, Ok((m, _))) => self.updates = Some(Ok(m)),
                (Job::CheckUpdates, Err(e)) => self.updates = Some(Err(e)),
                (Job::SetUpFlathub, Ok((m, _))) => {
                    self.say(m, false);
                    self.load_catalog();
                }
                (Job::Update, Ok((m, _))) => {
                    self.updates = Some(Ok(m.clone()));
                    self.say(m, false);
                }
                (_, Ok((m, _))) => {
                    if !self.message.as_ref().is_some_and(|(_, error, _)| *error) {
                        self.say(m, false);
                    }
                }
                (_, Err(e)) => {
                    if let Some(remaining) = job.remaining_after_missing(&e) {
                        self.queue.insert(0, remaining);
                    }
                    self.say(e, true);
                }
            }
            if matches!(job, Job::Driver(_) | Job::FirmwareUpdate) {
                self.scan_drivers();
            }
        }
        if changed {
            self.state_rx = None;
            self.start_next();
            if self.running.is_none() {
                self.refresh_state();
            }
        }
        if self
            .message
            .as_ref()
            .is_some_and(|m| m.2.elapsed().as_secs() >= 5)
        {
            self.message = None;
            redraw = true;
        }
        redraw || self.running.is_some()
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let job_h = if self.running.is_some() || self.state.restart_pending {
            52.0
        } else {
            0.0
        };
        let content = Rect::new(SIDEBAR, TOOLBAR, w - SIDEBAR, h - TOOLBAR - job_h);
        ui.fill(content, 0.0, t.bg);

        if !ui.overlay_open() && self.confirm_job.is_none() {
            if (ui.input.key(Key::Escape)
                || ui.input.key(Key::Backspace)
                    && ui.mem.focus != Some(ferrite_ui::ui::id("search")))
                && !self.history.is_empty()
            {
                self.back();
            }
            if ui.input.ctrl('f') {
                ui.mem.focus = Some(ferrite_ui::ui::id("search"));
            }
        }

        let shows = match &self.page {
            Page::Explore => "explore".to_string(),
            Page::Category(i) => format!("category {i}"),
            Page::Installed => "installed".into(),
            Page::Updates => "updates".into(),
            Page::Drivers => "drivers".into(),
            Page::Details(i) => format!("details {i}"),
        };
        let rise = ui.page_rise("page", &shows);
        let window = content;
        let content = Rect::new(content.x, content.y + rise, content.w, content.h);
        match self.page.clone() {
            Page::Explore => self.explore(ui, content),
            Page::Category(i) => {
                let label = CATEGORIES[i].0;
                let list = self.groups.get(i).cloned().unwrap_or_default();
                self.grid_page(ui, content, label, &format!("{} apps", list.len()), &list);
            }
            Page::Installed => self.installed(ui, content),
            Page::Updates => self.updates_page(ui, content),
            Page::Drivers => self.drivers_page(ui, content),
            Page::Details(i) => self.details(ui, content, i),
        }
        ui.page_fade("page", window);

        // ---- toolbar ----
        let tb = Rect::new(SIDEBAR, 0.0, w - SIDEBAR, TOOLBAR);
        ui.toolbar(tb);
        let b = ferrite_ui::widgets::ICON_BUTTON;
        let by = (TOOLBAR - b) / 2.0;
        if ui.icon_button(
            "back",
            Glyph::ChevronLeft,
            Rect::new(tb.x + space::S, by, b, b),
            false,
            !self.history.is_empty(),
        ) {
            self.back();
        }
        let sw = (tb.w * 0.45).clamp(240.0, 440.0);
        let sr = Rect::new(tb.x + (tb.w - sw) / 2.0, by, sw, b);
        let before = self.query.clone();
        ui.search_field("search", sr, &mut self.query, "Search apps and packages");
        if before != self.query {
            if !self.query.is_empty() && !matches!(self.page, Page::Explore) {
                self.go(Page::Explore);
            }
            self.pkg_search = None;
            ui.set_scroll("explore", 0.0);
        }

        // ---- sidebar ----
        let sb = Rect::new(0.0, 0.0, SIDEBAR, h);
        ui.fill(sb, 0.0, t.chrome);
        ui.fill(Rect::new(SIDEBAR - 1.0, 0.0, 1.0, h), 0.0, t.separator);
        // Wordmark: the element's symbol in a tile, then the name.
        let tile = Rect::new(space::L, 12.0, 26.0, 26.0);
        ui.fill(tile, 7.0, t.accent);
        ui.text_center("Os", tile, 12.0, FontWeight::Bold, t.on_accent);
        ui.draw_text(
            "Osmium",
            tile.right() + 10.0,
            13.0,
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
        let ix = space::S;
        let iw = SIDEBAR - 2.0 * space::S;
        let mut y = 60.0;
        let n_updates = self
            .updates
            .as_ref()
            .and_then(|u| u.as_ref().ok())
            .filter(|m| !m.starts_with("Everything"))
            .is_some();
        for (label, g, page) in [
            ("Explore", Glyph::Star, Page::Explore),
            ("Installed", Glyph::Package, Page::Installed),
            ("Updates", Glyph::Download, Page::Updates),
            ("Drivers", Glyph::Cpu, Page::Drivers),
        ] {
            let on = self.page == page
                || matches!(
                    (&self.page, &page),
                    (Page::Category(_), Page::Explore) | (Page::Details(_), Page::Explore)
                );
            if ui.sidebar_item(
                &format!("nav:{label}"),
                g,
                label,
                Rect::new(ix, y, iw, 34.0),
                on,
            ) {
                self.history.clear();
                self.page = page.clone();
                if page == Page::Explore {
                    self.query.clear();
                }
                if page == Page::Updates && self.updates.is_none() {
                    self.enqueue(Job::CheckUpdates);
                }
                if page == Page::Drivers && self.drivers.is_none() {
                    self.scan_drivers();
                }
            }
            if label == "Updates" && n_updates {
                ui.fill(Rect::new(ix + iw - 20.0, y + 13.0, 8.0, 8.0), 4.0, t.accent);
            }
            y += 36.0;
        }
        y += space::M;
        ui.sidebar_heading("Categories", Rect::new(ix, y, iw, 20.0));
        y += 24.0;
        let cat_glyphs = [
            Glyph::Pencil,
            Glyph::FileText,
            Glyph::Star,
            Glyph::Music,
            Glyph::Globe,
            Glyph::Code,
            Glyph::Book,
            Glyph::Gear,
        ];
        for (i, (label, _)) in CATEGORIES.iter().enumerate() {
            if ui.sidebar_item(
                &format!("cat:{i}"),
                cat_glyphs[i],
                label,
                Rect::new(ix, y, iw, 34.0),
                self.page == Page::Category(i),
            ) {
                self.go(Page::Category(i));
                self.query.clear();
            }
            y += 36.0;
        }

        // ---- the job bar ----
        if job_h > 0.0 {
            let r = Rect::new(SIDEBAR, h - job_h, w - SIDEBAR, job_h);
            ui.fill(r, 0.0, t.surface);
            ui.fill(Rect::new(r.x, r.y, r.w, 1.0), 0.0, t.separator);
            if let Some(run) = &self.running {
                let label = if let Some(other) = &self.parallel {
                    format!("{} · {}", run.job.label(), other.job.label())
                } else {
                    run.job.label()
                };
                ui.text_in(
                    &format!("{label}…"),
                    Rect::new(r.x + space::L, r.y + 4., r.w - 260., 22.),
                    text::BODY,
                    FontWeight::Medium,
                    t.text,
                    false,
                );
                let detail = if let Some(other) = &self.parallel {
                    format!("{} · {}", run.line, other.line)
                } else if run.line.is_empty() {
                    "Starting".to_string()
                } else {
                    run.line.clone()
                };
                ui.text_in(
                    &detail,
                    Rect::new(r.x + space::L, r.y + 28.0, r.w * 0.6, 18.0),
                    text::CAPTION,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                // An indeterminate bar.
                let bar = Rect::new(
                    r.right() - space::L - 200.0,
                    r.y + (r.h - 6.0) / 2.0,
                    200.0,
                    6.0,
                );
                ui.fill(bar, 3.0, t.surface_active);
                let seg = match run.fraction {
                    Some(f) => {
                        Rect::new(bar.x, bar.y, (bar.w * f.clamp(0.04, 1.0)).max(6.0), bar.h)
                    }
                    None => {
                        let p = (run.started.elapsed().as_secs_f32() * 0.6).fract();
                        Rect::new(
                            bar.x
                                + (bar.w - 60.0) * (0.5 - 0.5 * (p * std::f32::consts::TAU).cos()),
                            bar.y,
                            60.0,
                            bar.h,
                        )
                    }
                };
                ui.fill(seg, 3.0, t.accent);
                if !self.queue.is_empty() {
                    let q = format!("{} more waiting", self.queue.len());
                    let (qw, _) = ui.measure(&q, text::CAPTION, FontWeight::Regular);
                    ui.draw_text(
                        &q,
                        bar.x - qw - space::M,
                        r.y + 18.0,
                        text::CAPTION,
                        FontWeight::Regular,
                        t.text_faint,
                    );
                }
                ui.mem.animating = true;
            } else {
                ui.draw_text(
                    if self.restarting {
                        "Preparing to restart…"
                    } else if self.state.packages_first {
                        "Restart to keep app changes. The system update follows later."
                    } else {
                        "Restart to use the pending system image."
                    },
                    r.x + space::L,
                    r.y + 16.0,
                    text::BODY,
                    FontWeight::Medium,
                    t.text,
                );
                let bw = ui.button_width("Restart now");
                if ui.button_at(
                    "Restart now",
                    Rect::new(
                        r.right() - space::L - bw,
                        r.y + (r.h - size::CONTROL_S) / 2.0,
                        bw,
                        size::CONTROL_S,
                    ),
                    ButtonKind::Primary,
                    !self.restarting,
                ) {
                    // Installs the downloaded update, then restarts.
                    self.restarting =
                        ferrite_desktop::apps::spawn_detached("ferrite", &["restart".into()])
                            .is_ok();
                }
            }
        }

        // ---- confirm removal ----
        if let Some(job) = self.confirm_job.clone() {
            let (title, msg) = match &job {
                Job::Rollback(_) => ("Use the previous system?".into(), "Ferrite will use the previous system image at your next restart. This does not restore personal files. Save your work before restarting.".into()),
                Job::RemoveRpm { name, layered: false } => (
                    format!("Remove {name}?"),
                    "It came with Ferrite, so it will be hidden from the next start rather than deleted. Installing it again brings it back.".to_string(),
                ),
                Job::RemoveRpm { name, .. } => (format!("Remove {name}?"), "It will be removed right away.".to_string()),
                Job::RemoveFlatpak(id) => (format!("Remove {id}?"), "The app is removed now. Its settings stay in your home folder.".to_string()),
                _ => (String::new(), String::new()),
            };
            match ui.alert(
                &title,
                &msg,
                &[
                    ("Cancel", ButtonKind::Secondary),
                    (
                        if matches!(job, Job::Rollback(_)) {
                            "Roll back"
                        } else {
                            "Remove"
                        },
                        ButtonKind::Danger,
                    ),
                ],
                0,
            ) {
                Some(1) => {
                    self.confirm_job = None;
                    self.enqueue(job);
                }
                Some(_) => self.confirm_job = None,
                None => {}
            }
        }
        if let Some((m, err, _)) = &self.message {
            ui.banner(m, *err);
        }
    }
}

impl Osmium {
    fn heading(&self, ui: &mut Ui, x: f32, y: f32, title: &str, sub: &str) {
        let t = ui.theme.clone();
        ui.draw_text(title, x, y, text::TITLE2, FontWeight::Semibold, t.text);
        if !sub.is_empty() {
            ui.draw_text(
                sub,
                x,
                y + 34.0,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
        }
    }

    fn explore(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        if self.catalog_rx.is_some() && self.apps.is_empty() {
            ui.text_center(
                "Loading the catalogue…",
                r,
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
            );
            return;
        }
        if !self.query.trim().is_empty() {
            if self.results.0 != self.query {
                self.results = (self.query.clone(), catalog::search(&self.apps, &self.query));
            }
            let results = self.results.1.clone();
            let sub = match results.len() {
                0 => "No apps match".to_string(),
                1 => "1 app".to_string(),
                n => format!("{n} apps"),
            };
            self.grid_page(ui, r, &format!("“{}”", self.query.trim()), &sub, &results);
            return;
        }
        let pad = space::XL;
        let content_h = 900.0;
        let off = ui.scroll_update("explore", r, content_h);
        ui.clip_text(Some(r));
        let mut y = r.y + pad - off;
        let x = r.x + pad;
        let iw = r.w - 2.0 * pad;
        // Banner.
        let banner = Rect::new(x, y, iw, 150.0);
        ui.fill(banner, radius::L + 4.0, t.accent.mix(t.bg, 0.45));
        // Osmium's tile from the periodic table.
        if banner.w > 560.0 {
            let tile = Rect::new(banner.right() - 150.0, banner.y + 20.0, 110.0, 110.0);
            ui.fill(tile, radius::L, Color::hex(0xffffff).with_alpha(28));
            ui.stroke(tile, radius::L, 1.5, Color::hex(0xffffff).with_alpha(90));
            ui.draw_text(
                "76",
                tile.x + 12.0,
                tile.y + 8.0,
                text::SMALL,
                FontWeight::Semibold,
                Color::hex(0xffffff).with_alpha(200),
            );
            ui.text_center(
                "Os",
                Rect::new(tile.x, tile.y + 8.0, tile.w, tile.h - 24.0),
                44.0,
                FontWeight::Bold,
                Color::hex(0xffffff),
            );
            ui.text_center(
                "190.23",
                Rect::new(tile.x, tile.bottom() - 30.0, tile.w, 20.0),
                text::CAPTION,
                FontWeight::Regular,
                Color::hex(0xffffff).with_alpha(180),
            );
        }
        ui.draw_text(
            "Software for Ferrite",
            banner.x + space::XL,
            banner.y + 34.0,
            text::TITLE1,
            FontWeight::Bold,
            Color::hex(0xffffff),
        );
        let counts = {
            let fed = self
                .apps
                .iter()
                .filter(|a| a.source == Source::Fedora)
                .count();
            let flat = self.apps.len() - fed;
            if flat > 0 {
                format!("{fed} system apps and {flat} from Flathub, kept across updates.")
            } else {
                format!("{fed} system apps, installed alongside Ferrite and kept across updates.")
            }
        };
        ui.draw_text(
            &counts,
            banner.x + space::XL,
            banner.y + 80.0,
            text::BODY,
            FontWeight::Regular,
            Color::hex(0xffffff).with_alpha(210),
        );
        y += banner.h + space::XL;

        // Flathub is on its way, or couldn't be reached.
        if backend::has_flatpak() && !self.apps.iter().any(|a| a.source == Source::Flathub) {
            let card = Rect::new(x, y, iw, 64.0);
            ui.fill(card, radius::L, t.surface);
            ui.glyph(
                Glyph::Globe,
                Rect::new(card.x + space::L, card.y + 20.0, 24.0, 24.0),
                t.accent,
            );
            ui.draw_text(
                if self.flathub_failed {
                    "Flathub can't be reached"
                } else {
                    "Getting the apps from Flathub…"
                },
                card.x + 60.0,
                card.y + 12.0,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            ui.draw_text(
                if self.flathub_failed {
                    "Thousands more apps come from there. Check your internet connection."
                } else {
                    "Thousands more, each running in its own sandbox. They appear here in a moment."
                },
                card.x + 60.0,
                card.y + 34.0,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
            let bw = ui.button_width("Try again");
            if self.flathub_failed
                && ui.button_at(
                    "Try again",
                    Rect::new(
                        card.right() - space::L - bw,
                        card.y + (card.h - size::CONTROL_S) / 2.0,
                        bw,
                        size::CONTROL_S,
                    ),
                    ButtonKind::Secondary,
                    true,
                )
            {
                self.set_up_flathub();
            }
            y += card.h + space::XL;
        }

        if self.apps.is_empty() {
            ui.scope(Rect::new(x, y, iw, 200.0), |ui| {
                ui.empty_state("No catalogue", "Install the appstream-data package to browse apps. You can still search the packages by name.")
            });
            ui.clip_text(None);
            return;
        }
        let featured = self.picks.clone();
        if !featured.is_empty() {
            ui.draw_text("Featured", x, y, text::TITLE3, FontWeight::Semibold, t.text);
            y += 36.0;
            y = self.cards(ui, Rect::new(x, y, iw, 0.0), &featured);
            y += space::XL;
        }
        ui.draw_text(
            "Categories",
            x,
            y,
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
        y += 36.0;
        let cols = ((iw + space::M) / (200.0 + space::M)).floor().max(1.0) as usize;
        let cw = (iw - space::M * (cols - 1) as f32) / cols as f32;
        let glyphs = [
            Glyph::Pencil,
            Glyph::FileText,
            Glyph::Star,
            Glyph::Music,
            Glyph::Globe,
            Glyph::Code,
            Glyph::Book,
            Glyph::Gear,
        ];
        for (i, (label, _)) in CATEGORIES.iter().enumerate() {
            let cr = Rect::new(
                x + (i % cols) as f32 * (cw + space::M),
                y + (i / cols) as f32 * (64.0 + space::M),
                cw,
                64.0,
            );
            let (hov, c) = ui.interact_at(&format!("cattile{i}"), cr);
            ui.fill(cr, radius::L, if hov { t.surface_hover } else { t.surface });
            ui.glyph(
                glyphs[i],
                Rect::new(cr.x + space::L, cr.y + 20.0, 24.0, 24.0),
                t.accent,
            );
            ui.draw_text(
                label,
                cr.x + 56.0,
                cr.y + 12.0,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            let n = self.groups.get(i).map_or(0, |group| group.len());
            ui.draw_text(
                &format!("{n} apps"),
                cr.x + 56.0,
                cr.y + 34.0,
                text::CAPTION,
                FontWeight::Regular,
                t.text_dim,
            );
            if c {
                self.go(Page::Category(i));
            }
        }
        let rows = CATEGORIES.len().div_ceil(cols);
        y += rows as f32 * (64.0 + space::M);
        ui.clip_text(None);
        let used = y + off - r.y + pad;
        ui.scrollbar("explore", r, used);
        ui.mem_set_content("explore", used);
    }

    /// A titled grid of app cards, plus package search when searching.
    fn grid_page(&mut self, ui: &mut Ui, r: Rect, title: &str, sub: &str, list: &[usize]) {
        let t = ui.theme.clone();
        let pad = space::XL;
        let key = "grid";
        let est = ui.mem_content(key).unwrap_or(r.h);
        let off = ui.scroll_update(key, r, est);
        ui.clip_text(Some(r));
        let x = r.x + pad;
        let iw = r.w - 2.0 * pad;
        let mut y = r.y + pad - off;
        self.heading(ui, x, y, title, sub);
        y += 70.0;
        if let Some(hit) = ferrite_ui::search::find(&self.query).first() {
            if hit.software() {
                ui.text_in(
                    &format!(
                        "{}  ·  Suggested alternatives from the catalogue",
                        hit.label
                    ),
                    Rect::new(x, y, iw, 30.),
                    text::SMALL,
                    FontWeight::Medium,
                    t.text_dim,
                    false,
                );
            } else {
                let label = format!("Open Settings  ›  {}", hit.label);
                let width = ui.glyph_button_width(&label);
                if ui.glyph_button(
                    "settings-hit",
                    Glyph::Search,
                    &label,
                    Rect::new(x, y, width, 32.),
                    true,
                ) {
                    let _ = std::process::Command::new("ferrite-settings")
                        .args([hit.page, "--focus", hit.label])
                        .spawn();
                }
            }
            y += 44.;
        }
        y = self.cards(ui, Rect::new(x, y, iw, 0.0), list);
        // Searching: offer Fedora's other packages.
        if !self.query.trim().is_empty() {
            y += space::XL;
            let q = self.query.trim().to_string();
            match &self.pkg_search {
                Some((sq, Some(Ok(pkgs)))) if *sq == q => {
                    let pkgs = pkgs.clone();
                    ui.draw_text("Packages", x, y, text::TITLE3, FontWeight::Semibold, t.text);
                    ui.draw_text(
                        &format!("{} packages", pkgs.len()),
                        x + 110.0,
                        y + 6.0,
                        text::SMALL,
                        FontWeight::Regular,
                        t.text_dim,
                    );
                    y += 40.0;
                    for (name, summary) in pkgs.iter() {
                        let row = Rect::new(x, y, iw, 48.0);
                        if row.bottom() > r.y && row.y < r.bottom() {
                            ui.fill(
                                Rect::new(row.x, row.bottom() - 1.0, row.w, 1.0),
                                0.0,
                                t.separator,
                            );
                            ui.glyph(
                                Glyph::Package,
                                Rect::new(row.x + 4.0, row.y + 14.0, 20.0, 20.0),
                                t.text_dim,
                            );
                            ui.draw_text(
                                name,
                                row.x + 40.0,
                                row.y + 6.0,
                                text::BODY,
                                FontWeight::Medium,
                                t.text,
                            );
                            ui.text_in(
                                summary,
                                Rect::new(row.x + 40.0, row.y + 26.0, row.w - 200.0, 18.0),
                                text::CAPTION,
                                FontWeight::Regular,
                                t.text_dim,
                                false,
                            );
                            let st = if self.busy_with(name) {
                                Status::Busy
                            } else if self.state.rpms.contains(name) {
                                Status::Installed
                            } else if self.state.layered.contains(name) {
                                Status::Pending
                            } else {
                                Status::Available
                            };
                            let br = Rect::new(
                                row.right() - 110.0,
                                row.y + (row.h - size::CONTROL_S) / 2.0,
                                110.0,
                                size::CONTROL_S,
                            );
                            match st {
                                Status::Available => {
                                    if ui.button_at("Install", br, ButtonKind::Secondary, true) {
                                        self.enqueue(Job::InstallRpm(vec![name.clone()]));
                                    }
                                }
                                Status::Busy => ui.text_center(
                                    "Working…",
                                    br,
                                    text::SMALL,
                                    FontWeight::Medium,
                                    t.text_dim,
                                ),
                                Status::Installed => ui.text_center(
                                    "Installed",
                                    br,
                                    text::SMALL,
                                    FontWeight::Medium,
                                    t.text_dim,
                                ),
                                Status::Pending => ui.text_center(
                                    "After restart",
                                    br,
                                    text::SMALL,
                                    FontWeight::Medium,
                                    t.text_dim,
                                ),
                            }
                        }
                        y += 48.0;
                    }
                    if pkgs.is_empty() {
                        ui.draw_text(
                            "No other packages match.",
                            x,
                            y,
                            text::BODY,
                            FontWeight::Regular,
                            t.text_dim,
                        );
                        y += 30.0;
                    }
                }
                Some((sq, Some(Err(e)))) if *sq == q => {
                    let e = e.clone();
                    ui.draw_text(
                        &format!("Couldn't search packages: {e}"),
                        x,
                        y,
                        text::BODY,
                        FontWeight::Regular,
                        t.danger,
                    );
                    y += 30.0;
                }
                Some((sq, None)) if *sq == q => {
                    ui.draw_text(
                        "Searching packages… (the first search downloads the package list)",
                        x,
                        y,
                        text::BODY,
                        FontWeight::Regular,
                        t.text_dim,
                    );
                    ui.mem.animating = true;
                    y += 30.0;
                }
                _ => {
                    let label = format!("Search all packages for “{q}”");
                    let bw = ui.glyph_button_width(&label);
                    if ui.glyph_button(
                        "pkgsearch",
                        Glyph::Search,
                        &label,
                        Rect::new(x - 8.0, y, bw, 32.0),
                        true,
                    ) {
                        let (tx, rx) = channel();
                        let qq = q.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(backend::search_packages(&qq));
                        });
                        self.pkg_search = Some((q.clone(), None));
                        self.pkg_rx = Some(rx);
                    }
                    y += 40.0;
                }
            }
        }
        ui.clip_text(None);
        let used = y + off - r.y + pad;
        ui.mem_set_content(key, used);
        ui.scrollbar(key, r, used);
    }

    /// App cards in a grid starting at r.x, r.y; returns the y below them.
    fn cards(&mut self, ui: &mut Ui, r: Rect, list: &[usize]) -> f32 {
        let gap = space::M;
        let cols = ((r.w + gap) / (CARD_W + gap)).floor().max(1.0) as usize;
        let cw = (r.w - gap * (cols - 1) as f32) / cols as f32;
        let clip = ui.clip_rect();
        for (n, &i) in list.iter().enumerate() {
            let cr = Rect::new(
                r.x + (n % cols) as f32 * (cw + gap),
                r.y + (n / cols) as f32 * (CARD_H + gap),
                cw,
                CARD_H,
            );
            if let Some(c) = clip
                && (cr.bottom() < c.y || cr.y > c.bottom())
            {
                continue;
            }
            self.card(ui, cr, i);
        }
        r.y + list.len().div_ceil(cols) as f32 * (CARD_H + gap)
    }

    fn card(&mut self, ui: &mut Ui, r: Rect, i: usize) {
        let t = ui.theme.clone();
        let a = self.apps[i].clone();
        let (hov, clicked) = ui.interact_at(&format!("card:{}:{}", a.source.label(), a.id), r);
        ui.fill(r, radius::L, if hov { t.surface_hover } else { t.surface });
        let ir = Rect::new(r.x + space::L, r.y + (r.h - 52.0) / 2.0, 52.0, 52.0);
        match self.icon(&a.icon) {
            Some(img) => ui.image(&img, ir),
            None => ui.letter_tile(&a.name, ir),
        }
        let tx = ir.right() + space::M;
        let tw = r.right() - tx - space::M;
        ui.text_in(
            &a.name,
            Rect::new(tx, r.y + 16.0, tw, 22.0),
            text::BODY,
            FontWeight::Semibold,
            t.text,
            false,
        );
        ui.text_in(
            &a.summary,
            Rect::new(tx, r.y + 38.0, tw, 20.0),
            text::SMALL,
            FontWeight::Regular,
            t.text_dim,
            false,
        );
        let (tag, color) = match self.status(&a) {
            Status::Installed => ("Installed".to_string(), t.success),
            Status::Pending => ("After restart".to_string(), t.text_dim),
            Status::Busy => ("Working…".to_string(), t.accent),
            Status::Available => (a.source.label().to_string(), t.text_faint),
        };
        ui.draw_text(
            &tag,
            tx,
            r.y + 62.0,
            text::CAPTION,
            FontWeight::Medium,
            color,
        );
        if clicked {
            self.go(Page::Details(i));
        }
    }

    fn details(&mut self, ui: &mut Ui, r: Rect, i: usize) {
        let t = ui.theme.clone();
        let Some(a) = self.apps.get(i).cloned() else {
            return;
        };
        let key = "details";
        let est = ui.mem_content(key).unwrap_or(r.h);
        let off = ui.scroll_update(key, r, est);
        ui.clip_text(Some(r));
        let pad = space::XXL;
        let x = r.x + pad;
        let iw = (r.w - 2.0 * pad).min(860.0);
        let mut y = r.y + pad - off;
        let ir = Rect::new(x, y + 6.0, 112.0, 112.0);
        match self.icon(&a.icon) {
            Some(img) => ui.image(&img, ir),
            None => ui.letter_tile(&a.name, ir),
        }
        let tx = ir.right() + space::XL;
        ui.draw_text(&a.name, tx, y + 6.0, text::TITLE1, FontWeight::Bold, t.text);
        let by = if a.developer.is_empty() {
            a.source.label().to_string()
        } else {
            format!("{} · {}", a.developer, a.source.label())
        };
        ui.draw_text(
            &by,
            tx,
            y + 48.0,
            text::BODY,
            FontWeight::Regular,
            t.text_dim,
        );
        // Actions.
        let st = self.status(&a);
        let mut bx = tx;
        let bby = y + 82.0;
        match st {
            Status::Available => {
                let bw = ui.button_width("Install").max(120.0);
                if ui.button_at(
                    "Install",
                    Rect::new(bx, bby, bw, size::CONTROL),
                    ButtonKind::Primary,
                    true,
                ) {
                    self.install(&a);
                }
            }
            Status::Busy => {
                let label = self
                    .active()
                    .find(|r| r.job.concerns(&a.package))
                    .map(|r| r.job.label())
                    .unwrap_or_else(|| "Waiting".into());
                ui.draw_text(
                    &format!("{label}…"),
                    bx,
                    bby + 10.0,
                    text::BODY,
                    FontWeight::Medium,
                    t.accent,
                );
            }
            Status::Installed => {
                let bw = ui.button_width("Open").max(110.0);
                if ui.button_at(
                    "Open",
                    Rect::new(bx, bby, bw, size::CONTROL),
                    ButtonKind::Primary,
                    true,
                ) {
                    self.open(&a);
                }
                bx += bw + space::S;
                let rw = ui.button_width("Remove");
                if ui.button_at(
                    "Remove",
                    Rect::new(bx, bby, rw, size::CONTROL),
                    ButtonKind::Secondary,
                    true,
                ) {
                    self.confirm_job = Some(self.remove_job(&a));
                }
            }
            Status::Pending => {
                ui.draw_text(
                    "Takes effect after a restart.",
                    bx,
                    bby + 10.0,
                    text::BODY,
                    FontWeight::Medium,
                    t.text_dim,
                );
            }
        }
        y += 140.0;
        ui.draw_text(&a.summary, x, y, text::TITLE3, FontWeight::Medium, t.text);
        y += 40.0;
        // Description.
        for p in &a.description {
            let indent = if p.starts_with('•') { 16.0 } else { 0.0 };
            let lines = ui.wrap(p, iw - indent, text::BODY, FontWeight::Regular);
            for l in lines {
                ui.draw_text(
                    &l,
                    x + indent,
                    y,
                    text::BODY,
                    FontWeight::Regular,
                    t.text_dim,
                );
                y += 22.0;
            }
            y += if p.starts_with('•') { 2.0 } else { 10.0 };
        }
        y += space::L;
        // Facts.
        let facts = [
            ("Package", a.package.clone()),
            (
                "Source",
                match a.source {
                    Source::Fedora => "Ferrite system package".to_string(),
                    Source::Flathub => "Flathub, sandboxed".to_string(),
                },
            ),
            ("License", a.license.clone()),
            ("Website", a.homepage.clone()),
        ];
        let card = Rect::new(x, y, iw, 0.0);
        let rows: Vec<_> = facts.iter().filter(|(_, v)| !v.is_empty()).collect();
        let ch = rows.len() as f32 * 40.0;
        ui.fill(Rect::new(card.x, card.y, card.w, ch), radius::L, t.surface);
        for (n, (k, v)) in rows.iter().enumerate() {
            let rr = Rect::new(
                card.x + space::L,
                card.y + n as f32 * 40.0,
                card.w - 2.0 * space::L,
                40.0,
            );
            if n > 0 {
                ui.fill(Rect::new(rr.x, rr.y, rr.w, 1.0), 0.0, t.separator);
            }
            ui.text_in(
                k,
                Rect::new(rr.x, rr.y, 140.0, rr.h),
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            ui.text_in(
                v,
                Rect::new(rr.x + 140.0, rr.y, rr.w - 140.0, rr.h),
                text::BODY,
                FontWeight::Regular,
                t.text,
                false,
            );
        }
        y += ch + pad;
        ui.clip_text(None);
        let used = y + off - r.y;
        ui.mem_set_content(key, used);
        ui.scrollbar(key, r, used);
    }

    fn installed(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        // Catalogue apps that are installed (or about to be), then other layered packages.
        let list: Vec<usize> = (0..self.apps.len())
            .filter(|&i| {
                let a = &self.apps[i];
                match a.source {
                    Source::Fedora => {
                        self.state.layered.contains(&a.package)
                            || self.state.flatpaks.contains(&a.package)
                    }
                    Source::Flathub => self.state.flatpaks.contains(&a.package),
                }
            })
            .collect();
        let others: Vec<String> = {
            let mut v: Vec<String> = self
                .state
                .layered
                .iter()
                .filter(|p| !self.apps.iter().any(|a| &a.package == *p))
                .cloned()
                .collect();
            v.sort();
            v
        };
        let key = "installed";
        let est = ui.mem_content(key).unwrap_or(r.h);
        let off = ui.scroll_update(key, r, est);
        ui.clip_text(Some(r));
        let pad = space::XL;
        let x = r.x + pad;
        let iw = r.w - 2.0 * pad;
        let mut y = r.y + pad - off;
        self.heading(
            ui,
            x,
            y,
            "Installed",
            "What you added on top of Ferrite. It stays through system updates.",
        );
        y += 70.0;
        if list.is_empty() && others.is_empty() {
            ui.scope(Rect::new(x, y, iw, 220.0), |ui| {
                ui.empty_state(
                    "Nothing added yet",
                    "Apps you install from Osmium, or with `dnf install`, show up here.",
                )
            });
            y += 220.0;
        }
        y = self.cards(ui, Rect::new(x, y, iw, 0.0), &list);
        if !others.is_empty() {
            y += space::L;
            ui.draw_text(
                "Other packages",
                x,
                y,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            y += 40.0;
            for name in others {
                let row = Rect::new(x, y, iw, 44.0);
                ui.fill(
                    Rect::new(row.x, row.bottom() - 1.0, row.w, 1.0),
                    0.0,
                    t.separator,
                );
                ui.glyph(
                    Glyph::Package,
                    Rect::new(row.x + 4.0, row.y + 12.0, 20.0, 20.0),
                    t.text_dim,
                );
                ui.draw_text(
                    &name,
                    row.x + 40.0,
                    row.y + 12.0,
                    text::BODY,
                    FontWeight::Medium,
                    t.text,
                );
                let br = Rect::new(
                    row.right() - 110.0,
                    row.y + (row.h - size::CONTROL_S) / 2.0,
                    110.0,
                    size::CONTROL_S,
                );
                if self.busy_with(&name) {
                    ui.text_center("Working…", br, text::SMALL, FontWeight::Medium, t.text_dim);
                } else if ui.button_at("Remove", br, ButtonKind::Secondary, true) {
                    self.confirm_job = Some(Job::RemoveRpm {
                        name: name.clone(),
                        layered: true,
                    });
                }
                y += 44.0;
            }
        }
        ui.clip_text(None);
        let used = y + off - r.y + pad;
        ui.mem_set_content(key, used);
        ui.scrollbar(key, r, used);
    }

    fn updates_page(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        let pad = space::XL;
        let x = r.x + pad;
        let iw = (r.w - 2.0 * pad).min(760.0);
        let mut y = r.y + pad;
        self.heading(
            ui,
            x,
            y,
            "Updates",
            "Ferrite reuses cached layers and applies system updates atomically at restart.",
        );
        y += 76.0;
        let card = Rect::new(x, y, iw, 150.0);
        ui.fill(card, radius::L, t.surface);
        ui.glyph(
            Glyph::Disk,
            Rect::new(card.x + space::L, card.y + space::L, 28.0, 28.0),
            t.accent,
        );
        let ver = if self.state.version.is_empty() {
            "Ferrite".to_string()
        } else {
            format!("Ferrite {}", self.state.version)
        };
        ui.draw_text(
            &ver,
            card.x + 64.0,
            card.y + space::L - 2.0,
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
        if !self.state.image.is_empty() {
            ui.text_in(
                &self.state.image,
                Rect::new(card.x + 64.0, card.y + space::L + 26.0, card.w - 80.0, 18.0),
                text::CAPTION,
                FontWeight::Regular,
                t.text_faint,
                false,
            );
        }
        let checking = self
            .running
            .as_ref()
            .is_some_and(|r| r.job == Job::CheckUpdates);
        let updating = self.running.as_ref().is_some_and(|r| r.job == Job::Update);
        let (status, color) = if checking {
            ("Checking…".to_string(), t.text_dim)
        } else if updating {
            (
                "Downloading and preparing the update…".to_string(),
                t.text_dim,
            )
        } else if self.state.packages_first {
            (
                "Restart for app changes first, then restart again for the system update."
                    .to_string(),
                t.accent,
            )
        } else if self.state.restart_pending {
            (
                "Restart to use the pending system image.".to_string(),
                t.accent,
            )
        } else {
            match &self.updates {
                None => ("Not checked yet".to_string(), t.text_dim),
                Some(Ok(m)) => (
                    m.clone(),
                    if m.starts_with("Everything") {
                        t.success
                    } else {
                        t.accent
                    },
                ),
                Some(Err(e)) => (e.clone(), t.danger),
            }
        };
        ui.text_in(
            &status,
            Rect::new(card.x + 64.0, card.y + 74.0, card.w - 80.0, 22.0),
            text::BODY,
            FontWeight::Medium,
            color,
            false,
        );
        let available = matches!(&self.updates, Some(Ok(m)) if !m.starts_with("Everything"));
        let by = card.bottom() - space::L - size::CONTROL_S;
        let mut bx = card.x + 64.0;
        let cw = ui.button_width("Check again");
        if ui.button_at(
            if self.updates.is_none() {
                "Check now"
            } else {
                "Check again"
            },
            Rect::new(bx, by, cw, size::CONTROL_S),
            ButtonKind::Secondary,
            !checking && !updating,
        ) {
            self.enqueue(Job::CheckUpdates);
        }
        bx += cw + space::S;
        if available && !self.state.restart_pending {
            let uw = ui.button_width("Download update");
            if ui.button_at(
                "Download update",
                Rect::new(bx, by, uw, size::CONTROL_S),
                ButtonKind::Primary,
                !updating,
            ) {
                self.enqueue(Job::Update);
            }
        }
        y += card.h + space::XL;
        ui.draw_text(
            "From a terminal: ferrite update",
            x,
            y,
            text::SMALL,
            FontWeight::Regular,
            t.text_faint,
        );
        y += 42.;
        if let Some(target) = &self.state.rollback {
            let card = Rect::new(x, y, iw, 102.);
            ui.fill(card, radius::L, t.surface);
            ui.draw_text(
                "Previous system image",
                x + space::L,
                y + 18.,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            ui.text_in(
                "Use the previous image at the next restart.",
                Rect::new(x + space::L, y + 52., iw - 190., 26.),
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            if ui.button_at(
                "Roll back…",
                Rect::new(card.right() - 144., y + 32., 124., size::CONTROL),
                ButtonKind::Secondary,
                self.running.is_none() && !self.restarting,
            ) {
                self.confirm_job = Some(Job::Rollback(target.clone()));
            }
        }
    }
}

impl Osmium {
    fn drivers_page(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        let key = "drivers";
        let est = ui.mem_content(key).unwrap_or(r.h);
        let off = ui.scroll_update(key, r, est);
        ui.clip_text(Some(r));
        let pad = space::XL;
        let x = r.x + pad;
        let iw = (r.w - 2.0 * pad).min(860.0);
        let mut y = r.y + pad - off;
        self.heading(
            ui,
            x,
            y,
            "Drivers",
            "Linux brings the drivers for almost all hardware. This is what's in the computer, and what Ferrite can still add.",
        );
        let scanning = self.drivers_rx.is_some();
        let cw = ui.button_width("Check again");
        if ui.button_at(
            "Check again",
            Rect::new(x + iw - cw, y, cw, size::CONTROL_S),
            ButtonKind::Secondary,
            !scanning,
        ) {
            self.scan_drivers();
        }
        y += 76.0;
        let Some(scan) = self.drivers.clone() else {
            ui.spinner(x + 10.0, y + 10.0, 8.0);
            ui.draw_text(
                "Looking at the hardware…",
                x + 30.0,
                y + 1.0,
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
            );
            ui.clip_text(None);
            return;
        };

        // What Ferrite can add.
        let mut cards: Vec<(Option<Job>, String, String, &str)> = scan
            .fixes
            .iter()
            .map(|f| {
                let body = match f {
                    drivers::Fix::Nvidia { gpu } => {
                        let mut b = format!(
                            "Faster graphics and games on the {gpu}, with NVIDIA's own driver from RPM Fusion. It's built for this computer while it installs, and starts after a restart."
                        );
                        if scan.secure_boot {
                            b.push_str(" Secure Boot is on: the driver won't load until it is turned off in the computer's firmware settings.");
                        }
                        b
                    }
                    drivers::Fix::BroadcomWifi { card } => format!(
                        "The {card} has no driver yet. Broadcom's driver comes from RPM Fusion and starts after a restart."
                    ),
                    drivers::Fix::IntelVideo { gpu } => format!(
                        "Lets the {gpu} play videos in hardware: smoother playback and longer battery life."
                    ),
                    drivers::Fix::Firmware { package, file } => format!(
                        "A device asked for {file}, which isn't installed. It's in {package}."
                    ),
                };
                (Some(Job::Driver(f.clone())), f.title().to_string(), body, "Install")
            })
            .collect();
        if !scan.firmware_updates.is_empty() {
            cards.push((
                Some(Job::FirmwareUpdate),
                "Firmware updates".into(),
                format!(
                    "Newer firmware from the maker for: {}. Some updates are installed while the computer restarts.",
                    scan.firmware_updates.join(", ")
                ),
                "Update",
            ));
        }
        if cards.is_empty() {
            let row = Rect::new(x, y, iw, 56.0);
            ui.fill(row, radius::L, t.surface);
            ui.glyph(
                Glyph::Check,
                Rect::new(row.x + space::L, row.y + 18.0, 20.0, 20.0),
                t.success,
            );
            ui.draw_text(
                "Every device has what it needs.",
                row.x + space::L + 32.0,
                row.y + 17.0,
                text::BODY,
                FontWeight::Medium,
                t.text,
            );
            y += row.h + space::XL;
        }
        for (job, title, body, action) in cards {
            let lines = ui.wrap(
                &body,
                iw - 2.0 * space::L - 150.0,
                text::SMALL,
                FontWeight::Regular,
            );
            let h = 2.0 * space::L + 26.0 + lines.len() as f32 * 20.0;
            let card = Rect::new(x, y, iw, h);
            ui.fill(card, radius::L, t.surface);
            ui.draw_text(
                &title,
                card.x + space::L,
                card.y + space::L,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            for (i, l) in lines.iter().enumerate() {
                ui.draw_text(
                    l,
                    card.x + space::L,
                    card.y + space::L + 26.0 + i as f32 * 20.0,
                    text::SMALL,
                    FontWeight::Regular,
                    t.text_dim,
                );
            }
            let br = Rect::new(
                card.right() - space::L - 120.0,
                card.y + space::L,
                120.0,
                size::CONTROL_S,
            );
            let busy = job.as_ref().is_some_and(|j| {
                self.queue.contains(j) || self.running.as_ref().is_some_and(|r| &r.job == j)
            });
            if busy {
                ui.text_center("Working…", br, text::SMALL, FontWeight::Medium, t.text_dim);
            } else if ui.button_at(action, br, ButtonKind::Primary, true)
                && let Some(j) = job
            {
                self.enqueue(j);
            }
            y += h + space::M;
        }

        // Everything in the computer, by kind.
        y += space::L;
        let mut kind = None;
        for d in &scan.devices {
            if kind != Some(d.kind) {
                kind = Some(d.kind);
                y += space::M;
                ui.draw_text(
                    d.kind.title(),
                    x,
                    y,
                    text::SMALL,
                    FontWeight::Semibold,
                    t.text_dim,
                );
                y += 28.0;
            }
            let row = Rect::new(x, y, iw, 48.0);
            ui.fill(
                Rect::new(row.x, row.bottom() - 1.0, row.w, 1.0),
                0.0,
                t.separator,
            );
            let g = match d.kind {
                drivers::Kind::Graphics => Glyph::Display,
                drivers::Kind::Network => Glyph::Ethernet,
                drivers::Kind::Wireless | drivers::Kind::Bluetooth => Glyph::Wifi,
                drivers::Kind::Audio => Glyph::Volume,
                drivers::Kind::Camera => Glyph::Camera,
                drivers::Kind::Input => Glyph::Keyboard,
                drivers::Kind::Storage => Glyph::Disk,
                drivers::Kind::Usb => Glyph::Usb,
                drivers::Kind::Printer => Glyph::FileText,
                drivers::Kind::Other => Glyph::Cpu,
            };
            ui.glyph(
                g,
                Rect::new(row.x + 4.0, row.y + 14.0, 20.0, 20.0),
                t.text_dim,
            );
            let status_w = 190.0;
            ui.text_in(
                &d.name,
                Rect::new(row.x + 40.0, row.y + 6.0, row.w - 40.0 - status_w, 20.0),
                text::BODY,
                FontWeight::Medium,
                t.text,
                false,
            );
            ui.text_in(
                &d.vendor,
                Rect::new(row.x + 40.0, row.y + 26.0, row.w - 40.0 - status_w, 16.0),
                text::CAPTION,
                FontWeight::Regular,
                t.text_faint,
                false,
            );
            let (status, color) = match &d.driver {
                Some(drv) => (format!("Working · {drv}"), t.text_dim),
                None => ("No driver".to_string(), t.warning),
            };
            ui.text_in(
                &status,
                Rect::new(row.right() - status_w, row.y + 14.0, status_w, 20.0),
                text::SMALL,
                FontWeight::Regular,
                color,
                true,
            );
            y += row.h;
        }
        ui.clip_text(None);
        let used = y + off - r.y + pad;
        ui.mem_set_content(key, used);
        ui.scrollbar(key, r, used);
    }
}

fn demo() -> Osmium {
    let mut o = Osmium::new();
    o.demo = true;
    o.catalog_rx = None;
    o.state_rx = None;
    let mk = |id: &str, name: &str, pkg: &str, summary: &str, cats: &[&str], src: Source| Entry {
        id: id.into(),
        source: src,
        package: pkg.into(),
        name: name.into(),
        summary: summary.into(),
        description: vec![
            format!("{name} is free software, installed as a Ferrite system package."),
            "• Works with the files you already have".into(),
            "• Keeps working after system updates".into(),
        ],
        icon: None,
        categories: cats.iter().map(|s| s.to_string()).collect(),
        keywords: vec![],
        developer: "The community".into(),
        license: "GPL-3.0-or-later".into(),
        homepage: format!("https://{pkg}.org"),
        desktop_id: String::new(),
    };
    o.apps = vec![
        mk(
            "org.mozilla.firefox",
            "Firefox",
            "firefox",
            "Fast, private and safe web browser",
            &["Network", "WebBrowser"],
            Source::Fedora,
        ),
        mk(
            "org.gimp.GIMP",
            "GIMP",
            "gimp",
            "Create images and edit photographs",
            &["Graphics"],
            Source::Fedora,
        ),
        mk(
            "org.inkscape.Inkscape",
            "Inkscape",
            "inkscape",
            "Vector graphics editor",
            &["Graphics"],
            Source::Fedora,
        ),
        mk(
            "org.blender.Blender",
            "Blender",
            "blender",
            "3D modelling, animation and rendering",
            &["Graphics", "3DGraphics"],
            Source::Fedora,
        ),
        mk(
            "org.kde.krita",
            "Krita",
            "krita",
            "Digital painting",
            &["Graphics"],
            Source::Fedora,
        ),
        mk(
            "io.mpv.Mpv",
            "mpv",
            "mpv",
            "A free, open source, and cross-platform media player",
            &["AudioVideo"],
            Source::Fedora,
        ),
        mk(
            "org.mozilla.Thunderbird",
            "Thunderbird",
            "thunderbird",
            "Email, calendar and chat",
            &["Network", "Email"],
            Source::Fedora,
        ),
        mk(
            "org.keepassxc.KeePassXC",
            "KeePassXC",
            "keepassxc",
            "Password manager",
            &["Utility"],
            Source::Fedora,
        ),
    ];
    o.index_catalog();
    o.state.rpms.insert("firefox".into());
    o.state.layered.insert("firefox".into());
    o.state.layered.insert("htop".into());
    o.state.version = "45.20261212".into();
    o.state.image = "ghcr.io/ferrite/ferrite:45".into();
    o.queue.clear();
    o.running = Some(Running {
        job: Job::InstallRpm(vec!["inkscape".into()]),
        rx: channel().1,
        line: "Downloading 38.2 MB".into(),
        fraction: Some(0.3),
        started: Instant::now(),
    });
    o
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = demo();
        let _ = ferrite_ui::render_png(&mut app, 1200, 760, &dir.join("osmium.png"));
        app.page = Page::Details(1);
        app.history = vec![Page::Explore];
        let _ = ferrite_ui::render_png(&mut app, 1200, 760, &dir.join("osmium-details.png"));
        app.page = Page::Installed;
        app.running = None;
        let _ = ferrite_ui::render_png(&mut app, 1200, 760, &dir.join("osmium-installed.png"));
        app.page = Page::Drivers;
        app.drivers = Some(drivers::demo());
        let _ = ferrite_ui::render_png(&mut app, 1200, 760, &dir.join("osmium-drivers.png"));
        return;
    }
    let options = WindowOptions {
        title: "Osmium".into(),
        app_id: "org.ferrite.Osmium".into(),
        size: (1200, 760),
        fullscreen: false,
    };
    let mut app = Osmium::new();
    if let Some(args) = args.windows(2).find(|a| a[0] == "--search") {
        app.query = args[1].clone();
    }
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("osmium: {e}");
        std::process::exit(1);
    }
}
