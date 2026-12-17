//! ferrite-greeter: Ferrite's login screen.
//!
//! Runs under greetd inside a kiosk ferrite-comp:
//!   [default_session] command = "ferrite-comp -- ferrite-greeter"
//! On a good password it asks greetd to start `ferrite-comp --desktop` and
//! exits; the greeter's compositor exits with it and greetd starts the session.
//!
//!   ferrite-greeter --screenshot FILE   render the screen to a PNG and exit

mod greetd;

use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use ferrite_config::{Config, LoginLook, WALLPAPERS, Wallpaper};
use ferrite_ui::theme::text;
use ferrite_ui::{App, FontWeight, Glyph, Image, Rect, Theme, Ui, WindowOptions, radius, space};

/// The desktop session; its log goes to the journal (`journalctl -t ferrite-desktop`).
const SESSION: &[&str] = &[
    "systemd-cat",
    "-t",
    "ferrite-desktop",
    "ferrite-comp",
    "--desktop",
];

struct User {
    name: String,
    full_name: String,
    /// How this account's desktop looks.
    look: Config,
    /// When that desktop last started.
    seen: Option<SystemTime>,
}

/// Accounts people log in to: uid 1000-59999 with a real shell.
fn users() -> Vec<User> {
    let text = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let shell = f.get(6)?;
            if !(1000..60000).contains(&uid)
                || shell.ends_with("nologin")
                || shell.ends_with("false")
            {
                return None;
            }
            let gecos = f.get(4).and_then(|g| g.split(',').next()).unwrap_or("");
            let (look, seen) = LoginLook::published(uid)
                .map(|(l, t)| (l.config(), Some(t)))
                .unwrap_or_default();
            Some(User {
                look,
                seen,
                name: f[0].to_string(),
                full_name: if gecos.is_empty() {
                    f[0].to_string()
                } else {
                    gecos.to_string()
                },
            })
        })
        .collect()
}

struct Greeter {
    users: Vec<User>,
    selected: usize,
    username: String,
    password: String,
    error: Option<String>,
    pending: Option<Receiver<Result<(), String>>>,
    done: bool,
    hostname: String,
    first_frame: bool,
    /// The blurred wallpaper behind everything, for the window's size.
    backdrop: Option<(&'static str, Image)>,
    clock: String,
}

impl Greeter {
    fn new() -> Self {
        let users = users();
        // Whoever was here last.
        let selected = (0..users.len())
            .rev()
            .max_by_key(|&i| users[i].seen)
            .unwrap_or(0);
        Self {
            users,
            selected,
            username: String::new(),
            password: String::new(),
            error: None,
            pending: None,
            done: false,
            hostname: std::fs::read_to_string("/proc/sys/kernel/hostname")
                .map(|h| h.trim().to_string())
                .unwrap_or_default(),
            first_frame: true,
            backdrop: None,
            clock: clock(),
        }
    }

    fn user(&self) -> String {
        if self.users.is_empty() {
            self.username.trim().to_string()
        } else {
            self.users[self.selected].name.clone()
        }
    }

    fn submit(&mut self) {
        let user = self.user();
        if user.is_empty() || self.pending.is_some() {
            return;
        }
        let password = std::mem::take(&mut self.password);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let cmd = SESSION.iter().map(|s| s.to_string()).collect();
            let env = vec![
                "XDG_SESSION_TYPE=wayland".to_string(),
                "XDG_SESSION_DESKTOP=ferrite".to_string(),
                "XDG_CURRENT_DESKTOP=Ferrite".to_string(),
            ];
            let _ = tx.send(greetd::login(&user, &password, cmd, env));
        });
        self.error = None;
        self.pending = Some(rx);
    }
}

impl Greeter {
    fn look(&self) -> Option<&Config> {
        self.users.get(self.selected).map(|u| &u.look)
    }

    fn wallpaper(&self) -> &'static Wallpaper {
        let mut look = self.look().cloned().unwrap_or_default();
        if look.appearance.dynamic_wallpaper {
            let hour = chrono::Timelike::hour(&chrono::Local::now());
            look.appearance.wallpaper = ferrite_config::daylight_wallpaper(hour).into();
        }
        look.wallpaper().unwrap_or(&WALLPAPERS[0])
    }
}

