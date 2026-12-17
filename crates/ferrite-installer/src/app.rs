//! The installer's screens.

use std::sync::mpsc::{Receiver, channel};

use ferrite_ui::theme::text;
use ferrite_ui::{
    ButtonKind, FontWeight, Glyph, Key, Rect, StepState, Ui, canvas, radius, size, space,
};

use crate::disks::{self, Disk};
use crate::install::{self, Plan, Progress};
use crate::layout::{self, Found, Place};
use crate::network::{Latest, Network};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Welcome,
    Network,
    Disk,
    Account,
    Review,
    Installing,
    Done,
    Failed,
}

const NAV: [(Page, &str); 6] = [
    (Page::Welcome, "Welcome"),
    (Page::Network, "Network"),
    (Page::Disk, "Disk"),
    (Page::Account, "Account"),
    (Page::Review, "Review"),
    (Page::Installing, "Install"),
];

pub struct Config {
    pub source_image: String,
    pub target_image: String,
    pub dry_run: bool,
    pub version: String,
}

pub struct Installer {
    pub page: Page,
    pub config: Config,
    pub disks: Result<Vec<Disk>, String>,
    pub selected: Option<usize>,
    /// What's on each of them (in the order of `disks`).
    pub found: Vec<Found>,
    sequences: Vec<Option<u64>>,
    scan: Option<Receiver<Scan>>,
    /// What was picked for the selected disk.
    pub choice: Choice,
    /// How much of the other system's partition Ferrite gets, in GB.
    pub take: f32,
    pub network: Network,
    /// Get the newer version, if there is one.
    pub download: bool,
    pub encrypt: bool,
    pub recovery_key: Option<String>,
    /// How high the page's content was when it was last drawn.
    content_h: f32,
    pub full_name: String,
    pub username: String,
    username_edited: bool,
    pub password: String,
    pub confirm: String,
    pub hostname: String,
    pub step: usize,
    pub log: Vec<String>,
    pub error: Option<String>,
    progress: Option<Receiver<Progress>>,
    exit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Nothing yet: erasing is never picked for anyone.
    None,
    Shrink,
    Free,
    Erase,
}

/// What a look at all disks brought up.
type Scan = (Result<Vec<Disk>, String>, Vec<Option<u64>>, Vec<Found>);

fn scan() -> Scan {
    let disks = disks::list();
    let mut sequences = Vec::new();
    let mut found = Vec::new();
    for d in disks.iter().flatten() {
        let seq = disks::sequence(&d.path);
        sequences.push(seq);
        let blank = disks::check_blank(&d.path, seq).is_ok();
        found.push(layout::look(&d.path, d.size, blank));
    }
    (disks, sequences, found)
}

/// Is `s` fine for unlocking the disk? At that point only the plain letters
/// of a keyboard can be typed.
pub fn unlocks(s: &str) -> bool {
    s.len() >= 8 && s.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
}

impl Installer {
    pub fn new(config: Config) -> Self {
        Self {
            page: Page::Welcome,
            config,
            disks: Ok(Vec::new()),
            selected: None,
            found: vec![],
            sequences: vec![],
            scan: None,
            choice: Choice::None,
            take: 0.0,
            network: Network::default(),
            download: true,
            encrypt: true,
            recovery_key: None,
            content_h: 0.0,
            full_name: String::new(),
            username: String::new(),
            username_edited: false,
            password: String::new(),
            confirm: String::new(),
            hostname: "ferrite".into(),
            step: 0,
            log: Vec::new(),
            error: None,
            progress: None,
            exit: false,
        }
    }

