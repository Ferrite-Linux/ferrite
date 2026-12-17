use super::*;
use std::process::Command;

#[derive(Default)]
pub struct Network {
    address: String,
    rows: Vec<String>,
    message: String,
    rx: Option<Receiver<Result<Vec<String>, String>>>,
    path: Option<PathBuf>,
}

fn valid(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix("smb://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    !host.is_empty()
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        && !rest.contains(['@', '?', '#', '\\'])
        && !rest.chars().any(char::is_control)
}
fn discover() -> Vec<String> {
    let mut list = Vec::new();
    if let Ok(o) = Command::new("avahi-browse")
        .args(["-rtp", "_smb._tcp"])
        .output()
    {
        for line in String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter(|l| l.starts_with("=;"))
        {
            if let Some(host) = line.split(';').nth(6) {
                let uri = format!("smb://{host}");
                if valid(&uri) {
                    list.push(uri)
                }
            }
        }
    }
    list.sort();
    list.dedup();
    list
}
/// Run `gio`, GNOME's file tool. It can't ask anything (a share that wants a
/// password fails), and a server that never answers is given up on.
fn gio(args: &[&str]) -> Option<std::process::Output> {
    Command::new("timeout")
        .args(["30", "gio"])
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
}

/// Connect to a server or share as a guest; no name or password is ever sent.
/// A server gives the addresses of its shares, a share the folder it's at.
fn connect(uri: &str) -> Option<Vec<String>> {
    let uri = uri.trim_end_matches('/');
    let o = gio(&["mount", "--anonymous", uri])?;
    if !o.status.success() && !String::from_utf8_lossy(&o.stderr).contains("already mounted") {
        return None;
    }
    let server_only = !uri.strip_prefix("smb://")?.contains('/');
    let args: &[&str] = if server_only {
        &["list", "--attributes=standard::target-uri", uri]
    } else {
        &["info", "--attributes=standard::type", uri]
    };
    let o = gio(args).filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&o.stdout);
    if server_only {
        return Some(text.lines().filter_map(share_address).collect());
    }
    local_path(&text)
        .filter(|p| Path::new(p).is_dir())
        .map(|p| vec![p.to_owned()])
}

/// The address of a share in a server's list. Its entries are only stand-ins
/// ("smb://nas/._Music") that name the real one.
fn share_address(line: &str) -> Option<String> {
    let uri = line.split_once("standard::target-uri=")?.1;
    let uri = uri.split_whitespace().next()?.trim_end_matches('/');
    uri.starts_with("smb://").then(|| uri.to_owned())
}

/// The folder `gio info` says a share is at.
fn local_path(info: &str) -> Option<&str> {
    info.lines()
        .find_map(|l| l.strip_prefix("local path: "))
        .filter(|p| p.starts_with('/'))
}

impl Network {
    pub fn new() -> Self {
        let mut n = Self {
            address: "smb://".into(),
            ..Self::default()
        };
        n.start(None);
        n
    }
    fn start(&mut self, uri: Option<String>) {
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.rows.clear();
        self.message = if uri.is_none() {
            "Looking for local servers…"
        } else {
            "Connecting as guest…"
        }
        .into();
        std::thread::spawn(move || {
            let result = if let Some(uri) = uri {
                connect(&uri).ok_or_else(|| {
                    "Could not connect. Check the address and guest access.".to_owned()
                })
            } else {
                Ok(discover())
            };
            let _ = tx.send(result);
        });
    }
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let Ok(res) = rx.try_recv() else { return false };
        self.rx = None;
        match res {
            Err(e) => self.message = e,
            Ok(rows) => {
                if let Some(dir) = rows.first().filter(|s| s.starts_with('/')) {
                    self.path = Some(PathBuf::from(dir));
                }
                self.rows = rows.into_iter().filter(|s| valid(s)).collect();
                self.message = if self.rows.is_empty() {
                    "Enter smb://server/share to connect as guest."
                } else {
                    "Choose a local server or shared folder."
                }
                .into();
            }
        }
        true
    }
    pub fn show(&mut self, ui: &mut Ui) -> (bool, Option<PathBuf>) {
        if let Some(path) = self.path.take() {
            // The folder shows with the next frame.
            ui.mem.animating = true;
            return (true, Some(path));
        }
        let close = ui.dialog(580., 410., |ui, r| {
            let t = ui.theme.clone();
            ui.draw_text(
                "Network shares",
                r.x,
                r.y,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            ui.text_field_at(
                "share",
                Rect::new(r.x, r.y + 42., r.w - 112., 36.),
                &mut self.address,
                "smb://server/share",
                false,
            );
            let ready = self.rx.is_none() && valid(self.address.trim());
            if ui.button_at(
                "Connect",
                Rect::new(r.right() - 104., r.y + 42., 104., 36.),
                ButtonKind::Primary,
                ready,
            ) || (ready && ui.input.key(Key::Enter))
            {
                self.start(Some(self.address.trim().into()));
            }
            ui.text_in(
                &self.message,
                Rect::new(r.x, r.y + 84., r.w, 30.),
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            let area = Rect::new(r.x, r.y + 118., r.w, r.h - 168.);
            let offset = ui.scroll_area("servers", area, self.rows.len() as f32 * 36.);
            for (i, name) in self.rows.iter().enumerate() {
                let row = Rect::new(area.x, area.y + i as f32 * 36. - offset, area.w - 12., 36.);
                if row.y < area.y || row.bottom() > area.bottom() {
                    continue;
                }
                ui.text_in(name, row, text::BODY, FontWeight::Regular, t.text, false);
                if ui.list_item(&format!("server-{i}"), row, false).1 {
                    self.address = name.clone();
                    self.start(Some(self.address.clone()));
                    break;
                }
            }
            if ui.button_at(
                "Discover",
                Rect::new(r.x, r.bottom() - 36., 110., 36.),
                ButtonKind::Secondary,
                self.rx.is_none(),
            ) {
                self.start(None)
            }
            ui.button_at(
                "Close",
                Rect::new(r.right() - 86., r.bottom() - 36., 86., 36.),
                ButtonKind::Secondary,
                true,
            ) || ui.input.key(Key::Escape)
        });
        (close, None)
    }
}
#[test]
fn lists_the_real_addresses() {
    let line = "Music\t0\t(mountable)\tstandard::target-uri=smb://nas/Music";
    assert_eq!(share_address(line).as_deref(), Some("smb://nas/Music"));
    assert_eq!(share_address("Music\t0\t(mountable)"), None);
}
#[test]
fn finds_the_shares_folder() {
    let info = "uri: smb://nas/Music\nlocal path: /run/user/1000/gvfs/smb-share:server=nas,share=music\nattributes:\n";
    assert_eq!(
        local_path(info),
        Some("/run/user/1000/gvfs/smb-share:server=nas,share=music")
    );
    assert_eq!(local_path("uri: smb://nas/Music\n"), None);
}
#[test]
fn guest_addresses_only() {
    assert!(valid("smb://server.local/Music"));
    for s in [
        "smb://",
        "smb://user:pass@host/path",
        "file:///tmp",
        "smb://host\nfoo",
    ] {
        assert!(!valid(s))
    }
}