impl App for Greeter {
    /// The colours of the selected account. The backdrop is always dark, so
    /// the rest is too.
    fn theme(&self) -> Option<Theme> {
        let cfg = self.look()?;
        let a = &cfg.accessibility;
        Some(Theme::for_settings(
            cfg.accent(),
            false,
            a.high_contrast,
            a.large_text,
        ))
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        // The same backdrop and clock as the lock screen.
        let wallpaper = self.wallpaper();
        if self.backdrop.as_ref().is_none_or(|(n, b)| {
            *n != wallpaper.name || b.width != w as u32 || b.height != h as u32
        }) {
            let small = ferrite_ui::wallpaper::render_preset(
                (w as u32 / 24).max(4),
                (h as u32 / 24).max(4),
                wallpaper,
            );
            self.backdrop = Some((
                wallpaper.name,
                ferrite_ui::wallpaper::backdrop(&small, w as u32, h as u32),
            ));
        }
        if let Some((_, b)) = &self.backdrop {
            ui.image(b, Rect::new(0.0, 0.0, w, h));
        }
        let (cw, ch) = ui.measure(&self.clock, text::DISPLAY, FontWeight::Light);
        let top = (h * 0.14).max(30.0);
        ui.draw_text(
            &self.clock,
            (w - cw) / 2.0,
            top,
            text::DISPLAY,
            FontWeight::Light,
            t.text,
        );
        let date = chrono::Local::now().format("%A %-d %B").to_string();
        let (dw, _) = ui.measure(&date, text::TITLE3, FontWeight::Regular);
        ui.draw_text(
            &date,
            (w - dw) / 2.0,
            top + ch + space::XS,
            text::TITLE3,
            FontWeight::Regular,
            t.text.mix(t.text_dim, 0.5),
        );

        let col_w = 300.0;
        let col = Rect::new(
            (w - col_w) / 2.0,
            (h * 0.48).max(top + ch + 70.0),
            col_w,
            300.0,
        );
        let busy = self.pending.is_some();
        let mut submit = false;
        let mut y = col.y;
        if self.users.is_empty() {
            ui.glyph(
                Glyph::User,
                Rect::new(col.x + col.w / 2.0 - 24.0, y + 12.0, 48.0, 48.0),
                t.text_dim,
            );
            y += 96.0;
            ui.scope(Rect::new(col.x, y, col.w, 60.0), |ui| {
                ui.text_field_at(
                    "Username",
                    Rect::new(ui.area.x, ui.area.y, col.w, 42.0),
                    &mut self.username,
                    "Username",
                    false,
                );
            });
            y += 42.0 + space::S;
        } else {
            let u = &self.users[self.selected];
            let name = if u.full_name.is_empty() {
                u.name.clone()
            } else {
                u.full_name.clone()
            };
            ui.avatar(&name, col.x + col.w / 2.0, y + 36.0, 36.0);
            let (nw, _) = ui.measure(&name, text::TITLE3, FontWeight::Semibold);
            ui.draw_text(
                &name,
                col.x + (col.w - nw) / 2.0,
                y + 84.0,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            y += 124.0;
        }
        if self.first_frame || ui.mem.focus.is_none() {
            ui.mem.focus = Some(ferrite_ui::ui::id("Password"));
        }
        let field = Rect::new(col.x, y, col.w, 42.0);
        if ui.password_entry("Password", field, &mut self.password, busy) {
            submit = true;
        }
        y = field.bottom() + space::M;
        if let Some(e) = &self.error {
            let (ew, _) = ui.measure(e, text::SMALL, FontWeight::Medium);
            ui.draw_text(
                e,
                col.x + (col.w - ew.min(col.w)) / 2.0,
                y,
                text::SMALL,
                FontWeight::Medium,
                t.danger.mix(t.text, 0.35),
            );
        }
        y += 40.0;
        // Other accounts: small chips to switch to.
        if self.users.len() > 1 {
            let chips: Vec<(usize, String)> = self
                .users
                .iter()
                .enumerate()
                .take(5)
                .map(|(i, u)| {
                    (
                        i,
                        if u.full_name.is_empty() {
                            u.name.clone()
                        } else {
                            u.full_name.clone()
                        },
                    )
                })
                .collect();
            let widths: Vec<f32> = chips
                .iter()
                .map(|(_, n)| ui.measure(n, text::SMALL, FontWeight::Medium).0 + 44.0)
                .collect();
            let total: f32 = widths.iter().sum::<f32>() + space::S * (chips.len() - 1) as f32;
            let mut x = (w - total) / 2.0;
            for ((i, n), cwid) in chips.iter().zip(widths) {
                let r = Rect::new(x, y, cwid, 32.0);
                let (hovered, clicked) = ui.interact_at(&format!("user:{i}"), r);
                let on = *i == self.selected;
                ui.fill(
                    r,
                    16.0,
                    if on {
                        t.surface_active
                    } else if hovered {
                        t.surface_hover
                    } else {
                        t.surface.with_alpha(180)
                    },
                );
                ui.avatar(n, r.x + 16.0, r.y + 16.0, 11.0);
                ui.text_in(
                    n,
                    Rect::new(r.x + 34.0, r.y, cwid - 42.0, r.h),
                    text::SMALL,
                    FontWeight::Medium,
                    if on { t.text } else { t.text_dim },
                    false,
                );
                if clicked && !on {
                    self.selected = *i;
                    self.password.clear();
                    self.error = None;
                    self.first_frame = true;
                }
                x += cwid + space::S;
            }
        }
        self.first_frame = false;
        if submit && !busy {
            self.submit();
        }

        // Bottom bar: the system on the left, power on the right.
        let by = h - space::XL - 32.0;
        let os = os_name();
        let label = if self.hostname.is_empty() {
            os
        } else {
            format!("{os} · {}", self.hostname)
        };
        ui.text_in(
            &label,
            Rect::new(space::XL, by, w / 2.0, 32.0),
            text::SMALL,
            FontWeight::Regular,
            t.text_dim,
            false,
        );
        let mut x = w - space::XL;
        for (label, glyph, cmd) in [
            ("Shut down", Glyph::Power, "poweroff"),
            ("Restart", Glyph::Restart, "reboot"),
        ] {
            let bw = ui.measure(label, text::SMALL, FontWeight::Medium).0 + 44.0;
            x -= bw;
            let r = Rect::new(x, by, bw, 32.0);
            let (hovered, clicked) = ui.interact_at(cmd, r);
            if hovered {
                ui.fill(r, radius::M, t.surface_hover.with_alpha(200));
            }
            ui.glyph(
                glyph,
                Rect::new(r.x + 12.0, r.y + 8.0, 16.0, 16.0),
                t.text_dim,
            );
            ui.text_in(
                label,
                Rect::new(r.x + 34.0, r.y, bw - 40.0, r.h),
                text::SMALL,
                FontWeight::Medium,
                if hovered { t.text } else { t.text_dim },
                false,
            );
            if clicked {
                let _ = std::process::Command::new("systemctl").arg(cmd).spawn();
            }
            x -= space::XS;
        }
    }

    fn poll(&mut self) -> bool {
        let now = clock();
        let tick = now != self.clock;
        self.clock = now;
        let Some(rx) = &self.pending else {
            return tick;
        };
        match rx.try_recv() {
            Ok(Ok(())) => {
                self.done = true;
                true
            }
            Ok(Err(e)) => {
                self.error = Some(e);
                self.pending = None;
                self.first_frame = true; // focus the password again
                true
            }
            Err(_) => tick,
        }
    }

    fn should_exit(&self) -> bool {
        self.done
    }
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn os_name() -> String {
    std::fs::read_to_string("/usr/lib/os-release")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_string())
        })
        .unwrap_or_else(|| "Ferrite".into())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut app = Greeter::new();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let path = args.get(i + 1).map(String::as_str).unwrap_or("greeter.png");
        if let Err(e) = ferrite_ui::render_png(&mut app, 1280, 800, std::path::Path::new(path)) {
            eprintln!("ferrite-greeter: {e}");
            std::process::exit(1);
        }
        return;
    }
    let options = WindowOptions {
        title: "Ferrite".into(),
        app_id: "org.ferrite.Greeter".into(),
        size: (1280, 800),
        fullscreen: true,
    };
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-greeter: {e}");
        std::process::exit(1);
    }
}
