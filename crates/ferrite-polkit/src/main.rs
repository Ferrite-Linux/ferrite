//! `ferrite-polkit` - the desktop's polkit authentication agent.
//!
//! The desktop starts it once per session. It registers with polkitd for
//! this login session; when an app asks for something that needs a password
//! (installing for everyone, changing another account, `pkexec`...), polkitd
//! calls `BeginAuthentication` here and a small window asks for it. The
//! password never goes over D-Bus: it goes to polkit's own setuid helper,
//! which checks it with PAM and tells polkitd the answer.
//!
//!   ferrite-polkit                    run the agent
//!   ferrite-polkit --screenshot FILE  render the dialog to a PNG and exit

mod helper;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use ferrite_ui::theme::text;
use ferrite_ui::{App, ButtonKind, FontWeight, Glyph, Hue, Rect, Ui, WindowOptions, space};
use zbus::zvariant::{OwnedValue, Value};

const PATH: &str = "/org/ferrite/PolkitAgent";

/// Errors polkitd understands.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Cancelled(String),
    Failed(String),
}

/// One request from polkitd, handed to the window thread.
struct Request {
    message: String,
    action: String,
    cookie: String,
    /// Accounts whose password will do, as (uid, name, real name).
    users: Vec<(u32, String, String)>,
    reply: async_channel::Sender<Result<(), String>>,
}

struct Agent {
    tx: Mutex<Sender<Request>>,
    /// Cookies polkitd has cancelled (the app gave up, or it timed out).
    cancelled: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> Result<(), AgentError> {
        let users = users(&identities);
        if users.is_empty() {
            return Err(AgentError::Failed("No account can approve this.".into()));
        }
        let (reply, answer) = async_channel::bounded(1);
        let req = Request {
            message,
            action: action_id,
            cookie,
            users,
            reply,
        };
        if self.tx.lock().unwrap().send(req).is_err() {
            return Err(AgentError::Failed("The agent is shutting down.".into()));
        }
        match answer.recv().await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(why)) => Err(AgentError::Cancelled(why)),
            Err(_) => Err(AgentError::Cancelled("Dismissed".into())),
        }
    }

    fn cancel_authentication(&self, cookie: String) {
        self.cancelled.lock().unwrap().push(cookie);
    }
}

/// The unix-user identities, the person signed in first.
fn users(identities: &[(String, HashMap<String, OwnedValue>)]) -> Vec<(u32, String, String)> {
    let me = my_uid();
    let mut out: Vec<(u32, String, String)> = identities
        .iter()
        .filter(|(kind, _)| kind == "unix-user")
        .filter_map(|(_, d)| u32::try_from(d.get("uid")?).ok())
        .filter_map(|uid| {
            let (name, real) = account(uid)?;
            Some((uid, name, real))
        })
        .collect();
    out.sort_by_key(|(uid, ..)| (*uid != me, *uid));
    out.dedup_by_key(|(uid, ..)| *uid);
    out
}

fn my_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map_or(u32::MAX, |m| m.uid())
}

/// (login name, real name) of `uid` from the user database.
fn account(uid: u32) -> Option<(String, String)> {
    let out = std::process::Command::new("getent")
        .args(["passwd", &uid.to_string()])
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout);
    let f: Vec<&str> = line.trim().split(':').collect();
    let name = f.first().filter(|n| !n.is_empty())?.to_string();
    let real = f
        .get(4)
        .map(|g| g.split(',').next().unwrap_or("").to_string())
        .unwrap_or_default();
    Some((name, real))
}

/// This login session's id, for registering with polkitd.
fn session_id(conn: &zbus::blocking::Connection) -> zbus::Result<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.is_empty()
    {
        return Ok(id);
    }
    let manager = zbus::blocking::Proxy::new(
        conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    let path: zbus::zvariant::OwnedObjectPath =
        manager.call("GetSessionByPID", &(std::process::id(),))?;
    let session = zbus::blocking::Proxy::new(
        conn,
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )?;
    session.get_property("Id")
}

fn register(
    tx: Sender<Request>,
    cancelled: Arc<Mutex<Vec<String>>>,
) -> zbus::Result<zbus::blocking::Connection> {
    let agent = Agent {
        tx: Mutex::new(tx),
        cancelled,
    };
    let conn = zbus::blocking::connection::Builder::system()?
        .serve_at(PATH, agent)?
        .build()?;
    let id = session_id(&conn)?;
    let mut subject: HashMap<&str, Value> = HashMap::new();
    subject.insert("session-id", Value::from(id.as_str()));
    let locale = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into());
    conn.call_method(
        Some("org.freedesktop.PolicyKit1"),
        "/org/freedesktop/PolicyKit1/Authority",
        Some("org.freedesktop.PolicyKit1.Authority"),
        "RegisterAuthenticationAgent",
        &(("unix-session", subject), locale.as_str(), PATH),
    )?;
    Ok(conn)
}

/// The password window for one request.
struct Dialog {
    message: String,
    action: String,
    cookie: String,
    users: Vec<(u32, String, String)>,
    user: usize,
    password: String,
    error: String,
    checking: Option<Receiver<Result<(), String>>>,
    reply: Option<async_channel::Sender<Result<(), String>>>,
    cancelled: Arc<Mutex<Vec<String>>>,
    done: bool,
}

impl Dialog {
    fn finish(&mut self, result: Result<(), String>) {
        if let Some(r) = self.reply.take() {
            let _ = r.send_blocking(result);
        }
        self.done = true;
    }

    fn submit(&mut self) {
        let (_, name, _) = self.users[self.user].clone();
        let cookie = self.cookie.clone();
        let password = std::mem::take(&mut self.password);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(helper::authenticate(&name, &cookie, &password));
        });
        self.error.clear();
        self.checking = Some(rx);
    }
}

