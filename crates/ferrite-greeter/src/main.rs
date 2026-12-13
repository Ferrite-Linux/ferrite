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

use ferrite_ui::{App, ButtonKind, Color, FontWeight, Rect, Ui, WindowOptions};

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
            Some(User {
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
}

impl Greeter {
    fn new() -> Self {
        Self {
            users: users(),
            selected: 0,
            username: String::new(),
            password: String::new(),
            error: None,
            pending: None,
            done: false,
            hostname: std::fs::read_to_string("/proc/sys/kernel/hostname")
                .map(|h| h.trim().to_string())
                .unwrap_or_default(),
            first_frame: true,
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

impl App for Greeter {
    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        // Warm glow behind the card
        ui.fill(Rect::new(0.0, 0.0, w, h), 0.0, Color::hex(0x120e0c));

        let card_w = 420.0f32.min(w - 40.0);
        let rows = self.users.len().clamp(1, 4) as f32;
        let card_h = 250.0
            + if self.users.is_empty() {
                70.0
            } else {
                rows * 72.0
            }
            + 60.0
            + if self.error.is_some() { 70.0 } else { 0.0 };
        let card = Rect::new(
            (w - card_w) / 2.0,
            (h - card_h) / 2.0 - 20.0,
            card_w,
            card_h,
        );
        ui.fill(card, 18.0, t.bg);
        ui.stroke(card, 18.0, 1.0, t.border);
        ui.logo(card.x + card.w / 2.0, card.y + 52.0, 56.0);

        let inner = Rect::new(card.x + 32.0, card.y + 96.0, card.w - 64.0, card.h - 110.0);
        let busy = self.pending.is_some();
        let mut submit = ui.input.keys.contains(&ferrite_ui::Key::Enter);
        ui.scope(inner, |ui| {
            let title = "Welcome to Ferrite";
            let (tw, _) = ui.measure(title, t.heading, FontWeight::Bold);
            let r = ui.allocate(32.0);
            ui.draw_text(
                title,
                r.x + (r.w - tw) / 2.0,
                r.y,
                t.heading,
                FontWeight::Bold,
                t.text,
            );
            let sub = if self.hostname.is_empty() {
                "Sign in".to_string()
            } else {
                format!("Sign in to {}", self.hostname)
            };
            let (sw, _) = ui.measure(&sub, t.small, FontWeight::Regular);
            let r = ui.allocate(28.0);
            ui.draw_text(
                &sub,
                r.x + (r.w - sw) / 2.0,
                r.y,
                t.small,
                FontWeight::Regular,
                t.text_dim,
            );
            ui.space(6.0);

            if self.users.is_empty() {
                ui.text_field("Username", &mut self.username, "Your username", false);
            } else {
                for (i, u) in self.users.iter().enumerate().take(4) {
                    if ui.list_row(
                        &format!("user:{}", u.name),
                        &u.full_name,
                        &u.name,
                        i == self.selected,
                    ) {
                        self.selected = i;
                        self.password.clear();
                        self.error = None;
                    }
                }
            }
            if self.first_frame {
                ui.mem.focus = Some(ferrite_ui::ui::id("Password"));
            }
            ui.text_field("Password", &mut self.password, "", true);
            let label = if busy { "Signing in…" } else { "Sign in" };
            let r = ui.allocate(44.0);
            if ui.button_at(label, r, ButtonKind::Primary, !busy) {
                submit = true;
            }
            if let Some(e) = &self.error {
                ui.space(10.0);
                ui.callout(e, t.danger);
            }
        });
        self.first_frame = false;
        if submit && !busy {
            self.submit();
        }

        // Power buttons, bottom right
        let bw = 120.0;
        let y = h - 64.0;
        if ui.button_at(
            "Shut down",
            Rect::new(w - bw - 24.0, y, bw, 40.0),
            ButtonKind::Secondary,
            true,
        ) {
            let _ = std::process::Command::new("systemctl")
                .arg("poweroff")
                .spawn();
        }
        if ui.button_at(
            "Restart",
            Rect::new(w - 2.0 * bw - 36.0, y, bw, 40.0),
            ButtonKind::Secondary,
            true,
        ) {
            let _ = std::process::Command::new("systemctl")
                .arg("reboot")
                .spawn();
        }
        let os = os_name();
        ui.draw_text(
            &os,
            24.0,
            y + 11.0,
            t.small,
            FontWeight::Regular,
            t.text_dim,
        );
    }

    fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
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
            Err(_) => false,
        }
    }

    fn should_exit(&self) -> bool {
        self.done
    }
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
