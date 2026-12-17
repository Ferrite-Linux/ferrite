//! The hardware and system pages: Sound, Power, Bluetooth, Printers,
//! Users, Accessibility and Keyboard shortcuts, plus the extra sections of
//! Displays (scale, rotation, night light), Network (VPN, hotspot, proxy)
//! and Appearance (windows).
//!
//! Everything that talks to the system runs on a thread; its result comes
//! back as a closure applied to the app in `poll`.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ferrite_config::SHORTCUTS;
use ferrite_sys::{accounts, audio, bluetooth, net, power, printers};
use ferrite_ui::theme::text;
use ferrite_ui::{ButtonKind, FontWeight, Glyph, Key, Rect, Ui, radius, size, space};

use crate::Settings;

pub type Apply = Box<dyn FnOnce(&mut Settings) + Send>;

/// A new account being set up.
#[derive(Default, Clone)]
pub struct NewUser {
    pub real_name: String,
    pub name: String,
    pub password: String,
    pub confirm: String,
    pub admin: bool,
}

/// An account being changed.
#[derive(Clone)]
pub struct EditUser {
    pub user: accounts::User,
    pub real_name: String,
    pub admin: bool,
    pub password: String,
    pub limit: bool,
    pub minutes: usize,
    pub apps_only: bool,
    pub apps: Vec<String>,
    pub software: bool,
}

#[derive(Default)]
pub struct Extra {
    pub tasks: Vec<Receiver<Apply>>,
    /// Background work running (shows a spinner where it matters).
    pub busy: usize,
    pub last_refresh: Option<Instant>,
    // Sound
    pub audio: Option<audio::Audio>,
    // Power
    pub battery: Option<power::Battery>,
    pub brightness: Option<f32>,
    pub profiles: Option<(String, Vec<String>)>,
    pub power_loaded: bool,
    // Bluetooth
    pub bt: Option<Option<(bluetooth::Adapter, Vec<bluetooth::Device>)>>,
    pub agent: Option<bluetooth::AgentHandle>,
    pub agent_rx: Option<Receiver<bluetooth::AgentRequest>>,
    pub question: Option<bluetooth::AgentRequest>,
    pub pin: String,
    // Printers
    pub printers: Option<Vec<printers::Printer>>,
    pub found: Option<Vec<printers::Found>>,
    pub remove_printer: Option<String>,
    // Network extras
    pub vpns: Option<Vec<net::Vpn>>,
    pub vpn_file: String,
    pub hotspot_name: String,
    pub hotspot_password: String,
    pub hotspot_on: bool,
    pub proxy: Option<net::Proxy>,
    // Users
    pub users: Option<Vec<accounts::User>>,
    pub new_user: Option<NewUser>,
    pub edit_user: Option<EditUser>,
    pub delete_user: Option<accounts::User>,
    pub apps: Vec<(String, String)>,
    // Shortcuts: (action, mods [super, ctrl, alt, shift], key)
    pub shortcut: Option<(String, [bool; 4], String)>,
    // Night light schedule fields
    pub night_from: String,
    pub night_to: String,
}

/// Key names the shortcut editor accepts besides single characters.
const KEY_NAMES: &[&str] = &[
    "Return",
    "Tab",
    "space",
    "BackSpace",
    "Delete",
    "Escape",
    "Print",
    "Home",
    "End",
    "Page_Up",
    "Page_Down",
    "Left",
    "Right",
    "Up",
    "Down",
    "Insert",
    "equal",
    "minus",
    "comma",
    "period",
    "slash",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

fn valid_key(k: &str) -> bool {
    let k = k.trim();
    (k.chars().count() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()))
        || KEY_NAMES.iter().any(|n| n.eq_ignore_ascii_case(k))
}

/// Buttons on the right of a row; returns the one clicked.
fn row_buttons(
    ui: &mut Ui,
    key: &str,
    title: &str,
    detail: &str,
    items: &[(&str, ButtonKind, bool)],
) -> Option<usize> {
    let widths: Vec<f32> = items.iter().map(|(l, _, _)| ui.button_width(l)).collect();
    let total: f32 = widths.iter().sum::<f32>() + space::S * items.len().saturating_sub(1) as f32;
    let row = ui.row(key, title, detail, total);
    let mut x = row.trailing.x;
    let y = row.rect.y + (row.rect.h - size::CONTROL_S) / 2.0;
    let mut hit = None;
    for (i, ((label, kind, enabled), w)) in items.iter().zip(widths).enumerate() {
        if ui.button_at(label, Rect::new(x, y, w, size::CONTROL_S), *kind, *enabled) {
            hit = Some(i);
        }
        x += w + space::S;
    }
    hit
}

/// The desktop's apps: (desktop file id, name), sorted by name.
fn installed_apps() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for dir in [
        "/usr/share/applications",
        "/usr/local/share/applications",
        "/var/lib/flatpak/exports/share/applications",
    ] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let mut name = None;
            let mut hidden = false;
            let mut in_entry = false;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                if let Some(v) = line.strip_prefix("Name=")
                    && name.is_none()
                {
                    name = Some(v.to_string());
                }
                if line == "NoDisplay=true" || line == "Hidden=true" {
                    hidden = true;
                }
            }
            if let (Some(n), false) = (name, hidden) {
                let id = p
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                if !out.iter().any(|(i, _): &(String, String)| *i == id) {
                    out.push((id, n));
                }
            }
        }
    }
    out.sort_by_key(|a| a.1.to_lowercase());
    out
}

