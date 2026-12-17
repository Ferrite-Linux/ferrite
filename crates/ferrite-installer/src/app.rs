//! The installer's screens.

use std::sync::mpsc::{Receiver, channel};

use ferrite_ui::theme::text;
use ferrite_ui::{
    ButtonKind, FontWeight, Glyph, Key, Rect, StepState, Ui, canvas, radius, size, space,
};

use crate::disks::{self, Disk};
use crate::install::{self, Plan, Progress};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Welcome,
    Disk,
    Account,
    Review,
    Installing,
    Done,
    Failed,
}

const NAV: [(Page, &str); 5] = [
    (Page::Welcome, "Welcome"),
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
    blank: bool,
    encrypted: bool,
    sequences: Vec<Option<u64>>,
    /// Which disks are blank (in the order of `disks`).
    pub clean: Vec<bool>,
    /// A blank disk we started writing to: no longer blank if that failed,
    /// but nothing on it is anyone's, so trying again is fine.
    ours: Option<(String, u64)>,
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

impl Installer {
    pub fn new(config: Config) -> Self {
        Self {
            page: Page::Welcome,
            config,
            disks: Ok(Vec::new()),
            selected: None,
            blank: true,
            encrypted: false,
            sequences: vec![],
            clean: vec![],
            ours: None,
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
        self.disks = disks::list();
        self.sequences = self
            .disks
            .iter()
            .flatten()
            .map(|d| disks::sequence(&d.path))
            .collect();
        self.clean = self
            .disks
            .iter()
            .flatten()
            .zip(&self.sequences)
            .map(|(d, &seq)| disks::check_blank(&d.path, seq).is_ok())
            .collect();
        self.selected = match &self.disks {
            Ok(d) if d.len() == 1 => Some(0),
            _ => None,
        };
    }

    fn disk(&self) -> Option<&Disk> {
        self.disks.as_ref().ok()?.get(self.selected?)
    }

    fn selected_sequence(&self) -> Option<u64> {
        self.sequences.get(self.selected?).copied().flatten()
    }

    /// The selected disk is the one an attempt before this one wrote to.
    fn retrying(&self) -> bool {
        self.ours.as_ref().is_some_and(|(path, seq)| {
            self.disk().is_some_and(|d| d.path == *path) && self.selected_sequence() == Some(*seq)
        })
    }

    /// The selected disk has something on it, and existing systems are protected.
    fn refused(&self) -> bool {
        self.blank
            && !self.config.dry_run
            && !self.retrying()
            && self
                .selected
                .is_some_and(|i| self.clean.get(i) == Some(&false))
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
        let Some(disk) = self.disk() else { return };
        let plan = Plan {
            disk: disk.path.clone(),
            blank: self.blank,
            encrypted: self.encrypted,
            sequence: self.selected_sequence(),
            retry: self.retrying(),
            source_image: self.config.source_image.clone(),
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
        let Some(rx) = &self.progress else {
            return false;
        };
        let mut changed = false;
        while let Ok(p) = rx.try_recv() {
            changed = true;
            match p {
                Progress::Step(s) => {
                    self.step = s;
                    // The checks are behind us: from here on the disk is written.
                    if s == 1 && self.blank && !self.encrypted {
                        self.ours = self
                            .disk()
                            .map(|d| d.path.clone())
                            .zip(self.selected_sequence());
                    }
                }
                Progress::Log(l) => {
                    self.log.push(l);
                    if self.log.len() > 500 {
                        self.log.drain(..100);
                    }
                }
                Progress::Done => self.page = Page::Done,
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
        let footer_h = 76.0;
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
                        "This puts Ferrite on this computer. It takes a few minutes, and the disk you pick is used for Ferrite alone.",
                    );
                    ui.group("about", |ui| {
                        ui.info_row("Version", &self.config.version);
                        ui.info_row("Architecture", std::env::consts::ARCH);
                    });
                });
                if self.nav(ui, nav, None, "Continue", ButtonKind::Primary, true) || enter {
                    self.refresh_disks();
                    self.page = Page::Disk;
                }
            }
            Page::Disk => {
                ui.scope(content, |ui| {
                    ui.page_header(
                        "Where should Ferrite go?",
                        "Use a separate blank disk for dual boot. Choose the OS in your UEFI boot menu.",
                    );
                    ui.group("layout",|ui|{
                        if ui.switch_row("Protect existing systems","Only allow a separate blank disk. Turn off to erase a disk.",&mut self.blank) && !self.blank {self.encrypted=false;}
                        if self.blank && crate::encrypted::available(){
                            ui.switch_row("Encrypt system and data · test","LUKS2 uses your initial login password. Keep a separate copy.",&mut self.encrypted);
                        }
                    });
                    match &self.disks {
                        Err(e) => ui.callout(&format!("Couldn't list disks: {e}"), t.danger),
                        Ok(d) if d.is_empty() => ui.callout(
                            &format!(
                                "No disk of at least {} was found.",
                                disks::human_size(disks::MIN_SIZE)
                            ),
                            t.danger,
                        ),
                        Ok(d) => {
                            ui.group("disks", |ui| {
                                for (i, disk) in d.iter().enumerate() {
                                    let mut detail = disk.detail();
                                    if self.clean.get(i) == Some(&true) {
                                        detail.push_str("  ·  blank");
                                    }
                                    if ui.list_row(
                                        &disk.path,
                                        &disk.title(),
                                        &detail,
                                        self.selected == Some(i),
                                    ) {
                                        self.selected = Some(i);
                                    }
                                }
                            });
                            if self.refused() {
                                ui.callout(
                                    "This disk isn't blank. Choose another, or turn off “Protect existing systems” to erase it.",
                                    t.warning,
                                );
                            }
                        }
                    }
                });
                let ok = self.disk().is_some() && !self.refused();
                if self.nav(
                    ui,
                    nav,
                    Some(Page::Welcome),
                    "Continue",
                    ButtonKind::Primary,
                    ok,
                ) || (enter && ok)
                {
                    self.page = Page::Account;
                }
            }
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
                        (self.encrypted && !crate::encrypted::valid_key(&self.password))
                            .then_some("Disk unlock needs at least 12 printable ASCII characters.")
                    });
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
                        ui.info_row("System", &format!("Ferrite {}", self.config.version));
                    });
                    if self.blank {
                        ui.callout(if self.encrypted {"Test only. The original password unlocks the disk even after a login password change. No recovery key. Only use a disposable blank disk."}else{"The selected disk must be blank. Ferrite will use the entire disk. Choose between systems using UEFI."},t.warning);
                    } else if let Some(d) = &disk {
                        ui.callout(
                            &format!(
                                "Everything on {} ({}) will be erased. This can't be undone.",
                                d.path,
                                disks::human_size(d.size)
                            ),
                            t.danger,
                        );
                    }
                });
                if self.nav(
                    ui,
                    nav,
                    Some(Page::Account),
                    if self.blank {
                        "Install on blank disk"
                    } else {
                        "Erase disk and install"
                    },
                    ButtonKind::Danger,
                    true,
                ) {
                    self.start_install();
                }
            }
            Page::Installing => {
                ui.scope(content, |ui| {
                    ui.page_header(
                        "Installing Ferrite",
                        "This takes a few minutes. Keep the computer on.",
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
                        "Nothing on this computer was changed except the disk you picked.",
                    );
                    ui.callout(&err, t.danger);
                });
                if self.nav(
                    ui,
                    nav,
                    Some(Page::Review),
                    "Try again",
                    ButtonKind::Primary,
                    true,
                ) {
                    self.page = Page::Account;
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
