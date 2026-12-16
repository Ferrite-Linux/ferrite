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
                Command::new("/usr/libexec/ferrite-share")
                    .arg(uri)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .map(str::to_owned)
                            .collect()
                    })
                    .ok_or_else(|| {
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