    pub fn refresh_disks(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan());
        });
        self.scan = Some(rx);
        self.disks = Ok(Vec::new());
        self.found.clear();
        self.select(None);
    }

    fn scanned(&mut self, (disks, sequences, found): Scan) {
        self.scan = None;
        let only = disks.as_ref().is_ok_and(|d| d.len() == 1).then_some(0);
        (self.disks, self.sequences, self.found) = (disks, sequences, found);
        self.select(only);
    }

    /// Pick a disk, and what's kind to whatever is on it.
    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i;
        self.choice = match i.and_then(|i| self.found.get(i)) {
            Some(f) if f.blank => Choice::Erase,
            Some(f) if f.free.is_some() => Choice::Free,
            Some(Found {
                shrink: Some(s), ..
            }) => {
                let gb = s.room as f32 / 1e9;
                self.take = (gb / 2.0).clamp(layout::MIN_ROOM as f32 / 1e9, gb);
                Choice::Shrink
            }
            _ => Choice::None,
        };
        // Both may be possible: the slider needs its place either way.
        if let Some(s) = self.found().and_then(|f| f.shrink.as_ref()) {
            let gb = s.room as f32 / 1e9;
            self.take = (gb / 2.0).clamp(layout::MIN_ROOM as f32 / 1e9, gb);
        }
    }

    fn found(&self) -> Option<&Found> {
        self.found.get(self.selected?)
    }

    fn place(&self) -> Option<Place> {
        let f = self.found()?;
        match self.choice {
            Choice::None => None,
            Choice::Erase => Some(Place::Erase),
            Choice::Free => f.free.map(Place::Free),
            Choice::Shrink => {
                let s = f.shrink.clone()?;
                let take = ((self.take as f64 * 1e9) as u64).clamp(layout::MIN_ROOM, s.room);
                Some(Place::Shrink(s, take / layout::MIB * layout::MIB))
            }
        }
    }

    /// The names of what's on the selected disk, for a sentence.
    fn neighbours(&self) -> String {
        match self.found().map(|f| f.systems.as_slice()) {
            None | Some([]) => "what's there".into(),
            Some(names) => names.join(" and "),
        }
    }

    /// The version that will be downloaded.
    fn newer(&self) -> Option<&str> {
        match &self.network.latest {
            Latest::Newer(v, _) if self.download => Some(v),
            _ => None,
        }
    }

    fn disk(&self) -> Option<&Disk> {
        self.disks.as_ref().ok()?.get(self.selected?)
    }

    fn selected_sequence(&self) -> Option<u64> {
        self.sequences.get(self.selected?).copied().flatten()
    }
}

fn account_problem(
    full_name: &str,
    u: &str,
    password: &str,
    confirm: &str,
    h: &str,
) -> Option<&'static str> {
    {
        if full_name.trim().is_empty() {
            return Some("Enter your name.");
        }
        let valid_user = !u.is_empty()
            && u.len() <= 32
            && u.chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && u.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if !valid_user {
            return Some(
                "Usernames use lowercase letters, digits, - and _, and start with a letter.",
            );
        }
        if [
            "root",
            "bin",
            "daemon",
            "adm",
            "nobody",
            "wheel",
            "ferrite-installer",
        ]
        .contains(&u)
        {
            return Some("That username is reserved.");
        }
        if password.is_empty() {
            return Some("Choose a password.");
        }
        if password != confirm {
            return Some("The passwords don't match.");
        }
        if h.is_empty()
            || h.len() > 63
            || !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || h.starts_with('-')
        {
            return Some("Computer names use letters, digits and -.");
        }
        None
    }
}

impl Installer {
    fn start_install(&mut self) {
        let (Some(disk), Some(place)) = (self.disk(), self.place()) else {
            return;
        };
        let plan = Plan {
            disk: disk.path.clone(),
            place,
            sequence: self.selected_sequence(),
            passphrase: self.encrypt.then(|| self.password.clone()),
            source_image: self.config.source_image.clone(),
            online: self.newer().is_some(),
            target_image: self.config.target_image.clone(),
            username: self.username.clone(),
            full_name: self.full_name.trim().to_string(),
            password: std::mem::take(&mut self.password),
            hostname: self.hostname.clone(),
            dry_run: self.config.dry_run,
        };
        self.confirm.clear();
        let (tx, rx) = channel();
        std::thread::spawn(move || install::run(plan, tx));
        self.progress = Some(rx);
        self.step = 0;
        self.log.clear();
        self.error = None;
        self.page = Page::Installing;
    }
}