impl Settings {
    /// Run `work` on a thread; `done` gets its result back here.
    pub fn bg<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Settings, T) + Send + 'static,
    ) {
        let (tx, rx) = channel::<Apply>();
        self.x.busy += 1;
        std::thread::spawn(move || {
            let v = work();
            let _ = tx.send(Box::new(move |s: &mut Settings| {
                s.x.busy = s.x.busy.saturating_sub(1);
                done(s, v)
            }));
        });
        self.x.tasks.push(rx);
    }

    /// Do something to the system; say how it went, then look again.
    pub fn act(&mut self, ok: &str, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let ok = ok.to_string();
        self.bg(work, move |s, r| {
            match r {
                Ok(()) => {
                    if !ok.is_empty() {
                        s.say(ok, true)
                    }
                }
                Err(e) => s.say(e, false),
            }
            s.refresh();
        });
    }

    /// Apply finished background work. True if anything changed.
    pub fn poll_extra(&mut self) -> bool {
        let mut changed = false;
        let mut i = 0;
        while i < self.x.tasks.len() {
            match self.x.tasks[i].try_recv() {
                Ok(f) => {
                    self.x.tasks.remove(i);
                    f(self);
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => i += 1,
                Err(_) => {
                    self.x.tasks.remove(i);
                    self.x.busy = self.x.busy.saturating_sub(1);
                }
            }
        }
        if let Some(rx) = &self.x.agent_rx {
            while let Ok(q) = rx.try_recv() {
                if matches!(q, bluetooth::AgentRequest::Done) {
                    self.x.question = None;
                } else {
                    self.x.pin.clear();
                    self.x.question = Some(q);
                }
                changed = true;
            }
        }
        // Pages that show live state look again every few seconds.
        let live = matches!(
            self.page,
            crate::Page::Bluetooth
                | crate::Page::Sound
                | crate::Page::Power
                | crate::Page::Printers
        );
        if live
            && self.x.busy == 0
            && self
                .x
                .last_refresh
                .is_none_or(|t| t.elapsed() > Duration::from_secs(3))
        {
            self.refresh();
        }
        changed
    }

    /// Load what the current page shows.
    pub fn refresh(&mut self) {
        self.x.last_refresh = Some(Instant::now());
        match self.page {
            crate::Page::Sound => self.bg(audio::status, |s, r| s.x.audio = r.ok()),
            crate::Page::Power => self.bg(
                || (power::battery(), power::brightness(), power::profiles()),
                |s, (b, br, p)| {
                    s.x.battery = b;
                    s.x.brightness = br;
                    s.x.profiles = p;
                    s.x.power_loaded = true;
                },
            ),
            crate::Page::Bluetooth => self.bg(bluetooth::state, |s, r| match r {
                Ok(st) => s.x.bt = Some(st),
                Err(e) => {
                    s.x.bt = Some(None);
                    s.say(e, false);
                }
            }),
            crate::Page::Printers => self.bg(printers::printers, |s, r| {
                s.x.printers = Some(r.unwrap_or_default())
            }),
            crate::Page::Network => self.bg(
                || (net::vpns(), net::proxy(), net::status()),
                |s, (v, p, st)| {
                    s.x.vpns = Some(v.unwrap_or_default());
                    s.x.hotspot_on = st.map(|st| st.hotspot).unwrap_or(false);
                    if s.x.proxy.is_none() {
                        s.x.proxy = Some(p);
                    }
                },
            ),
            crate::Page::Users => {
                self.bg(accounts::users, |s, u| s.x.users = Some(u));
                if self.x.apps.is_empty() {
                    self.x.apps = installed_apps();
                }
            }
            _ => {}
        }
    }

    /// Called when a page opens (and when it's left: `leaving`).
    pub fn page_changed(&mut self, leaving: crate::Page) {
        if leaving == crate::Page::Bluetooth
            && let Some(Some((a, _))) = &self.x.bt
        {
            let path = a.path.clone();
            self.bg(move || bluetooth::set_discovering(&path, false), |_, _| {});
        }
        if self.page == crate::Page::Bluetooth {
            if self.x.agent.is_none() {
                let (tx, rx): (Sender<bluetooth::AgentRequest>, _) = channel();
                if let Ok(h) = bluetooth::start_agent(tx) {
                    self.x.agent = Some(h);
                    self.x.agent_rx = Some(rx);
                }
            }
            self.bg(
                || {
                    if let Ok(Some((a, _))) = bluetooth::state()
                        && a.powered
                    {
                        let _ = bluetooth::set_discovering(&a.path, true);
                    }
                },
                |s, _| s.refresh(),
            );
        }
        if self.page == crate::Page::Displays {
            self.x.night_from = self.cfg.night_light.from.clone();
            self.x.night_to = self.cfg.night_light.to.clone();
        }
        self.refresh();
    }

    // ---------- Sound ----------

    pub fn sound(&mut self, ui: &mut Ui) {
        ui.page_header("Sound", "Speakers, headphones and microphones.");
        ui.group("chimes", |ui| {
            if ui.switch_row(
                "System sounds",
                "Play a chime for new notifications and connected drives",
                &mut self.cfg.notifications.sounds,
            ) {
                self.save();
                if self.cfg.notifications.sounds && !self.cfg.notifications.do_not_disturb {
                    let _ = ferrite_desktop::apps::spawn_detached(
                        "pw-play",
                        &["/usr/share/sounds/ferrite/note.wav".into()],
                    );
                }
            }
        });
        let Some(a) = self.x.audio.clone() else {
            ui.group("sound-loading", |ui| {
                if self.x.busy > 0 {
                    ui.loading("Looking for sound devices…");
                } else {
                    ui.empty_state(
                        "No sound",
                        "PipeWire isn't running, so there is nothing to set.",
                    );
                }
            });
            return;
        };
        for (title, devices, is_out) in [("Output", &a.outputs, true), ("Input", &a.inputs, false)]
        {
            ui.section(title);
            ui.group(&format!("{title}-group"), |ui| {
                if devices.is_empty() {
                    ui.empty_state(
                        if is_out {
                            "No speakers or headphones"
                        } else {
                            "No microphone"
                        },
                        "Plug one in and it shows up here.",
                    );
                    return;
                }
                if let Some(d) = devices
                    .iter()
                    .find(|d| d.default)
                    .or(devices.first())
                    .cloned()
                {
                    let mut v = d.volume;
                    if ui.slider_row(
                        if is_out { "Volume" } else { "Input level" },
                        &mut v,
                        0.0,
                        1.0,
                    ) {
                        let id = d.id;
                        if let Some(dev) = self.x.audio.as_mut().and_then(|a| {
                            a.outputs
                                .iter_mut()
                                .chain(a.inputs.iter_mut())
                                .find(|x| x.id == id)
                        }) {
                            dev.volume = v;
                        }
                        self.bg(move || audio::set_device_volume(id, v), |_, _| {});
                        self.x.last_refresh = Some(Instant::now());
                    }
                    let mut muted = d.muted;
                    if ui.switch_row(
                        if is_out { "Mute" } else { "Mute microphone" },
                        "",
                        &mut muted,
                    ) {
                        let id = d.id;
                        self.act("", move || audio::set_device_mute(id, muted));
                    }
                }
                if devices.len() > 1 {
                    for d in devices {
                        if ui.list_row(&format!("dev{}", d.id), &d.name, "", d.default)
                            && !d.default
                        {
                            let id = d.id;
                            self.act(&format!("Now using {}.", d.name), move || {
                                audio::set_default(id)
                            });
                        }
                    }
                } else if let Some(d) = devices.first() {
                    ui.info_row("Device", &d.name);
                }
            });
        }
        ui.hint("The volume keys on your keyboard work anywhere. The panel's quick settings have a volume slider too.");
    }

    // ---------- Power ----------

    pub fn power(&mut self, ui: &mut Ui) {
        ui.page_header("Power", "Battery, brightness and power use.");
        if !self.x.power_loaded {
            ui.group("power-loading", |ui| ui.loading("Reading the battery…"));
            return;
        }
        if let Some(b) = self.x.battery.clone() {
            ui.section("Battery");
            ui.group("battery", |ui| {
                ui.info_row("Charge", &format!("{:.0}%", b.percent));
                let state = if b.full {
                    "Fully charged".to_string()
                } else if b.charging {
                    match b.minutes {
                        Some(m) => format!("Charging, full in {}", minutes(m)),
                        None => "Charging".into(),
                    }
                } else {
                    match b.minutes {
                        Some(m) => format!("On battery, {} left", minutes(m)),
                        None => "On battery".into(),
                    }
                };
                ui.info_row("Status", &state);
            });
        }
        if let Some(mut br) = self.x.brightness {
            if self.highlight == Some("Brightness") {
                ui.heading("Brightness");
            } else {
                ui.section("Screen");
            }
            ui.group("brightness", |ui| {
                if ui.slider_row("Brightness", &mut br, 0.02, 1.0) {
                    self.x.brightness = Some(br);
                    self.bg(move || power::set_brightness(br), |_, _| {});
                    self.x.last_refresh = Some(Instant::now());
                }
            });
        }
        if let Some((cur, all)) = self.x.profiles.clone() {
            if self.highlight == Some("Power mode") {
                ui.heading("Power mode");
            } else {
                ui.section("Power mode");
            }
            ui.group("profiles", |ui| {
                let labels: Vec<&str> = all.iter().map(|p| power::profile_label(p)).collect();
                let mut sel = all.iter().position(|p| *p == cur).unwrap_or(0);
                if ui.segmented_row("Mode", &labels, &mut sel) {
                    let p = all[sel].clone();
                    if let Some(pr) = self.x.profiles.as_mut() {
                        pr.0 = p.clone();
                    }
                    self.act("Power mode changed.", move || power::set_profile(&p));
                }
            });
            ui.hint("Power saver makes the battery last longer; Performance is faster but uses more power.");
        }
        if self.highlight == Some("Power mode") && self.x.profiles.is_none() {
            ui.section("Power mode");
            ui.hint("This computer does not report any available power profiles.");
        }
        if self.highlight == Some("Suspend") {
            ui.heading("Suspend");
        } else {
            ui.section("Suspend");
        }
        ui.group("suspend", |ui| {
            ui.info_row(
                "Closing the lid",
                "Suspends the computer (the screen locks first)",
            );
            if row_buttons(
                ui,
                "suspend-now",
                "Suspend now",
                "",
                &[("Suspend", ButtonKind::Secondary, true)],
            )
            .is_some()
            {
                crate::system::spawn(&["systemctl", "suspend"]);
            }
        });
        if self.x.battery.is_none() {
            ui.hint("This computer has no battery.");
        }
    }

    // ---------- Bluetooth ----------

    pub fn bluetooth(&mut self, ui: &mut Ui) {
        ui.page_header("Bluetooth", "Headphones, mice, keyboards and phones.");
        let state = match self.x.bt.clone() {
            None => {
                ui.group("bt-loading", |ui| ui.loading("Looking for Bluetooth…"));
                return;
            }
            Some(None) => {
                ui.group("bt-none", |ui| ui.empty_state("No Bluetooth", "This computer has no Bluetooth adapter, or it's turned off in the firmware."));
                return;
            }
            Some(Some(s)) => s,
        };
        let (adapter, devices) = state;
        ui.group("bt-power", |ui| {
            let mut on = adapter.powered;
            let detail = if adapter.blocked {
                "Blocked by airplane mode or a switch"
            } else {
                "Visible to nearby devices while this page is open"
            };
            if ui.switch_row("Bluetooth", detail, &mut on) {
                let path = adapter.path.clone();
                self.act(
                    if on {
                        "Bluetooth is on."
                    } else {
                        "Bluetooth is off."
                    },
                    move || {
                        bluetooth::set_powered(&path, on)?;
                        if on {
                            let _ = bluetooth::set_discovering(&path, true);
                        }
                        Ok(())
                    },
                );
            }
        });
        if !adapter.powered {
            return;
        }
        let paired: Vec<_> = devices.iter().filter(|d| d.paired).cloned().collect();
        let nearby: Vec<_> = devices
            .iter()
            .filter(|d| !d.paired && !d.name.is_empty())
            .cloned()
            .collect();
        ui.section("Your devices");
        ui.group("bt-paired", |ui| {
            if paired.is_empty() {
                ui.empty_state(
                    "No devices yet",
                    "Put a device in pairing mode; it shows up under Nearby.",
                );
            }
            for d in &paired {
                let mut detail = if d.connected {
                    "Connected".to_string()
                } else {
                    "Not connected".to_string()
                };
                if let Some(b) = d.battery {
                    detail.push_str(&format!(" · battery {b}%"));
                }
                let items = [
                    (
                        if d.connected { "Disconnect" } else { "Connect" },
                        ButtonKind::Secondary,
                        true,
                    ),
                    ("Forget", ButtonKind::Ghost, true),
                ];
                match row_buttons(
                    ui,
                    &format!("bt{}", d.address),
                    &d.name,
                    &format!("{} · {detail}", d.kind()),
                    &items,
                ) {
                    Some(0) => {
                        let p = d.path.clone();
                        let conn = d.connected;
                        let name = d.name.clone();
                        self.act(
                            &if conn {
                                format!("{name} disconnected.")
                            } else {
                                format!("{name} connected.")
                            },
                            move || {
                                if conn {
                                    bluetooth::disconnect(&p)
                                } else {
                                    bluetooth::connect(&p)
                                }
                            },
                        );
                    }
                    Some(1) => {
                        let (a, p) = (adapter.path.clone(), d.path.clone());
                        self.act(&format!("{} forgotten.", d.name), move || {
                            bluetooth::remove(&a, &p)
                        });
                    }
                    _ => {}
                }
            }
        });
        ui.section("Nearby");
        ui.group("bt-nearby", |ui| {
            if nearby.is_empty() {
                ui.loading("Searching…");
            }
            for d in &nearby {
                if row_buttons(
                    ui,
                    &format!("bt{}", d.address),
                    &d.name,
                    d.kind(),
                    &[("Pair", ButtonKind::Primary, true)],
                )
                .is_some()
                {
                    let p = d.path.clone();
                    self.say(format!("Pairing with {}…", d.name), true);
                    self.act(&format!("Paired with {}.", d.name), move || {
                        bluetooth::pair(&p)
                    });
                }
            }
        });
        self.bt_question(ui);
    }

    /// A pairing question from the agent: confirm a code, show one, or type a PIN.
    fn bt_question(&mut self, ui: &mut Ui) {
        let Some(q) = self.x.question.take() else {
            return;
        };
        let keep = match &q {
            bluetooth::AgentRequest::Confirm {
                device,
                passkey,
                reply,
            } => {
                match ui.alert(
                    &format!("Pair with {device}?"),
                    &format!("Check that {device} shows this code:\n\n{passkey}"),
                    &[
                        ("Cancel", ButtonKind::Secondary),
                        ("Pair", ButtonKind::Primary),
                    ],
                    0,
                ) {
                    Some(i) => {
                        let _ = reply.send(i == 1);
                        false
                    }
                    None => true,
                }
            }
            bluetooth::AgentRequest::Show { device, passkey } => ui
                .alert(
                    &format!("Pair with {device}"),
                    &format!("Type this code on {device}, then press Enter there:\n\n{passkey}"),
                    &[("Done", ButtonKind::Primary)],
                    0,
                )
                .is_none(),
            bluetooth::AgentRequest::Pin { device, reply } => {
                let mut answer = None;
                let pin = &mut self.x.pin;
                ui.dialog(400.0, 210.0, |ui, r| {
                    let t = ui.theme.clone();
                    ui.draw_text(
                        &format!("Pair with {device}"),
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    ui.draw_text(
                        "Type the PIN it shows (often 0000).",
                        r.x,
                        r.y + 36.0,
                        text::BODY,
                        FontWeight::Regular,
                        t.text_dim,
                    );
                    ui.text_field_at(
                        "bt-pin",
                        Rect::new(r.x, r.y + 70.0, r.w, size::CONTROL),
                        pin,
                        "PIN",
                        false,
                    );
                    let row = Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL);
                    match ui.buttons_at(
                        row,
                        &[
                            ("Cancel", ButtonKind::Secondary, true),
                            ("Pair", ButtonKind::Primary, !pin.is_empty()),
                        ],
                    ) {
                        Some(0) => answer = Some(None),
                        Some(_) => answer = Some(Some(pin.clone())),
                        None if ui.input.keys.contains(&Key::Escape) => answer = Some(None),
                        None => {}
                    }
                });
                match answer {
                    Some(a) => {
                        let _ = reply.send(a);
                        false
                    }
                    None => true,
                }
            }
            bluetooth::AgentRequest::Done => false,
        };
        if keep {
            self.x.question = Some(q);
        }
    }

    // ---------- Printers ----------

    pub fn printers(&mut self, ui: &mut Ui) {
        ui.page_header("Printers & scanners", "");
        ui.section("Printers");
        let list = self.x.printers.clone();
        ui.group("printers", |ui| match &list {
            None => ui.loading("Looking for printers…"),
            Some(l) if l.is_empty() => ui.empty_state(
                "No printers set up",
                "Search below for printers on your network or plugged in.",
            ),
            Some(l) => {
                for p in l {
                    let status = if !p.enabled {
                        "Paused".to_string()
                    } else if p.jobs > 0 {
                        format!(
                            "{} waiting",
                            if p.jobs == 1 {
                                "1 document".into()
                            } else {
                                format!("{} documents", p.jobs)
                            }
                        )
                    } else if p.idle {
                        "Ready".into()
                    } else {
                        "Printing".into()
                    };
                    let detail = if p.default {
                        format!("{status} · Default")
                    } else {
                        status
                    };
                    let title = if p.description.is_empty() {
                        p.name.clone()
                    } else {
                        p.description.clone()
                    };
                    let mut items = vec![("Test page", ButtonKind::Secondary, true)];
                    if !p.default {
                        items.push(("Make default", ButtonKind::Ghost, true));
                    }
                    if p.jobs > 0 {
                        items.push(("Cancel all", ButtonKind::Ghost, true));
                    }
                    items.push(("Remove", ButtonKind::Ghost, true));
                    let labels: Vec<&str> = items.iter().map(|i| i.0).collect();
                    if let Some(i) =
                        row_buttons(ui, &format!("pr{}", p.name), &title, &detail, &items)
                    {
                        let name = p.name.clone();
                        match labels[i] {
                            "Test page" => {
                                self.act("Test page sent.", move || printers::test_page(&name))
                            }
                            "Make default" => self.act("Default printer changed.", move || {
                                printers::set_default(&name)
                            }),
                            "Cancel all" => self
                                .act("Print jobs cancelled.", move || printers::cancel_all(&name)),
                            _ => self.x.remove_printer = Some(name),
                        }
                    }
                }
            }
        });
        ui.section("Add a printer");
        let found = self.x.found.clone();
        ui.group("found", |ui| match &found {
            None => {
                if row_buttons(
                    ui,
                    "search-printers",
                    "Find printers",
                    "On your network and plugged in by USB",
                    &[("Search", ButtonKind::Primary, true)],
                )
                .is_some()
                {
                    self.x.found = Some(Vec::new());
                    self.bg(printers::discover, |s, r| match r {
                        Ok(f) => s.x.found = Some(f),
                        Err(e) => {
                            s.x.found = None;
                            s.say(e, false);
                        }
                    });
                }
            }
            Some(f) if f.is_empty() => {
                if self.x.busy > 0 {
                    ui.loading("Searching… this takes a few seconds.");
                } else {
                    ui.empty_state(
                        "No new printers found",
                        "Check that the printer is on and on the same network.",
                    );
                }
            }
            Some(f) => {
                for p in f {
                    if row_buttons(
                        ui,
                        &format!("found{}", p.uri),
                        &p.name,
                        &p.uri,
                        &[("Add", ButtonKind::Primary, true)],
                    )
                    .is_some()
                    {
                        let p2 = p.clone();
                        self.say(format!("Adding {}…", p.name), true);
                        self.bg(
                            move || printers::add(&p2),
                            |s, r| {
                                match r {
                                    Ok(name) => s.say(format!("{name} is ready."), true),
                                    Err(e) => s.say(e, false),
                                }
                                s.x.found = None;
                                s.refresh();
                            },
                        );
                    }
                }
            }
        });
        ui.hint("Most network printers work without drivers (IPP Everywhere / AirPrint).");
        ui.section("Scanners");
        ui.group("scanners", |ui| {
            if row_buttons(
                ui,
                "scan-app",
                "Scanner",
                "Scan documents and photos",
                &[("Open", ButtonKind::Secondary, true)],
            )
            .is_some()
            {
                crate::system::spawn(&["ferrite-scan"]);
            }
        });
        if let Some(name) = self.x.remove_printer.clone() {
            match ui.alert(
                &format!("Remove {name}?"),
                "Documents waiting to print on it are cancelled. You can add it again later.",
                &[
                    ("Cancel", ButtonKind::Secondary),
                    ("Remove", ButtonKind::Danger),
                ],
                0,
            ) {
                Some(1) => {
                    self.x.remove_printer = None;
                    self.act(&format!("{name} removed."), move || printers::remove(&name));
                }
                Some(_) => self.x.remove_printer = None,
                None => {}
            }
        }
    }

    // ---------- Network extras ----------

    pub fn network_extras(&mut self, ui: &mut Ui) {
        ui.section("VPN");
        let vpns = self.x.vpns.clone().unwrap_or_default();
        ui.group("vpn", |ui| {
            for v in &vpns {
                let mut on = v.active;
                let kind = if v.kind.contains("wireguard") {
                    "WireGuard"
                } else if v.kind.contains("openvpn") {
                    "OpenVPN"
                } else {
                    "VPN"
                };
                let detail = format!("{kind}{}", if v.active { " · Connected" } else { "" });
                let row_items = [
                    (
                        if on { "Disconnect" } else { "Connect" },
                        ButtonKind::Secondary,
                        true,
                    ),
                    ("Remove", ButtonKind::Ghost, true),
                ];
                match row_buttons(ui, &format!("vpn{}", v.uuid), &v.name, &detail, &row_items) {
                    Some(0) => {
                        on = !on;
                        let uuid = v.uuid.clone();
                        self.act(
                            if on {
                                "VPN connected."
                            } else {
                                "VPN disconnected."
                            },
                            move || net::set_vpn(&uuid, on),
                        );
                    }
                    Some(1) => {
                        let uuid = v.uuid.clone();
                        self.act("VPN removed.", move || net::delete_connection(&uuid));
                    }
                    _ => {}
                }
            }
            let r = ui.allocate(size::CONTROL + 2.0 * space::M);
            let bw = ui.button_width("Import");
            let inner = Rect::new(
                r.x + space::L,
                r.y + space::M,
                r.w - 2.0 * space::L,
                size::CONTROL,
            );
            ui.text_field_at(
                "vpn-file",
                Rect::new(inner.x, inner.y, inner.w - bw - space::S, inner.h),
                &mut self.x.vpn_file,
                "WireGuard .conf or OpenVPN .ovpn file, e.g. ~/Downloads/work.conf",
                false,
            );
            let ready = !self.x.vpn_file.trim().is_empty();
            if ui.button_at(
                "Import",
                Rect::new(inner.right() - bw, inner.y, bw, size::CONTROL),
                ButtonKind::Primary,
                ready,
            ) {
                let mut path = self.x.vpn_file.trim().to_string();
                if let (Some(rest), Some(home)) =
                    (path.strip_prefix("~/"), std::env::var_os("HOME"))
                {
                    path = format!("{}/{rest}", home.to_string_lossy());
                }
                self.x.vpn_file.clear();
                self.bg(
                    move || net::import_vpn(std::path::Path::new(&path)),
                    |s, r| {
                        match r {
                            Ok(name) => s.say(format!("{name} added."), true),
                            Err(e) => s.say(e, false),
                        }
                        s.refresh();
                    },
                );
            }
        });

        ui.section("Hotspot");
        ui.group("hotspot", |ui| {
            if self.x.hotspot_on {
                if row_buttons(
                    ui,
                    "hotspot-stop",
                    "Hotspot is on",
                    "Other devices can join this computer's Wi-Fi",
                    &[("Stop", ButtonKind::Secondary, true)],
                )
                .is_some()
                {
                    self.act("Hotspot stopped.", net::stop_hotspot);
                }
                return;
            }
            if self.x.hotspot_name.is_empty() {
                self.x.hotspot_name = format!("{}-hotspot", crate::system::hostname());
            }
            let r = ui.allocate(size::CONTROL + 2.0 * space::M);
            let inner = Rect::new(
                r.x + space::L,
                r.y + space::M,
                r.w - 2.0 * space::L,
                size::CONTROL,
            );
            let bw = ui.button_width("Start");
            let half = (inner.w - bw - 2.0 * space::S) / 2.0;
            ui.text_field_at(
                "hs-name",
                Rect::new(inner.x, inner.y, half, inner.h),
                &mut self.x.hotspot_name,
                "Network name",
                false,
            );
            ui.text_field_at(
                "hs-pw",
                Rect::new(inner.x + half + space::S, inner.y, half, inner.h),
                &mut self.x.hotspot_password,
                "Password (8+ characters)",
                true,
            );
            let ready = self.x.hotspot_password.chars().count() >= 8
                && !self.x.hotspot_name.trim().is_empty();
            if ui.button_at(
                "Start",
                Rect::new(inner.right() - bw, inner.y, bw, size::CONTROL),
                ButtonKind::Primary,
                ready,
            ) {
                let (n, p) = (self.x.hotspot_name.clone(), self.x.hotspot_password.clone());
                self.act("Hotspot started.", move || net::start_hotspot(&n, &p));
            }
        });
        ui.hint("While the hotspot is on, this computer's Wi-Fi can't connect to other networks.");

        ui.section("Proxy");
        let mut proxy = self.x.proxy.clone().unwrap_or_default();
        let mut save = false;
        ui.group("proxy", |ui| {
            for (key, label, val) in [
                (
                    "px-http",
                    "HTTP proxy, e.g. http://proxy:3128",
                    &mut proxy.http,
                ),
                (
                    "px-https",
                    "HTTPS proxy (empty: same as HTTP)",
                    &mut proxy.https,
                ),
                (
                    "px-no",
                    "No proxy for, e.g. localhost,.lan",
                    &mut proxy.no_proxy,
                ),
            ] {
                let r = ui.allocate(size::CONTROL + space::M);
                ui.text_field_at(
                    key,
                    Rect::new(
                        r.x + space::L,
                        r.y + space::M / 2.0,
                        r.w - 2.0 * space::L,
                        size::CONTROL,
                    ),
                    val,
                    label,
                    false,
                );
            }
            ui.space(space::S);
            if row_buttons(
                ui,
                "px-save",
                "Use these settings",
                "For apps you start after signing in again",
                &[("Save", ButtonKind::Primary, true)],
            )
            .is_some()
            {
                save = true;
            }
        });
        if save {
            let p = proxy.clone();
            self.act(
                "Proxy saved. Sign out and in again to use it everywhere.",
                move || net::set_proxy(&p),
            );
        }
        self.x.proxy = Some(proxy);
    }

    // ---------- Users ----------

    pub fn users(&mut self, ui: &mut Ui) {
        ui.page_header("Users", "People who can sign in to this computer.");
        let users = self.x.users.clone();
        let me_admin = users
            .as_ref()
            .and_then(|u| u.iter().find(|u| u.current))
            .is_some_and(|u| u.admin);
        ui.group("users", |ui| {
            let Some(users) = &users else {
                ui.loading("Reading accounts…");
                return;
            };
            for u in users {
                let kind = if u.admin {
                    "Administrator"
                } else if u.restricted {
                    "Child (with limits)"
                } else {
                    "Standard"
                };
                let detail = format!("{}{kind}", if u.current { "You · " } else { "" });
                let row = ui.row(&format!("user{}", u.uid), u.display_name(), &detail, 20.0);
                if row.clicked && (me_admin || u.current) {
                    let r = accounts::restrictions(&u.name);
                    self.x.edit_user = Some(EditUser {
                        user: u.clone(),
                        real_name: u.real_name.clone(),
                        admin: u.admin,
                        password: String::new(),
                        limit: r.as_ref().is_some_and(|r| r.daily_minutes > 0),
                        minutes: r
                            .as_ref()
                            .map(|r| ((r.daily_minutes / 60).clamp(1, 6) - 1) as usize)
                            .unwrap_or(1),
                        apps_only: r.as_ref().is_some_and(|r| !r.apps.is_empty()),
                        apps: r.as_ref().map(|r| r.apps.clone()).unwrap_or_default(),
                        software: r.as_ref().is_none_or(|r| r.software),
                    });
                }
                ui.glyph(
                    Glyph::ChevronRight,
                    Rect::new(
                        row.trailing.x,
                        row.rect.y + (row.rect.h - 16.0) / 2.0,
                        16.0,
                        16.0,
                    ),
                    ui.theme.text_faint,
                );
            }
        });
        if me_admin {
            ui.space(space::S);
            if ui.button("Add a user", ButtonKind::Primary, true) {
                self.x.new_user = Some(NewUser::default());
            }
        } else {
            ui.hint("Only administrators can add accounts or change other people's.");
        }
        self.new_user_dialog(ui);
        self.edit_user_dialog(ui, me_admin);
        if let Some(u) = self.x.delete_user.clone() {
            match ui.alert(
                &format!("Delete {}?", u.display_name()),
                "They can't sign in any more. Their files can be kept (in /home) or deleted with the account.",
                &[("Cancel", ButtonKind::Secondary), ("Keep files", ButtonKind::Danger), ("Delete files too", ButtonKind::Danger)],
                0,
            ) {
                Some(0) => self.x.delete_user = None,
                Some(i) => {
                    self.x.delete_user = None;
                    self.x.edit_user = None;
                    let uid = u.uid;
                    self.act(&format!("{} deleted.", u.display_name()), move || accounts::delete(uid, i == 2));
                }
                None => {}
            }
        }
    }

    fn new_user_dialog(&mut self, ui: &mut Ui) {
        let Some(mut nu) = self.x.new_user.take() else {
            return;
        };
        let mut close = false;
        let mut create = false;
        ui.dialog(460.0, 430.0, |ui, r| {
            let t = ui.theme.clone();
            ui.draw_text(
                "Add a user",
                r.x,
                r.y,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            let mut y = r.y + 44.0;
            let field = |ui: &mut Ui,
                         key: &str,
                         val: &mut String,
                         hint: &str,
                         secret: bool,
                         y: &mut f32| {
                let changed = ui.text_field_at(
                    key,
                    Rect::new(r.x, *y, r.w, size::CONTROL),
                    val,
                    hint,
                    secret,
                );
                *y += size::CONTROL + space::S;
                changed
            };
            if field(ui, "nu-real", &mut nu.real_name, "Full name", false, &mut y) {
                // Suggest a user name from the first name.
                let first: String = nu
                    .real_name
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect();
                nu.name = first;
            }
            field(
                ui,
                "nu-name",
                &mut nu.name,
                "User name (lowercase, e.g. alex)",
                false,
                &mut y,
            );
            field(ui, "nu-pw", &mut nu.password, "Password", true, &mut y);
            field(
                ui,
                "nu-pw2",
                &mut nu.confirm,
                "Password again",
                true,
                &mut y,
            );
            let sw = Rect::new(r.x, y + 4.0, r.w, 32.0);
            let (hov, clicked) = ui.interact_at("nu-admin", sw);
            if clicked {
                nu.admin = !nu.admin;
            }
            ui.switch(Rect::new(sw.x, sw.y + 5.0, 40.0, 22.0), nu.admin, hov);
            ui.text_in(
                "Administrator: installs software, manages accounts",
                Rect::new(sw.x + 52.0, sw.y, sw.w - 52.0, sw.h),
                text::SMALL,
                FontWeight::Regular,
                t.text,
                false,
            );
            y += 44.0;
            let problem = if !nu.name.is_empty() && !accounts::valid_name(&nu.name) {
                "User names are lowercase letters and digits, starting with a letter."
            } else if !nu.confirm.is_empty() && nu.password != nu.confirm {
                "The passwords don't match."
            } else {
                ""
            };
            ui.text_in(
                problem,
                Rect::new(r.x, y, r.w, 20.0),
                text::SMALL,
                FontWeight::Regular,
                t.danger,
                false,
            );
            let ready = problem.is_empty()
                && accounts::valid_name(&nu.name)
                && !nu.password.is_empty()
                && nu.password == nu.confirm;
            let row = Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL);
            match ui.buttons_at(
                row,
                &[
                    ("Cancel", ButtonKind::Secondary, true),
                    ("Add", ButtonKind::Primary, ready),
                ],
            ) {
                Some(0) => close = true,
                Some(_) => create = true,
                None if ui.input.keys.contains(&Key::Escape) => close = true,
                None => {}
            }
        });
        if create {
            let n = nu.clone();
            self.act(
                &format!(
                    "{} can sign in now.",
                    if n.real_name.is_empty() {
                        &n.name
                    } else {
                        &n.real_name
                    }
                ),
                move || accounts::create(&n.name, &n.real_name, n.admin, &n.password),
            );
        } else if !close {
            self.x.new_user = Some(nu);
        }
    }

    fn edit_user_dialog(&mut self, ui: &mut Ui, me_admin: bool) {
        let Some(mut e) = self.x.edit_user.take() else {
            return;
        };
        let apps = self.x.apps.clone();
        let mut close = false;
        let mut save = false;
        let mut delete = false;
        let child = !e.admin && me_admin && !e.user.current;
        let h = if child { 640.0 } else { 330.0 };
        ui.dialog(520.0, h, |ui, r| {
            let t = ui.theme.clone();
            ui.draw_text(
                e.user.display_name(),
                r.x,
                r.y,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            ui.draw_text(
                &e.user.name,
                r.x,
                r.y + 30.0,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
            let mut y = r.y + 64.0;
            ui.text_field_at(
                "eu-real",
                Rect::new(r.x, y, r.w, size::CONTROL),
                &mut e.real_name,
                "Full name",
                false,
            );
            y += size::CONTROL + space::S;
            ui.text_field_at(
                "eu-pw",
                Rect::new(r.x, y, r.w, size::CONTROL),
                &mut e.password,
                "New password (leave empty to keep it)",
                true,
            );
            y += size::CONTROL + space::M;
            let toggle = |ui: &mut Ui,
                          key: &str,
                          label: &str,
                          val: &mut bool,
                          y: &mut f32,
                          enabled: bool| {
                let sw = Rect::new(r.x, *y, r.w, 32.0);
                let (hov, clicked) = ui.interact_at(key, sw);
                if clicked && enabled {
                    *val = !*val;
                }
                ui.switch(
                    Rect::new(sw.x, sw.y + 5.0, 40.0, 22.0),
                    *val,
                    hov && enabled,
                );
                ui.text_in(
                    label,
                    Rect::new(sw.x + 52.0, sw.y, sw.w - 52.0, sw.h),
                    text::SMALL,
                    FontWeight::Regular,
                    if enabled { t.text } else { t.text_faint },
                    false,
                );
                *y += 38.0;
            };
            toggle(
                ui,
                "eu-admin",
                "Administrator",
                &mut e.admin,
                &mut y,
                me_admin && !e.user.current,
            );
            if child {
                ui.draw_text(
                    "Parental controls",
                    r.x,
                    y + 6.0,
                    text::BODY,
                    FontWeight::Semibold,
                    t.text,
                );
                y += 34.0;
                toggle(
                    ui,
                    "eu-limit",
                    "Limit screen time each day",
                    &mut e.limit,
                    &mut y,
                    true,
                );
                if e.limit {
                    let labels = ["1 h", "2 h", "3 h", "4 h", "5 h", "6 h"];
                    ui.segmented_at(
                        "eu-minutes",
                        Rect::new(r.x + 52.0, y, r.w - 52.0, size::CONTROL_S),
                        &labels,
                        &mut e.minutes,
                    );
                    y += size::CONTROL_S + space::S;
                }
                toggle(
                    ui,
                    "eu-software",
                    "May install and remove software",
                    &mut e.software,
                    &mut y,
                    true,
                );
                toggle(
                    ui,
                    "eu-apps",
                    "Only allow some apps",
                    &mut e.apps_only,
                    &mut y,
                    true,
                );
                if e.apps_only {
                    // A scrolling list of checkboxes.
                    let list = Rect::new(
                        r.x + 52.0,
                        y,
                        r.w - 52.0,
                        (r.bottom() - size::CONTROL - space::M - y).max(60.0),
                    );
                    ui.fill(list, radius::M, t.surface);
                    let rows = (list.h / 28.0) as usize;
                    let at = ui.mem_content("eu-apps-scroll").unwrap_or(0.0);
                    let off = (at as usize).min(apps.len().saturating_sub(rows));
                    if ui.input.pointer.is_some_and(|p| list.contains(p)) && ui.input.scroll != 0.0
                    {
                        let n = (at + ui.input.scroll / 28.0)
                            .clamp(0.0, apps.len().saturating_sub(rows) as f32);
                        ui.mem_set_content("eu-apps-scroll", n);
                    }
                    for (i, (id, name)) in apps.iter().enumerate().skip(off).take(rows) {
                        let rr = Rect::new(
                            list.x + space::S,
                            list.y + 2.0 + (i - off) as f32 * 28.0,
                            list.w - 2.0 * space::S,
                            26.0,
                        );
                        let on = e.apps.contains(id);
                        let (_, clicked) = ui.interact_at(&format!("app{id}"), rr);
                        if clicked {
                            if on {
                                e.apps.retain(|a| a != id);
                            } else {
                                e.apps.push(id.clone());
                            }
                        }
                        let bx = Rect::new(rr.x + 4.0, rr.y + 5.0, 16.0, 16.0);
                        ui.fill(bx, 4.0, if on { t.accent } else { t.surface_active });
                        if on {
                            ui.glyph(Glyph::Check, bx.shrink(2.0), t.on_accent);
                        }
                        ui.text_in(
                            name,
                            Rect::new(rr.x + 30.0, rr.y, rr.w - 30.0, rr.h),
                            text::SMALL,
                            FontWeight::Regular,
                            t.text,
                            false,
                        );
                    }
                }
            }
            let row = Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL);
            let can_delete = me_admin && !e.user.current;
            let dw = ui.button_width("Delete…");
            if can_delete
                && ui.button_at(
                    "Delete…",
                    Rect::new(r.x, row.y, dw, size::CONTROL),
                    ButtonKind::Danger,
                    true,
                )
            {
                delete = true;
            }
            match ui.buttons_at(
                row,
                &[
                    ("Cancel", ButtonKind::Secondary, true),
                    ("Save", ButtonKind::Primary, true),
                ],
            ) {
                Some(0) => close = true,
                Some(_) => save = true,
                None if ui.input.keys.contains(&Key::Escape) => close = true,
                None => {}
            }
        });
        if delete {
            self.x.delete_user = Some(e.user.clone());
            self.x.edit_user = Some(e);
        } else if save {
            let e2 = e.clone();
            self.act("Account saved.", move || {
                let u = &e2.user;
                if e2.real_name != u.real_name {
                    accounts::set_real_name(u.uid, &e2.real_name)?;
                }
                if !e2.password.is_empty() {
                    accounts::set_password(u.uid, &e2.password)?;
                }
                if e2.admin != u.admin {
                    accounts::set_admin(u.uid, e2.admin)?;
                }
                if !e2.admin && !u.current {
                    let any = e2.limit || e2.apps_only || !e2.software;
                    let r = accounts::Restrictions {
                        apps: if e2.apps_only {
                            e2.apps.clone()
                        } else {
                            Vec::new()
                        },
                        daily_minutes: if e2.limit {
                            (e2.minutes as u32 + 1) * 60
                        } else {
                            0
                        },
                        software: e2.software,
                    };
                    let was = accounts::restrictions(&u.name).is_some();
                    if any || was {
                        accounts::set_restrictions(&u.name, if any { Some(&r) } else { None })?;
                    }
                }
                Ok(())
            });
        } else if !close {
            self.x.edit_user = Some(e);
        }
    }

    // ---------- Accessibility ----------

    pub fn accessibility(&mut self, ui: &mut Ui) {
        ui.page_header(
            "Accessibility",
            "Make the desktop easier to see, hear and use.",
        );
        let mut changed = false;
        ui.section("Seeing");
        ui.group("a11y-see", |ui| {
            let a = &mut self.cfg.accessibility;
            changed |= ui.switch_row(
                "High contrast",
                "Black and white, with strong outlines",
                &mut a.high_contrast,
            );
            changed |= ui.switch_row(
                "Large text",
                "Text a size bigger everywhere",
                &mut a.large_text,
            );
            let sizes = [1.0, 1.5, 2.0];
            let mut sel = sizes
                .iter()
                .position(|s| (s - a.cursor_size).abs() < 0.01)
                .unwrap_or(0);
            if ui.segmented_row("Pointer size", &["Normal", "Large", "Larger"], &mut sel) {
                a.cursor_size = sizes[sel];
                changed = true;
            }
            let zooms = [1.0, 1.5, 2.0, 3.0];
            let mut z = zooms
                .iter()
                .position(|s| (s - a.zoom).abs() < 0.05)
                .unwrap_or(if a.zoom > 1.0 { 1 } else { 0 });
            if ui.segmented_row("Zoom", &["Off", "1.5×", "2×", "3×"], &mut z) {
                a.zoom = zooms[z];
                changed = true;
            }
        });
        ui.hint("Super+Alt+= zooms in and Super+Alt+- zooms out, around the pointer.");
        ui.section("Hearing and reading");
        ui.group("a11y-hear", |ui| {
            let a = &mut self.cfg.accessibility;
            changed |= ui.switch_row(
                "Screen reader",
                "Reads notifications and the focused field aloud",
                &mut a.screen_reader,
            );
        });
        ui.hint("Super+Alt+S turns the screen reader on and off. It's a simple reader; for full screen reading of other apps, Orca can be installed with Osmium.");
        ui.section("Typing and motion");
        ui.group("a11y-type", |ui| {
            let a = &mut self.cfg.accessibility;
            changed |= ui.switch_row(
                "Sticky keys",
                "Press Ctrl, Alt, Shift or Super, then the key: no need to hold them together",
                &mut a.sticky_keys,
            );
            changed |= ui.switch_row(
                "Reduce motion",
                "Nothing slides, grows or fades",
                &mut a.reduce_motion,
            );
        });
        if changed {
            self.save();
        }
    }

    // ---------- Keyboard shortcuts ----------

    pub fn shortcuts(&mut self, ui: &mut Ui) {
        ui.page_header("Keyboard shortcuts", "");
        ui.group("shortcuts", |ui| {
            for (action, label, default) in SHORTCUTS {
                let keys = self.cfg.shortcut(action);
                let custom = keys != *default;
                let detail = if custom {
                    format!("{keys}  (default {default})")
                } else {
                    keys.clone()
                };
                if row_buttons(
                    ui,
                    &format!("sc{action}"),
                    label,
                    &detail,
                    &[("Change", ButtonKind::Secondary, true)],
                )
                .is_some()
                {
                    let parts: Vec<&str> = keys.split('+').collect();
                    let has = |m: &str| parts.iter().any(|p| p.eq_ignore_ascii_case(m));
                    let key = if parts.len() == 1 && has("Super") {
                        String::new()
                    } else {
                        parts.last().unwrap_or(&"").to_string()
                    };
                    self.x.shortcut = Some((
                        action.to_string(),
                        [has("Super"), has("Ctrl"), has("Alt"), has("Shift")],
                        key,
                    ));
                }
            }
        });
        ui.space(space::S);
        if !self.cfg.shortcuts.is_empty()
            && ui.button("Reset all to defaults", ButtonKind::Secondary, true)
        {
            self.cfg.shortcuts.clear();
            self.save();
            self.say("Shortcuts reset.", true);
        }
        ui.hint("Super+1 … Super+9 go to that workspace. Games and remote desktops can ask to get every key while they're focused.");
        self.shortcut_dialog(ui);
    }

    fn shortcut_dialog(&mut self, ui: &mut Ui) {
        let Some((action, mut mods, mut key)) = self.x.shortcut.take() else {
            return;
        };
        let label = SHORTCUTS
            .iter()
            .find(|s| s.0 == action)
            .map(|s| s.1)
            .unwrap_or("");
        let mut result: Option<Option<String>> = None;
        let mut keep = true;
        ui.dialog(460.0, 280.0, |ui, r| {
            let t = ui.theme.clone();
            ui.draw_text(label, r.x, r.y, text::TITLE3, FontWeight::Semibold, t.text);
            let y = r.y + 50.0;
            let names = ["Super", "Ctrl", "Alt", "Shift"];
            let mut x = r.x;
            for (i, n) in names.iter().enumerate() {
                let w = ui.button_width(n);
                if ui.button_at(
                    n,
                    Rect::new(x, y, w, size::CONTROL),
                    if mods[i] {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Secondary
                    },
                    true,
                ) {
                    mods[i] = !mods[i];
                }
                x += w + space::S;
            }
            ui.text_field_at(
                "sc-key",
                Rect::new(x, y, r.right() - x, size::CONTROL),
                &mut key,
                "Key, e.g. E or F5",
                false,
            );
            let k = key.trim().to_string();
            let only_super = k.is_empty() && mods == [true, false, false, false];
            let ok = only_super
                || (valid_key(&k)
                    && (mods.iter().any(|m| *m) || k.starts_with('F') || k == "Print"));
            let combo = {
                let mut s = String::new();
                for (i, n) in names.iter().enumerate() {
                    if mods[i] {
                        s.push_str(n);
                        s.push('+');
                    }
                }
                if only_super {
                    "Super".to_string()
                } else {
                    s + &if k.chars().count() == 1 {
                        k.to_uppercase()
                    } else {
                        k.clone()
                    }
                }
            };
            let msg = if ok {
                format!("New shortcut: {combo}")
            } else {
                "Pick a modifier and a key (letters, digits, F1–F12, Print, arrows…)".into()
            };
            ui.text_in(
                &msg,
                Rect::new(r.x, y + size::CONTROL + space::M, r.w, 20.0),
                text::SMALL,
                FontWeight::Regular,
                if ok { t.text_dim } else { t.danger },
                false,
            );
            let row = Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL);
            let dw = ui.button_width("Default");
            if ui.button_at(
                "Default",
                Rect::new(r.x, row.y, dw, size::CONTROL),
                ButtonKind::Ghost,
                true,
            ) {
                result = Some(None);
            }
            match ui.buttons_at(
                row,
                &[
                    ("Cancel", ButtonKind::Secondary, true),
                    ("Set", ButtonKind::Primary, ok),
                ],
            ) {
                Some(0) => keep = false,
                Some(_) => result = Some(Some(combo)),
                None if ui.input.keys.contains(&Key::Escape) => keep = false,
                None => {}
            }
        });
        match result {
            Some(Some(c)) => {
                let clash = SHORTCUTS
                    .iter()
                    .find(|s| s.0 != action && self.cfg.shortcut(s.0).eq_ignore_ascii_case(&c))
                    .map(|s| s.1);
                if let Some(other) = clash {
                    self.say(format!("{c} is already used for “{other}”."), false);
                    self.x.shortcut = Some((action, mods, key));
                    return;
                }
                self.cfg.shortcuts.insert(action, c);
                self.save();
                self.say("Shortcut changed.", true);
            }
            Some(None) => {
                self.cfg.shortcuts.remove(&action);
                self.save();
                self.say("Shortcut set back to the default.", true);
            }
            None if keep => self.x.shortcut = Some((action, mods, key)),
            None => {}
        }
    }

    // ---------- Displays: scale, rotation, night light ----------

    pub fn displays_extras(&mut self, ui: &mut Ui) {
        let outs: Vec<_> = self
            .outputs
            .outputs
            .iter()
            .filter(|o| o.enabled)
            .cloned()
            .collect();
        if !outs.is_empty() {
            ui.section("Scale and rotation");
            ui.group("scale", |ui| {
                for o in &outs {
                    let mut d = self.cfg.display(&o.name);
                    let scales = [1.0, 1.25, 1.5, 1.75, 2.0];
                    let mut s = scales
                        .iter()
                        .position(|x| (x - d.scale).abs() < 0.01)
                        .unwrap_or(0);
                    let title = if outs.len() > 1 {
                        format!("{} scale", o.description)
                    } else {
                        "Scale".into()
                    };
                    let mut changed =
                        ui.segmented_row(&title, &["100%", "125%", "150%", "175%", "200%"], &mut s);
                    let rots = [0, 90, 180, 270];
                    let mut rr = rots.iter().position(|x| *x == d.rotation).unwrap_or(0);
                    let title = if outs.len() > 1 {
                        format!("{} rotation", o.description)
                    } else {
                        "Rotation".into()
                    };
                    changed |= ui.segmented_row(&title, &["None", "90°", "180°", "270°"], &mut rr);
                    if changed {
                        d.scale = scales[s];
                        d.rotation = rots[rr];
                        self.cfg.displays.insert(o.name.clone(), d);
                        self.save();
                        self.say("Display settings applied.", true);
                    }
                }
            });
            ui.hint("Bigger scales make everything larger on sharp (HiDPI) screens. Turn a screen for portrait use with Rotation.");
        }
        ui.section("Night light");
        let mut changed = false;
        ui.group("night", |ui| {
            let n = &mut self.cfg.night_light;
            changed |= ui.switch_row(
                "Night light",
                "Warmer colours, easier on the eyes at night",
                &mut n.enabled,
            );
            let mut warmth = 1.0 - (n.temperature as f32 - 2500.0) / 3500.0;
            if ui.slider_row("Warmth", &mut warmth, 0.0, 1.0) {
                n.temperature = (2500.0 + (1.0 - warmth) * 3500.0).round() as u32;
                changed = true;
            }
            changed |= ui.switch_row(
                "On a schedule",
                "Turns itself on and off at these times",
                &mut n.scheduled,
            );
            if n.scheduled {
                let r = ui.allocate(size::CONTROL + 2.0 * space::M);
                let inner = Rect::new(
                    r.x + space::L,
                    r.y + space::M,
                    r.w - 2.0 * space::L,
                    size::CONTROL,
                );
                let half = (inner.w - space::S) / 2.0;
                let a = ui.text_field_at(
                    "night-from",
                    Rect::new(inner.x, inner.y, half, inner.h),
                    &mut self.x.night_from,
                    "From, e.g. 20:00",
                    false,
                );
                let b = ui.text_field_at(
                    "night-to",
                    Rect::new(inner.x + half + space::S, inner.y, half, inner.h),
                    &mut self.x.night_to,
                    "To, e.g. 07:00",
                    false,
                );
                if a || b {
                    let ok = |s: &str| {
                        s.split_once(':').is_some_and(|(h, m)| {
                            h.trim().parse::<u32>().is_ok_and(|h| h < 24)
                                && m.trim().parse::<u32>().is_ok_and(|m| m < 60)
                        })
                    };
                    if ok(&self.x.night_from) && ok(&self.x.night_to) {
                        n.from = self.x.night_from.trim().to_string();
                        n.to = self.x.night_to.trim().to_string();
                        changed = true;
                    }
                }
            }
        });
        if changed {
            self.save();
        }
    }

    // ---------- Appearance: windows ----------

    pub fn windows_section(&mut self, ui: &mut Ui) {
        ui.section("Windows");
        let mut changed = false;
        ui.group("windows", |ui| {
            let w = &mut self.cfg.windows;
            let counts = ["1", "2", "3", "4", "6", "9"];
            let vals = [1, 2, 3, 4, 6, 9];
            let mut sel = vals.iter().position(|v| *v == w.workspaces).unwrap_or(3);
            if ui.segmented_row("Workspaces", &counts, &mut sel) {
                w.workspaces = vals[sel];
                changed = true;
            }
            changed |= ui.switch_row("Snap to screen edges", "Drag a window to the left or right edge to fill half the screen, to the top to maximize", &mut w.edge_snapping);
            changed |= ui.switch_row("Animations", "Windows, menus and workspaces move smoothly", &mut w.animations);
        });
        ui.hint("Super+Tab shows all windows. Super+Page Up / Page Down switch workspaces; add Shift to take the window along.");
        if changed {
            self.save();
        }
    }
}