impl App for Dialog {
    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let w = ui.width();
        let pad = space::XL;
        let busy = self.checking.is_some();
        ui.badge(Glyph::Shield, Hue::Rust, Rect::new(pad, pad, 44.0, 44.0));
        ui.draw_text(
            "Authentication needed",
            pad + 60.0,
            pad + 2.0,
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
        ui.text_in(
            &self.action,
            Rect::new(pad + 60.0, pad + 26.0, w - pad * 2.0 - 60.0, 18.0),
            text::CAPTION,
            FontWeight::Regular,
            t.text_faint,
            false,
        );
        let body = Rect::new(pad, pad + 64.0, w - 2.0 * pad, 200.0);
        let mut y = body.y;
        ui.scope(Rect::new(body.x, y, body.w, 90.0), |ui| {
            ui.label(&self.message);
        });
        y += 56.0;
        let who = if self.users.len() > 1 {
            let names: Vec<String> = self
                .users
                .iter()
                .map(|(_, n, r)| if r.is_empty() { n.clone() } else { r.clone() })
                .collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            ui.draw_text(
                "Password of",
                body.x,
                y + 8.0,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
            let r = Rect::new(body.x + 90.0, y, body.w - 90.0, 34.0);
            if !busy {
                ui.segmented_at("who", r, &refs, &mut self.user);
            }
            y += 46.0;
            String::new()
        } else {
            let (_, n, r) = &self.users[0];
            format!(
                "Enter the password of {}.",
                if r.is_empty() { n } else { r }
            )
        };
        if !who.is_empty() {
            ui.draw_text(
                &who,
                body.x,
                y,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
            y += 26.0;
        }
        let field = Rect::new(body.x, y, body.w, 40.0);
        let mut pw = std::mem::take(&mut self.password);
        // Typing goes straight into the field (also after a wrong password).
        if !busy && ui.mem.focus.is_none() {
            ui.mem.focus = Some(ferrite_ui::ui::id("pw"));
        }
        let go = ui.password_entry("pw", field, &mut pw, busy);
        self.password = pw;
        y += 50.0;
        if !self.error.is_empty() {
            ui.draw_text(
                &self.error,
                body.x,
                y,
                text::SMALL,
                FontWeight::Medium,
                t.danger,
            );
        }
        let h = ui.area.h;
        let bw = 110.0;
        let row = Rect::new(
            w - pad - 2.0 * bw - space::S,
            h - pad - 36.0,
            2.0 * bw + space::S,
            36.0,
        );
        let ready = !busy && !self.password.is_empty();
        match ui.buttons_at(
            row,
            &[
                ("Cancel", ButtonKind::Secondary, !busy),
                ("Authenticate", ButtonKind::Primary, ready),
            ],
        ) {
            Some(0) => self.finish(Err("Cancelled".into())),
            Some(1) => self.submit(),
            _ if go => self.submit(),
            _ => {}
        }
        if ui.input.key(ferrite_ui::Key::Escape) && !busy {
            self.finish(Err("Cancelled".into()));
        }
    }

    fn poll(&mut self) -> bool {
        if self.cancelled.lock().unwrap().contains(&self.cookie) {
            self.finish(Err("Cancelled by the app".into()));
            return true;
        }
        let Some(rx) = &self.checking else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(())) => {
                self.checking = None;
                self.finish(Ok(()));
                true
            }
            Ok(Err(e)) => {
                self.checking = None;
                self.error = e;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.checking = None;
                self.error = "The password check stopped unexpectedly.".into();
                true
            }
        }
    }

    fn close_requested(&mut self) -> bool {
        self.finish(Err("Cancelled".into()));
        true
    }

    fn should_exit(&self) -> bool {
        self.done
    }
}

fn options() -> WindowOptions {
    WindowOptions {
        title: "Authentication needed".into(),
        app_id: "ferrite-polkit".into(),
        size: (480, 360),
        fullscreen: false,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let path = args
            .get(i + 1)
            .cloned()
            .unwrap_or_else(|| "polkit.png".into());
        let (reply, _keep) = async_channel::bounded(1);
        let mut d = Dialog {
            message: "Authentication is required to install software for everyone.".into(),
            action: "org.freedesktop.packagekit.package-install".into(),
            cookie: String::new(),
            users: vec![
                (1000, "mateo".into(), "Mateo".into()),
                (1001, "ana".into(), "Ana".into()),
            ],
            user: 0,
            password: "secret".into(),
            error: "That password didn't work. Try again.".into(),
            checking: None,
            reply: Some(reply),
            cancelled: Arc::default(),
            done: false,
        };
        if let Err(e) = ferrite_ui::render_png(&mut d, 480, 360, std::path::Path::new(&path)) {
            eprintln!("ferrite-polkit: {e}");
            std::process::exit(1);
        }
        return;
    }

    let (tx, rx) = channel::<Request>();
    let cancelled: Arc<Mutex<Vec<String>>> = Arc::default();
    let _conn = match register(tx, cancelled.clone()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ferrite-polkit: could not register with polkit: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("ferrite-polkit: registered");
    // One window at a time; polkitd queues the rest.
    for req in rx {
        let dialog = Dialog {
            message: req.message,
            action: req.action,
            cookie: req.cookie,
            users: req.users,
            user: 0,
            password: String::new(),
            error: String::new(),
            checking: None,
            reply: Some(req.reply.clone()),
            cancelled: cancelled.clone(),
            done: false,
        };
        if let Err(e) = ferrite_ui::run(Box::new(dialog), options()) {
            eprintln!("ferrite-polkit: window: {e}");
        }
        // Closed without an answer (the window went away): that's a no.
        let _ = req.reply.try_send(Err("Dismissed".into()));
    }
}
