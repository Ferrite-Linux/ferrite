//! `ferrite-portal` - the Settings backend of xdg-desktop-portal for the
//! Ferrite desktop (installed as /usr/libexec/ferrite-portal, started by
//! D-Bus when xdg-desktop-portal first needs it).
//!
//! Apps that don't know Ferrite (GNOME's libadwaita apps, GTK 4, Qt,
//! Flatpaks, browsers) ask the portal for `org.freedesktop.appearance`:
//! whether to be dark or light, the accent colour and high contrast. We
//! answer from Ferrite's own settings and tell them right away when
//! Settings → Appearance changes.

use std::collections::HashMap;
use std::time::Duration;

use ferrite_config::Config;
use zbus::zvariant::{OwnedValue, Value};

const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.ferrite";
const PATH: &str = "/org/freedesktop/portal/desktop";
const IFACE: &str = "org.freedesktop.impl.portal.Settings";
const NS: &str = "org.freedesktop.appearance";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
}

/// What Ferrite tells other toolkits.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Appearance {
    /// 1: prefer dark, 2: prefer light.
    color_scheme: u32,
    /// sRGB, 0..1.
    accent: (f64, f64, f64),
    /// 0: normal, 1: higher contrast.
    contrast: u32,
}

impl Appearance {
    fn of(cfg: &Config) -> Self {
        let a = cfg.accent();
        let ch = |shift: u32| f64::from((a >> shift) & 0xff) / 255.0;
        Self {
            color_scheme: if cfg.light() { 2 } else { 1 },
            accent: (ch(16), ch(8), ch(0)),
            contrast: u32::from(cfg.accessibility.high_contrast),
        }
    }

    fn get(&self, key: &str) -> Option<Value<'static>> {
        Some(match key {
            "color-scheme" => Value::from(self.color_scheme),
            "accent-color" => Value::from(self.accent),
            "contrast" => Value::from(self.contrast),
            _ => return None,
        })
    }

    const KEYS: [&str; 3] = ["color-scheme", "accent-color", "contrast"];
}

fn owned(v: Value<'_>) -> OwnedValue {
    v.try_into().expect("plain values convert")
}

/// Does `ns` match one of the patterns ReadAll was given? A pattern may end
/// in `*`; none at all means everything.
fn wanted(patterns: &[String], ns: &str) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|p| match p.strip_suffix('*') {
            Some(prefix) => ns.starts_with(prefix),
            None => p == ns || p.is_empty(),
        })
}

struct Settings;

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        let mut out = HashMap::new();
        if wanted(&namespaces, NS) {
            let now = Appearance::of(&Config::load());
            let keys = Appearance::KEYS
                .iter()
                .filter_map(|k| Some((k.to_string(), owned(now.get(k)?))))
                .collect();
            out.insert(NS.to_string(), keys);
        }
        out
    }

    fn read(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
        if namespace == NS
            && let Some(v) = Appearance::of(&Config::load()).get(key)
        {
            return Ok(owned(v));
        }
        Err(PortalError::NotFound(format!("{namespace} {key}")))
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        2
    }
}

fn main() {
    let conn = match zbus::blocking::connection::Builder::session()
        .and_then(|b| b.name(BUS_NAME))
        .and_then(|b| b.serve_at(PATH, Settings))
        .and_then(|b| b.build())
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ferrite-portal: {e}");
            std::process::exit(1);
        }
    };
    // Settings writes desktop.toml; when it changes, say what's different.
    let mut stamp = Config::stamp();
    let mut last = Appearance::of(&Config::load());
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let s = Config::stamp();
        if s == stamp {
            continue;
        }
        stamp = s;
        let now = Appearance::of(&Config::load());
        for key in Appearance::KEYS {
            if now.get(key) != last.get(key)
                && let Some(v) = now.get(key)
                && let Err(e) =
                    conn.emit_signal(None::<()>, PATH, IFACE, "SettingChanged", &(NS, key, v))
            {
                eprintln!("ferrite-portal: {e}");
            }
        }
        last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(wanted(&[], NS));
        assert!(wanted(&["org.freedesktop.*".into()], NS));
        assert!(wanted(&[NS.into()], NS));
        assert!(!wanted(&["org.gnome.*".into()], NS));
    }

    #[test]
    fn appearance_follows_style() {
        let mut cfg = Config::default();
        assert_eq!(Appearance::of(&cfg).color_scheme, 1);
        cfg.appearance.style = "light".into();
        assert_eq!(Appearance::of(&cfg).color_scheme, 2);
        let (r, _, b) = Appearance::of(&cfg).accent;
        assert!(r > b, "Rust is orange");
    }
}