fn minutes(m: u32) -> String {
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

impl Settings {
    /// Example hardware for screenshots taken outside a desktop session.
    pub fn demo_extra(&mut self) {
        use ferrite_sys::audio::Device as A;
        // The build machine has no Bluetooth or printers: drop its errors.
        self.message = None;
        if self.x.audio.as_ref().is_none_or(|a| a.outputs.is_empty()) {
            self.x.audio = Some(audio::Audio {
                outputs: vec![
                    A {
                        id: 48,
                        name: "Built-in speakers".into(),
                        volume: 0.62,
                        muted: false,
                        default: true,
                    },
                    A {
                        id: 52,
                        name: "WH-1000XM5 headphones".into(),
                        volume: 0.4,
                        muted: false,
                        default: false,
                    },
                ],
                inputs: vec![A {
                    id: 50,
                    name: "Built-in microphone".into(),
                    volume: 0.8,
                    muted: false,
                    default: true,
                }],
            });
        }
        if self.x.battery.is_none() {
            self.x.battery = Some(power::Battery {
                percent: 72.0,
                charging: false,
                full: false,
                minutes: Some(190),
            });
            self.x.brightness = Some(0.8);
            self.x.profiles = Some((
                "balanced".into(),
                vec![
                    "power-saver".into(),
                    "balanced".into(),
                    "performance".into(),
                ],
            ));
            self.x.power_loaded = true;
        }
        if !matches!(self.x.bt, Some(Some(_))) {
            let dev = |name: &str,
                       icon: &str,
                       addr: &str,
                       paired: bool,
                       connected: bool,
                       battery: Option<u8>| bluetooth::Device {
                path: format!("/org/bluez/hci0/dev_{addr}"),
                address: addr.into(),
                name: name.into(),
                icon: icon.into(),
                paired,
                connected,
                battery,
                rssi: None,
            };
            self.x.bt = Some(Some((
                bluetooth::Adapter {
                    path: "/org/bluez/hci0".into(),
                    powered: true,
                    discovering: true,
                    name: "ferrite".into(),
                    blocked: false,
                },
                vec![
                    dev("WH-1000XM5", "audio-headset", "AA_11", true, true, Some(80)),
                    dev("MX Master 3", "input-mouse", "AA_12", true, false, None),
                    dev("Pixel 9", "phone", "AA_13", false, false, None),
                ],
            )));
        }
        if self.x.printers.as_ref().is_none_or(|p| p.is_empty()) {
            self.x.printers = Some(vec![printers::Printer {
                name: "Brother_HL_L2350DW".into(),
                description: "Brother HL-L2350DW".into(),
                location: "Office".into(),
                enabled: true,
                idle: true,
                default: true,
                jobs: 0,
            }]);
        }
        if self.x.vpns.as_ref().is_none_or(|v| v.is_empty()) {
            self.x.vpns = Some(vec![net::Vpn {
                name: "Work".into(),
                uuid: "1".into(),
                kind: "wireguard".into(),
                active: true,
            }]);
        }
        if self.x.users.as_ref().is_none_or(|u| u.len() < 2) {
            let u = |uid, name: &str, real: &str, admin, restricted, current| accounts::User {
                uid,
                name: name.into(),
                real_name: real.into(),
                admin,
                restricted,
                current,
            };
            self.x.users = Some(vec![
                u(1000, "mateo", "Mateo", true, false, true),
                u(1001, "ana", "Ana", false, false, false),
                u(1002, "luca", "Luca", false, true, false),
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys() {
        assert!(super::valid_key("e"));
        assert!(super::valid_key("F5"));
        assert!(super::valid_key("page_down"));
        assert!(!super::valid_key("ee"));
        assert!(!super::valid_key(""));
    }
}
