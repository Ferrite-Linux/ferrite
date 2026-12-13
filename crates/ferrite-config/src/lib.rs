//! Desktop settings, stored in `$XDG_CONFIG_HOME/ferrite/desktop.toml`
//! (`~/.config/ferrite/desktop.toml`). The Settings app writes the file; the
//! compositor notices the change and applies it right away.
//!
//! Every field has a default, so a missing or partial file is fine.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub input: InputConfig,
    pub lock: Lock,
    pub notifications: Notifications,
    /// Per display, by connector name (e.g. "Virtual-1", "HDMI-A-1").
    pub displays: BTreeMap<String, Display>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// One of [`ACCENTS`] by name.
    pub accent: String,
    /// One of [`WALLPAPERS`] by name, or the path of a PNG file.
    pub wallpaper: String,
    pub clock_24h: bool,
    pub clock_seconds: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            accent: "Rust".into(),
            wallpaper: "Ember".into(),
            clock_24h: true,
            clock_seconds: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputConfig {
    /// XKB layout(s), e.g. "us" or "us,de".
    pub keyboard_layout: String,
    pub keyboard_variant: String,
    /// libinput pointer acceleration, -1.0 (slow) ..= 1.0 (fast).
    pub pointer_speed: f64,
    pub natural_scrolling: bool,
    pub tap_to_click: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            keyboard_layout: "us".into(),
            keyboard_variant: String::new(),
            pointer_speed: 0.0,
            natural_scrolling: false,
            tap_to_click: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lock {
    /// Lock the screen after this many idle minutes; 0 = never.
    pub idle_minutes: u32,
}

impl Default for Lock {
    fn default() -> Self {
        Self { idle_minutes: 10 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    /// Keep notifications out of sight (they are still received).
    pub do_not_disturb: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    pub enabled: bool,
    /// Mode as "WIDTHxHEIGHT@HZ"; empty = the display's preferred mode.
    pub mode: String,
    /// Position in the layout (left to right); lower comes first.
    pub order: i32,
    /// The panel lives on the primary display.
    pub primary: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: String::new(),
            order: 0,
            primary: false,
        }
    }
}

/// Accent colours: (name, colour).
pub const ACCENTS: &[(&str, u32)] = &[
    ("Rust", 0xdf6a2b),
    ("Amber", 0xc9962a),
    ("Moss", 0x5f9a4e),
    ("Teal", 0x2f9c94),
    ("Ocean", 0x3d7fc4),
    ("Violet", 0x8a63c9),
    ("Rose", 0xc4507a),
];

/// Built-in wallpapers: (name, top colour, bottom colour, glow colour).
pub const WALLPAPERS: &[(&str, u32, u32, u32)] = &[
    ("Ember", 0x1d1714, 0x0f0c0a, 0xd9631e),
    ("Night", 0x121620, 0x090b10, 0x3d7fc4),
    ("Forest", 0x131a14, 0x090d0a, 0x5f9a4e),
    ("Dusk", 0x1c1420, 0x0d0a10, 0xc4507a),
    ("Graphite", 0x1b1b1d, 0x0c0c0d, 0x8a8a90),
];

impl Config {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        base.join("ferrite/desktop.toml")
    }

    /// Load the file; defaults for anything missing or unreadable.
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Write the file (atomically: write a temp file, then rename).
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    pub fn accent(&self) -> u32 {
        ACCENTS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(&self.appearance.accent))
            .map(|(_, c)| *c)
            .unwrap_or(ACCENTS[0].1)
    }

    pub fn display(&self, name: &str) -> Display {
        self.displays.get(name).cloned().unwrap_or_default()
    }

    /// The modification time of the file, to notice changes.
    pub fn stamp() -> Option<std::time::SystemTime> {
        std::fs::metadata(Self::path())
            .and_then(|m| m.modified())
            .ok()
    }
}

/// The displays the compositor sees, written for the Settings app
/// (`$XDG_RUNTIME_DIR/ferrite-outputs.toml`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputsInfo {
    pub outputs: Vec<OutputInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputInfo {
    pub name: String,
    pub description: String,
    /// "WIDTHxHEIGHT@HZ", best first.
    pub modes: Vec<String>,
    pub current: String,
    pub preferred: String,
    pub enabled: bool,
    pub x: i32,
}

impl OutputsInfo {
    pub fn path() -> PathBuf {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("ferrite-outputs.toml")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(Self::path(), text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_gets_defaults() {
        let c: Config = toml::from_str("[appearance]\naccent = \"Teal\"\n").unwrap();
        assert_eq!(c.accent(), 0x2f9c94);
        assert!(c.appearance.clock_24h);
        assert_eq!(c.lock.idle_minutes, 10);
        let back: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }
}