impl ferrite_ui::App for Installer {
    fn poll(&mut self) -> bool {
        let mut changed = false;
        if self.page == Page::Network {
            changed |= self
                .network
                .poll(&self.config.version, &self.config.target_image);
        }
        if let Some(Ok(s)) = self.scan.as_ref().map(Receiver::try_recv) {
            self.scanned(s);
            changed = true;
        }
        let Some(rx) = &self.progress else {
            return changed;
        };
        while let Ok(p) = rx.try_recv() {
            changed = true;
            match p {
                Progress::Step(s) => self.step = s,
                Progress::Log(l) => {
                    self.log.push(l);
                    if self.log.len() > 500 {
                        self.log.drain(..100);
                    }
                }
                Progress::Done(key) => {
                    self.recovery_key = key;
                    self.page = Page::Done;
                }
                Progress::Failed(e) => {
                    self.error = Some(e);
                    self.page = Page::Failed;
                }
            }
        }
        changed
    }

    fn should_exit(&self) -> bool {
        self.exit
    }

    fn frame(&mut self, ui: &mut Ui) {
        let full = ui.area;
        let t = ui.theme.clone();
        // Sidebar: the mark, the name, the steps.
        let side = Rect::new(0.0, 0.0, 264.0, full.h);
        ui.fill(side, 0.0, t.chrome);
        ui.fill(
            Rect::new(side.right() - 1.0, 0.0, 1.0, full.h),
            0.0,
            t.separator,
        );
        let pad = space::XL;
        ui.logo(side.x + pad + 18.0, 56.0, 36.0);
        ui.draw_text(
            "Ferrite",
            side.x + pad + 46.0,
            36.0,
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
        let ver = format!("Installer · {}", self.config.version);
        ui.draw_text(
            &ver,
            side.x + pad + 46.0,
            60.0,
            text::SMALL,
            FontWeight::Regular,
            t.text_dim,
        );
        let current = NAV
            .iter()
            .position(|(p, _)| *p == self.page)
            .unwrap_or(NAV.len() - 1);
        ui.scope(
            Rect::new(side.x + pad, 118.0, side.w - 2.0 * pad, 300.0),
            |ui| {
                for (i, (_, label)) in NAV.iter().enumerate() {
                    let state = match (i.cmp(&current), self.page) {
                        (_, Page::Done) => StepState::Done,
                        (std::cmp::Ordering::Equal, Page::Failed) => StepState::Failed,
                        (std::cmp::Ordering::Less, _) => StepState::Done,
                        (std::cmp::Ordering::Equal, _) => StepState::Current,
                        _ => StepState::Todo,
                    };
                    ui.step(label, state);
                    ui.space(space::XS);
                }
            },
        );
        if self.config.dry_run {
            let r = Rect::new(side.x + pad, full.h - pad - 32.0, side.w - 2.0 * pad, 32.0);
            ui.fill(r, radius::M, t.accent_subtle);
            ui.text_in(
                "Dry run: nothing is written",
                Rect::new(r.x + space::M, r.y, r.w - space::XL, r.h),
                text::SMALL,
                FontWeight::Medium,
                t.accent.mix(t.text, 0.3),
                false,
            );
        }

        // Content column, and the footer with the page's buttons.
        let left = side.right() + space::XXXL + 16.0;
        let width = (full.w - left - space::XXXL - 16.0).clamp(320.0, size::CONTENT_MAX - 40.0);
        let footer_h = FOOTER;
        let content = Rect::new(left, 64.0, width, full.h - 64.0 - footer_h - space::L);
        ui.fill(
            Rect::new(side.right(), full.h - footer_h, full.w - side.right(), 1.0),
            0.0,
            t.separator,
        );
        let nav = Rect::new(
            left,
            full.h - footer_h + (footer_h - size::CONTROL) / 2.0,
            width,
            size::CONTROL,
        );

        // Enter = primary action on the page.
        let enter = ui.input.keys.contains(&Key::Enter);

        match self.page {
            Page::Welcome => {
                ui.scope(content, |ui| {
                    ui.page_header(
                        "Welcome to Ferrite",
                        "This puts Ferrite on this computer, beside another system or on its own. It takes a few minutes.",
                    );
                    ui.group("about", |ui| {
                        ui.info_row("Version", &self.config.version);
                        ui.info_row("Architecture", std::env::consts::ARCH);
                    });
                });
                if self.nav(ui, nav, None, "Continue", ButtonKind::Primary, true) || enter {
                    self.page = Page::Network;
                }
            }
            Page::Network => self.network_page(ui, content, nav, enter),
            Page::Disk => self.disk_page(ui, content, nav, enter),
            Page::Account => {
                let problem = ui.scope(content, |ui| {
                    ui.page_header(
                        "Create your account",
                        "You'll use it to sign in. It can run admin tasks with sudo.",
                    );
                    let half = (ui.area.w - space::L) / 2.0;
                    let pair = |ui: &mut Ui, f: &mut dyn FnMut(&mut Ui, bool)| {
                        let top = ui.cursor;
                        let area = ui.area;
                        let mut bottom = top;
                        for (i, x) in [area.x, area.x + half + space::L].into_iter().enumerate() {
                            ui.scope(Rect::new(x, top, half, 100.0), |ui| {
                                f(ui, i == 1);
                                bottom = bottom.max(ui.cursor);
                            });
                        }
                        ui.cursor = bottom;
                    };
                    let mut name_changed = false;
                    let mut user_changed = false;
                    pair(ui, &mut |ui, second| {
                        if second {
                            user_changed =
                                ui.text_field("Username", &mut self.username, "ada", false);
                        } else {
                            name_changed = ui.text_field(
                                "Full name",
                                &mut self.full_name,
                                "Ada Lovelace",
                                false,
                            );
                        }
                    });
                    if name_changed && !self.username_edited {
                        self.username = derive_username(&self.full_name);
                    }
                    if user_changed {
                        self.username_edited = true;
                    }
                    pair(ui, &mut |ui, second| {
                        if second {
                            ui.text_field("Confirm password", &mut self.confirm, "", true);
                        } else {
                            ui.text_field("Password", &mut self.password, "", true);
                        }
                    });
                    ui.scope(Rect::new(ui.area.x, ui.cursor, half, 100.0), |ui| {
                        ui.text_field("Computer name", &mut self.hostname, "ferrite", false);
                    });
                    ui.space(18.0 + space::S + size::CONTROL + 2.0 + space::M);
                    let problem = account_problem(
                        &self.full_name,
                        &self.username,
                        &self.password,
                        &self.confirm,
                        &self.hostname,
                    );
                    let problem = problem.or_else(|| {
                        (self.encrypt && !unlocks(&self.password)).then_some(
                            "To unlock the disk, the password needs 8 or more plain letters, digits or signs.",
                        )
                    });
                    ui.group("encrypt", |ui| {
                        ui.switch_row(
                            "Encrypt the disk",
                            "Your files stay private, even if the computer is stolen",
                            &mut self.encrypt,
                        );
                    });
 if self.encrypt {
 ui.hint("You enter this password every time the computer starts. You get a recovery key at the end.");
 }
                    let typed = !self.full_name.is_empty() || !self.password.is_empty();
                    if let (Some(p), true) = (problem, typed) {
                        ui.callout(p, t.warning);
                    }
                    problem
                });
                let ok = problem.is_none();
                if self.nav(
                    ui,
                    nav,
                    Some(Page::Disk),
                    "Continue",
                    ButtonKind::Primary,
                    ok,
                ) || (enter && ok)
                {
                    self.page = Page::Review;
                }
            }
            Page::Review => {
                let disk = self.disk().cloned();
                let erases = self.choice == Choice::Erase && !self.found().is_some_and(|f| f.blank);
                ui.scope(content, |ui| {
                    ui.page_header(
                        "Ready to install",
                        "Check that this is right; you can still go back.",
                    );
                    ui.group("review", |ui| {
                        ui.info_row(
                            "Disk",
                            &disk
                                .as_ref()
                                .map(|d| format!("{} · {}", d.title(), disks::human_size(d.size)))
                                .unwrap_or_default(),
                        );
                        ui.info_row(
                            "Account",
                            &format!("{} ({})", self.full_name.trim(), self.username),
                        );
                        ui.info_row("Computer name", &self.hostname);
                        let system = match self.newer() {
                            Some(v) => format!("Ferrite {v}, downloaded during the installation"),
                            None => format!("Ferrite {}", self.config.version),
                        };
                        ui.info_row("System", &system);
                        ui.info_row(
                            "Encryption",
                            if self.encrypt {
                                "On, unlocked with your password"
                            } else {
                                "Off"
                            },
                        );
                    });
                    let others = self.neighbours();
                    match self.place() {
                        Some(Place::Erase) if self.found().is_some_and(|f| f.blank) => {
                            ui.callout("The disk is empty. Ferrite uses all of it.", t.accent)
                        }
                        Some(Place::Erase) => ui.callout(
                            &format!(
                                "Everything on {} is erased, including {others}. This can't be undone.",
                                disk.as_ref().map_or("", |d| d.path.as_str()),
                            ),
                            t.danger,
                        ),
                        Some(Place::Free(r)) => ui.callout(
                            &format!(
                                "Ferrite goes into {} of unused space. {} stays as it is.",
                                disks::human_size(r.size),
                                capital(&others)
                            ),
                            t.accent,
                        ),
                        Some(Place::Shrink(_, take)) => ui.callout(
                            &format!(
                                "The partition of {others} is made {} smaller, and Ferrite goes there. Its files stay, but have a backup of anything important: a power cut at the wrong moment can damage them.",
                                disks::human_size(take)
                            ),
                            t.warning,
                        ),
                        None => {}
                    }
                });
                if self.nav(
                    ui,
                    nav,
                    Some(Page::Account),
                    if erases {
                        "Erase disk and install"
                    } else {
                        "Install Ferrite"
                    },
                    if erases {
                        ButtonKind::Danger
                    } else {
                        ButtonKind::Primary
                    },
                    true,
                ) {
                    self.start_install();
                }
            }
            Page::Installing => {
                ui.scope(content, |ui| {
                    ui.page_header(
                        "Installing Ferrite",
                        if self.newer().is_some() {
                            "The newest version is being downloaded, so this takes a while. Keep the computer on."
                        } else {
                            "This takes a few minutes. Keep the computer on."
                        },
                    );
                    ui.group("steps", |ui| {
                        let inner = Rect::new(
                            ui.area.x + space::L,
                            ui.cursor + space::S,
                            ui.area.w - 2.0 * space::L,
                            400.0,
                        );
                        let end = ui.scope(inner, |ui| {
                            for (i, s) in install::STEPS.iter().enumerate() {
                                let state = match i.cmp(&self.step) {
                                    std::cmp::Ordering::Less => StepState::Done,
                                    std::cmp::Ordering::Equal => StepState::Current,
                                    _ => StepState::Todo,
                                };
                                ui.step(s, state);
                            }
                            ui.space(space::M);
                            ui.progress(None);
                            ui.cursor
                        });
                        ui.cursor = end;
                    });
                    if let Some(last) = self.log.last() {
                        let line: String = last.chars().take(100).collect();
                        ui.hint(&line);
                    }
                });
            }
            Page::Done => {
                ui.scope(content, |ui| {
                    let r = ui.allocate(72.0);
                    canvas::fill_circle(ui.pix, r.x + 28.0, r.y + 28.0, 28.0, t.accent_subtle);
                    ui.glyph(Glyph::Check, Rect::new(r.x + 14.0, r.y + 14.0, 28.0, 28.0), t.accent);
                    ui.space(space::S);
                    ui.page_header(
                        "Ferrite is installed",
                        "Remove the installation media, then restart. Sign in with the account you just created.",
                    );
                    if let Some(key) = &self.recovery_key {
                        ui.section("Your recovery key");
                        ui.group("recovery", |ui| {
                            let half = key.len() / 2;
                            let r = ui.allocate(84.0);
                            for (i, part) in [&key[..half], &key[half + 1..]].iter().enumerate() {
                                let line = Rect::new(r.x, r.y + 12.0 + i as f32 * 30.0, r.w, 30.0);
                                ui.text_center(part, line, 20.0, FontWeight::Semibold, t.text);
                            }
                        });
                        ui.hint("Write this down now and keep it somewhere safe. It unlocks the disk if you forget your password, and it's never shown again. If you change your password later, the disk still opens with today's.");
                    }
                });
                if self.nav(ui, nav, None, "Restart now", ButtonKind::Primary, true) || enter {
                    if self.config.dry_run {
                        self.exit = true;
                    } else {
                        let _ = std::process::Command::new("systemctl")
                            .arg("reboot")
                            .spawn();
                    }
                }
            }
            Page::Failed => {
                let err = self.error.clone().unwrap_or_default();
                ui.scope(content, |ui| {
                    ui.page_header(
                        "Installation failed",
                        if self.choice == Choice::Erase {
                            "Nothing on this computer was changed except the disk you picked."
                        } else {
                            "The files of the other system on the disk weren't touched."
                        },
                    );
                    ui.callout(&err, t.danger);
                });
                if self.nav(ui, nav, None, "Try again", ButtonKind::Primary, true) {
                    // Partitions may have changed: look at the disks again.
                    self.refresh_disks();
                    self.page = Page::Disk;
                }
            }
        }
    }
}

impl Installer {
    /// Footer buttons: optional Back, and the page's main action at the right.
    fn nav(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        back: Option<Page>,
        label: &str,
        kind: ButtonKind,
        enabled: bool,
    ) -> bool {
        let mut items = Vec::new();
        if back.is_some() {
            items.push(("Back", ButtonKind::Secondary, true));
        }
        items.push((label, kind, enabled));
        match ui.buttons_at(r, &items) {
            Some(i) if back.is_some() && i == 0 => {
                self.page = back.unwrap();
                false
            }
            Some(_) => true,
            None => false,
        }
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

impl Installer {
    /// A page that scrolls when it's higher than the window.
    fn scrolled(&mut self, ui: &mut Ui, r: Rect, f: impl FnOnce(&mut Self, &mut Ui)) {
        let window_h = r.bottom() + FOOTER + space::L;
        let view = Rect::new(r.x, 0.0, r.w, r.bottom());
        let off = ui.scroll_update("page", view, self.content_h + r.y);
        self.content_h = ui.scope(Rect::new(r.x, r.y - off, r.w, 10_000.0), |ui| {
            let top = ui.cursor;
            f(self, ui);
            ui.cursor - top
        });
        // The buttons' place stays clear.
        let t = ui.theme.clone();
        let below = Rect::new(r.x - 8.0, r.bottom(), r.w + 16.0, window_h - r.bottom());
        ui.fill(below, 0.0, t.bg);
        let line = Rect::new(below.x, window_h - FOOTER, below.w, 1.0);
        ui.fill(line, 0.0, t.separator);
        ui.scrollbar("page", view, self.content_h + r.y);
    }

    fn network_page(&mut self, ui: &mut Ui, content: Rect, nav: Rect, enter: bool) {
        let t = ui.theme.clone();
        let mut join = None;
        self.scrolled(ui, content, |s, ui| {
            let n = &mut s.network;
            ui.page_header(
                "Connect to the internet",
                "Then you get the latest version of Ferrite. You can also skip this and update later.",
            );
            let connected = n.connected();
            if let Some(name) = &connected {
                let text = match &n.latest {
                    Latest::Unknown => format!("Connected to {name}. Asking for the latest version…"),
                    Latest::Here => format!("Connected to {name}. This installer already has the latest version."),
                    Latest::Newer(v, size) => format!(
                        "Connected to {name}. Ferrite {v} is available: {:.1} GB to download.",
                        *size as f64 / 1e9
                    ),
                    Latest::Unreachable => format!(
                        "Connected to {name}, but Ferrite's server can't be reached. The version on this installer is used."
                    ),
                };
                ui.callout(
                    &text,
                    if n.latest == Latest::Unreachable { t.warning } else { t.success },
                );
                if matches!(n.latest, Latest::Newer(..)) {
                    ui.group("download", |ui| {
                        ui.switch_row(
                            "Install the latest version",
                            "Off: use the one on this installer",
                            &mut s.download,
                        );
                    });
                }
                if n.latest == Latest::Unreachable
                    && ui.button("Ask again", ButtonKind::Secondary, true)
                {
                    n.check_again();
                }
            } else if !n.looked {
                ui.hint("Looking for networks…");
            } else if n.devices.iter().any(|d| d.kind == "ethernet") {
                ui.hint("Plug in an Ethernet cable, or choose a Wi-Fi network.");
            }
            if let Some(e) = &n.error {
                ui.callout(e, t.danger);
            }
            if n.wifi.is_empty() {
                if n.looked && connected.is_none() {
                    ui.callout("No Wi-Fi network was found.", t.warning);
                }
                return;
            }
            ui.section("Wi-Fi");
            let busy = n.connecting();
            let mut picked = n.picked.clone();
            ui.group("wifi", |ui| {
                for w in &n.wifi {
                    let detail = match (w.in_use, w.secure, w.signal) {
                        (true, ..) => "Connected",
                        (_, true, 50..) => "Password needed",
                        (_, true, _) => "Password needed · weak signal",
                        (_, false, 50..) => "Open",
                        (_, false, _) => "Open · weak signal",
                    };
                    let on = picked.as_deref() == Some(&w.ssid);
                    if ui.list_row(&w.ssid, &w.ssid, detail, on || w.in_use) && !busy && !w.in_use {
                        picked = Some(w.ssid.clone());
                    }
                }
            });
            if picked != n.picked {
                n.password.clear();
                n.error = None;
                ui.mem.focus = Some(ferrite_ui::ui::id("Wi-Fi password"));
                n.picked = picked;
            }
            if let Some(ssid) = n.picked.clone() {
                let secure = n.wifi.iter().any(|w| w.ssid == ssid && w.secure);
                if secure {
                    ui.text_field("Wi-Fi password", &mut n.password, "", true);
                }
                // Anything shorter can't be one.
                let ok = !busy && (!secure || n.password.len() >= 8);
                let label = if busy { "Connecting…" } else { "Connect" };
                if ui.button(label, ButtonKind::Secondary, ok) || enter && ok {
                    join = Some(ssid);
                }
            }
        });
        let joining = join.is_some() || self.network.picked.is_some();
        if let Some(ssid) = join {
            self.network.join(&ssid);
        }
        let online = self.network.connected().is_some();
        let checking = online && self.network.checking();
        let (label, kind) = match (online, checking) {
            (true, false) => ("Continue", ButtonKind::Primary),
            _ => ("Skip", ButtonKind::Secondary),
        };
        if self.nav(ui, nav, Some(Page::Welcome), label, kind, true) || enter && !joining {
            self.refresh_disks();
            self.page = Page::Disk;
        }
    }

    fn disk_page(&mut self, ui: &mut Ui, content: Rect, nav: Rect, enter: bool) {
        let t = ui.theme.clone();
        self.scrolled(ui, content, |s, ui| {
            ui.page_header(
                "Where should Ferrite go?",
                "Nothing is changed before you confirm it at the end.",
            );
            if s.scan.is_some() {
                ui.hint("Looking at the disks…");
                return;
            }
            let mut pick = None;
            match &s.disks {
                Err(e) => ui.callout(&format!("Couldn't list disks: {e}"), t.danger),
                Ok(d) if d.is_empty() => ui.callout(
                    &format!(
                        "No disk of at least {} was found.",
                        disks::human_size(disks::MIN_SIZE)
                    ),
                    t.danger,
                ),
                Ok(d) => ui.group("disks", |ui| {
                    for (i, disk) in d.iter().enumerate() {
                        let mut detail = disk.detail();
                        if let Some(f) = s.found.get(i) {
                            if f.blank {
                                detail.push_str("  ·  empty");
                            }
                            for name in &f.systems {
                                detail += &format!("  ·  {name}");
                            }
                        }
                        if ui.list_row(&disk.path, &disk.title(), &detail, s.selected == Some(i)) {
                            pick = Some(i);
                        }
                    }
                }),
            }
            if pick.is_some() && pick != s.selected {
                s.select(pick);
            }
            let Some(found) = s.found().cloned().filter(|f| !f.blank) else {
                return;
            };
            let others = s.neighbours();
            ui.section("How");
            ui.group("how", |ui| {
                if let Some(r) = found.free {
                    let detail = format!(
                        "Uses {} that nothing is on. {} stays as it is.",
                        disks::human_size(r.size),
                        capital(&others)
                    );
                    if ui.list_row(
                        "free",
                        "Use the free space",
                        &detail,
                        s.choice == Choice::Free,
                    ) {
                        s.choice = Choice::Free;
                    }
                }
                if found.shrink.is_some() {
                    let title = format!("Install alongside {others}");
                    let detail =
                        "Keeps everything on it. You choose a system when the computer starts.";
                    if ui.list_row("shrink", &title, detail, s.choice == Choice::Shrink) {
                        s.choice = Choice::Shrink;
                    }
                }
                if ui.list_row(
                    "erase",
                    "Erase the disk",
                    &format!(
                        "Ferrite uses all of it. {} and all files are gone.",
                        capital(&others)
                    ),
                    s.choice == Choice::Erase,
                ) {
                    s.choice = Choice::Erase;
                }
            });
            if let (Choice::Shrink, Some(shrink)) = (s.choice, &found.shrink) {
                let max = shrink.room as f32 / 1e9;
                ui.group("size", |ui| {
                    ui.slider_row(
                        &format!("Space for Ferrite: {:.0} GB", s.take),
                        &mut s.take,
                        layout::MIN_ROOM as f32 / 1e9,
                        max,
                    );
                });
                if shrink.part.fstype == "ntfs" {
                    ui.hint("Windows checks its disk the next time it starts. That's normal.");
                }
            }
            if let Some(why) = &found.reason {
                ui.callout(
                    &format!("Keeping what's on this disk isn't possible. {why}"),
                    t.warning,
                );
            }
        });
        let ok = self.scan.is_none() && self.place().is_some();
        if self.nav(
            ui,
            nav,
            Some(Page::Network),
            "Continue",
            ButtonKind::Primary,
            ok,
        ) || enter && ok
        {
            self.page = Page::Account;
        }
    }
}

const FOOTER: f32 = 76.0;

fn derive_username(full_name: &str) -> String {
    let first = full_name.split_whitespace().next().unwrap_or("");
    let u: String = first
        .chars()
        .filter_map(|c| {
            let c = c.to_ascii_lowercase();
            (c.is_ascii_lowercase() || c.is_ascii_digit()).then_some(c)
        })
        .take(32)
        .collect();
    if u.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("u{u}")
    } else {
        u
    }
}
