//! The installer's screens.

use std::sync::mpsc::{Receiver, channel};

use ferrite_ui::{ButtonKind, FontWeight, Key, Rect, StepState, Ui};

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
        self.selected = match &self.disks {
            Ok(d) if d.len() == 1 => Some(0),
            _ => None,
        };
    }

    fn disk(&self) -> Option<&Disk> {
        self.disks.as_ref().ok()?.get(self.selected?)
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
                Progress::Step(s) => self.step = s,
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
        // Sidebar
        let side = Rect::new(0.0, 0.0, 280.0, full.h);
        ui.fill(side, 0.0, t.surface);
        ui.fill(
            Rect::new(side.right() - 1.0, 0.0, 1.0, full.h),
            0.0,
            t.border,
        );
        ui.logo(side.x + 54.0, 66.0, 52.0);
        ui.draw_text(
            "Ferrite",
            side.x + 92.0,
            47.0,
            24.0,
            FontWeight::Bold,
            t.text,
        );
        let ver = format!("Installer · {}", self.config.version);
        ui.draw_text(
            &ver,
            side.x + 92.0,
            76.0,
            t.small,
            FontWeight::Regular,
            t.text_dim,
        );
        let current = NAV
            .iter()
            .position(|(p, _)| *p == self.page)
            .unwrap_or(NAV.len() - 1);
        ui.scope(
            Rect::new(side.x + 32.0, 140.0, side.w - 48.0, 300.0),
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
                    ui.space(8.0);
                }
            },
        );
        if self.config.dry_run {
            ui.draw_text(
                "DRY RUN: nothing is written",
                side.x + 32.0,
                full.h - 44.0,
                t.small,
                FontWeight::Medium,
                t.accent,
            );
        }

        // Content column
        let left = side.right() + 72.0;
        let width = (full.w - left - 72.0).clamp(320.0, 620.0);
        let content = Rect::new(left, 72.0, width, full.h - 72.0 - 120.0);
        let nav_y = full.h - 44.0 - 48.0;
        let nav_right = left + width;

        // Enter = primary action on the page.
        let enter = ui.input.keys.contains(&Key::Enter);

        match self.page {
            Page::Welcome => {
                ui.scope(content, |ui| {
                    ui.space(40.0);
                    ui.title("Welcome to Ferrite");
                    ui.space(14.0);
                    ui.dim("This installs Ferrite on this computer. It takes a few minutes, and you can't use the disk you pick for anything else.");
                    ui.space(28.0);
                    ui.label(&format!("Version  {}", self.config.version));
                    ui.space(6.0);
                    ui.label(&format!("Architecture  {}", std::env::consts::ARCH));
                });
                if self.nav(
                    ui,
                    nav_right,
                    nav_y,
                    None,
                    "Continue",
                    ButtonKind::Primary,
                    true,
                ) || enter
                {
                    self.refresh_disks();
                    self.page = Page::Disk;
                }
            }
            Page::Disk => {
                ui.scope(content, |ui| {
                    ui.heading("Where should Ferrite go?");
                    ui.space(6.0);
                    ui.dim("Ferrite uses the whole disk. Everything on it is erased.");
                    ui.space(24.0);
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
                            for (i, disk) in d.iter().enumerate() {
                                if ui.list_row(
                                    &disk.path,
                                    &disk.title(),
                                    &disk.detail(),
                                    self.selected == Some(i),
                                ) {
                                    self.selected = Some(i);
                                }
                            }
                        }
                    }
                });
                let ok = self.disk().is_some();
                if self.nav(
                    ui,
                    nav_right,
                    nav_y,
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
                    ui.heading("Create your account");
                    ui.space(6.0);
                    ui.dim("You'll use this to sign in. It can run admin tasks with sudo.");
                    ui.space(22.0);
                    if ui.text_field("Full name", &mut self.full_name, "Ada Lovelace", false)
                        && !self.username_edited
                    {
                        self.username = derive_username(&self.full_name);
                    }
                    if ui.text_field("Username", &mut self.username, "ada", false) {
                        self.username_edited = true;
                    }
                    ui.text_field("Password", &mut self.password, "", true);
                    ui.text_field("Confirm password", &mut self.confirm, "", true);
                    ui.text_field("Computer name", &mut self.hostname, "ferrite", false);
                    let problem = account_problem(
                        &self.full_name,
                        &self.username,
                        &self.password,
                        &self.confirm,
                        &self.hostname,
                    );
                    let typed = !self.full_name.is_empty() || !self.password.is_empty();
                    if let (Some(p), true) = (problem, typed) {
                        ui.small(p, t.danger_hover);
                    }
                    problem
                });
                let ok = problem.is_none();
                if self.nav(
                    ui,
                    nav_right,
                    nav_y,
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
                    ui.heading("Ready to install");
                    ui.space(22.0);
                    let rows = [
                        (
                            "Disk",
                            disk.as_ref()
                                .map(|d| {
                                    format!(
                                        "{} ({}, {})",
                                        d.title(),
                                        disks::human_size(d.size),
                                        d.path
                                    )
                                })
                                .unwrap_or_default(),
                        ),
                        (
                            "Account",
                            format!("{} ({})", self.full_name.trim(), self.username),
                        ),
                        ("Computer name", self.hostname.clone()),
                        ("System", format!("Ferrite {}", self.config.version)),
                    ];
                    for (k, v) in rows {
                        let r = ui.allocate(40.0);
                        ui.draw_text(k, r.x, r.y + 8.0, t.body, FontWeight::Regular, t.text_dim);
                        ui.draw_text(
                            &v,
                            r.x + 170.0,
                            r.y + 8.0,
                            t.body,
                            FontWeight::Medium,
                            t.text,
                        );
                        ui.fill(Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0), 0.0, t.border);
                    }
                    ui.space(28.0);
                    if let Some(d) = &disk {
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
                    nav_right,
                    nav_y,
                    Some(Page::Account),
                    "Erase disk and install",
                    ButtonKind::Danger,
                    true,
                ) {
                    self.start_install();
                }
            }
            Page::Installing => {
                ui.scope(content, |ui| {
                    ui.heading("Installing Ferrite");
                    ui.space(6.0);
                    ui.dim("This takes a few minutes. Don't turn off the computer.");
                    ui.space(28.0);
                    for (i, s) in install::STEPS.iter().enumerate() {
                        let state = match i.cmp(&self.step) {
                            std::cmp::Ordering::Less => StepState::Done,
                            std::cmp::Ordering::Equal => StepState::Current,
                            _ => StepState::Todo,
                        };
                        ui.step(s, state);
                        ui.space(6.0);
                    }
                    ui.space(18.0);
                    ui.progress(None);
                    if let Some(last) = self.log.last() {
                        let line: String = last.chars().take(90).collect();
                        ui.small(&line, t.text_dim);
                    }
                });
            }
            Page::Done => {
                ui.scope(content, |ui| {
                    ui.space(40.0);
                    ui.title("Ferrite is installed");
                    ui.space(14.0);
                    ui.dim("Remove the installation media, then restart. Sign in with the account you just created.");
                });
                if self.nav(
                    ui,
                    nav_right,
                    nav_y,
                    None,
                    "Restart now",
                    ButtonKind::Primary,
                    true,
                ) || enter
                {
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
                    ui.heading("Installation failed");
                    ui.space(6.0);
                    ui.dim("Nothing else on this computer was changed except the disk you picked.");
                    ui.space(22.0);
                    ui.callout(&err, t.danger);
                });
                if self.nav(
                    ui,
                    nav_right,
                    nav_y,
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
    /// Bottom navigation: optional Back, and the primary action at the right.
    #[allow(clippy::too_many_arguments)]
    fn nav(
        &mut self,
        ui: &mut Ui,
        right: f32,
        y: f32,
        back: Option<Page>,
        label: &str,
        kind: ButtonKind,
        enabled: bool,
    ) -> bool {
        let w = ui.button_width(label);
        let primary = ui.button_at(label, Rect::new(right - w, y, w, 48.0), kind, enabled);
        if let Some(prev) = back
            && ui.button_at(
                "Back",
                Rect::new(right - w - 12.0 - 120.0, y, 120.0, 48.0),
                ButtonKind::Secondary,
                true,
            )
        {
            self.page = prev;
        }
        primary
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
