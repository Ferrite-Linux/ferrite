//! Desktop settings, stored in `$XDG_CONFIG_HOME/ferrite/desktop.toml`
//! (`~/.config/ferrite/desktop.toml`). The Settings app writes the file; the
//! compositor notices the change and applies it right away.
//!
//! Every field has a default, so a missing or partial file is fine.

mod login_look;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use login_look::LoginLook;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub input: InputConfig,
    pub lock: Lock,
    pub notifications: Notifications,
    pub night_light: NightLight,
    pub launcher: Launcher,
    pub accessibility: Accessibility,
    pub windows: Windows,
    /// Keyboard shortcuts: action name (see [`SHORTCUTS`]) → keys such as
    /// "Super+Return". Missing actions use their default keys.
    pub shortcuts: BTreeMap<String, String>,
    /// Per display, by connector name (e.g. "Virtual-1", "HDMI-A-1").
    pub displays: BTreeMap<String, Display>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelLayout {
    #[default]
    Ferrite,
    Classic,
    Dock,
}

/// Presets for local time. Disabling the schedule restores the user's picture.
pub fn daylight_wallpaper(hour: u32) -> &'static str {
    match hour {
        6..=9 => "Dawn",
        10..=16 => "Lagoon",
        17..=19 => "Dusk",
        _ => "Aurora",
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// One of [`ACCENTS`] by name.
    pub accent: String,
    /// "dark" or "light".
    pub style: String,
    /// One of [`WALLPAPERS`] by name, or the path of a PNG file.
    pub wallpaper: String,
    pub dynamic_wallpaper: bool,
    pub panel_layout: PanelLayout,
    pub clock_24h: bool,
    pub clock_seconds: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            accent: "Rust".into(),
            style: "dark".into(),
            wallpaper: "Ember".into(),
            dynamic_wallpaper: false,
            panel_layout: PanelLayout::Ferrite,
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
    /// The on-screen keyboard comes up when a text field is tapped.
    pub touch_keyboard: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            keyboard_layout: "us".into(),
            keyboard_variant: String::new(),
            pointer_speed: 0.0,
            natural_scrolling: false,
            tap_to_click: true,
            touch_keyboard: true,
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
    pub sounds: bool,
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
    /// Scale: 1.0, 1.25, 1.5, 1.75, 2.0…
    pub scale: f64,
    /// Rotation in degrees clockwise: 0, 90, 180 or 270.
    pub rotation: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NightLight {
    pub enabled: bool,
    /// Colour temperature in kelvin; lower is warmer.
    pub temperature: u32,
    /// Turn on from sunset to sunrise by itself (approximated as `from`..`to`).
    pub scheduled: bool,
    /// "HH:MM".
    pub from: String,
    pub to: String,
}

impl Default for NightLight {
    fn default() -> Self {
        Self {
            enabled: false,
            temperature: 4000,
            scheduled: false,
            from: "20:00".into(),
            to: "07:00".into(),
        }
    }
}

impl NightLight {
    /// Is it on now (`minutes` since midnight)?
    pub fn active_at(&self, minutes: u32) -> bool {
        if !self.scheduled {
            return self.enabled;
        }
        let parse = |s: &str| {
            let (h, m) = s.split_once(':')?;
            Some(h.trim().parse::<u32>().ok()? * 60 + m.trim().parse::<u32>().ok()?)
        };
        let (Some(a), Some(b)) = (parse(&self.from), parse(&self.to)) else {
            return self.enabled;
        };
        if a <= b {
            (a..b).contains(&minutes)
        } else {
            minutes >= a || minutes < b
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launcher {
    /// Desktop file ids (without `.desktop`) pinned in the launcher.
    pub favorites: Vec<String>,
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            favorites: [
                "org.mozilla.firefox",
                "ferrite-files",
                "ferrite-text",
                "osmium",
                "ferrite-settings",
                "Alacritty",
            ]
            .map(String::from)
            .to_vec(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Accessibility {
    pub high_contrast: bool,
    /// Text a size bigger everywhere.
    pub large_text: bool,
    /// Read out focused things and notifications (speech-dispatcher).
    pub screen_reader: bool,
    /// Magnify around the pointer; 1.0 = off. Super+Alt+= / - change it.
    pub zoom: f64,
    /// Modifier keys stay pressed until the next key.
    pub sticky_keys: bool,
    /// No window animations.
    pub reduce_motion: bool,
    /// Pointer size: 1.0 normal, 1.5, 2.0.
    pub cursor_size: f64,
}

impl Default for Accessibility {
    fn default() -> Self {
        Self {
            high_contrast: false,
            large_text: false,
            screen_reader: false,
            zoom: 1.0,
            sticky_keys: false,
            reduce_motion: false,
            cursor_size: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Windows {
    pub workspaces: u32,
    /// Drag a window to a screen edge to fill half of it (top: maximize).
    pub edge_snapping: bool,
    pub animations: bool,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            workspaces: 4,
            edge_snapping: true,
            animations: true,
        }
    }
}

/// Shortcut actions: (name, label, default keys).
pub const SHORTCUTS: &[(&str, &str, &str)] = &[
    ("launcher", "Open the launcher", "Super"),
    ("terminal", "Open a terminal", "Super+Return"),
    ("files", "Open Files", "Super+E"),
    ("settings", "Open Settings", "Super+I"),
    ("overview", "Show all windows", "Super+Tab"),
    ("close", "Close the window", "Super+Q"),
    ("maximize", "Maximize or restore", "Super+Up"),
    ("minimize", "Minimize", "Super+H"),
    ("snap-left", "Fill the left half", "Super+Left"),
    ("snap-right", "Fill the right half", "Super+Right"),
    ("tile-down", "Bottom quarter, or restore", "Super+Down"),
    ("cycle", "Switch windows", "Alt+Tab"),
    ("lock", "Lock the screen", "Super+L"),
    ("screenshot", "Screenshot of the screen", "Print"),
    ("screenshot-area", "Screenshot of an area", "Shift+Print"),
    (
        "record",
        "Record the screen (again to stop)",
        "Super+Shift+R",
    ),
    ("workspace-next", "Next workspace", "Super+Page_Down"),
    ("workspace-prev", "Previous workspace", "Super+Page_Up"),
    (
        "move-next",
        "Move window to next workspace",
        "Super+Shift+Page_Down",
    ),
    (
        "move-prev",
        "Move window to previous workspace",
        "Super+Shift+Page_Up",
    ),
    ("zoom-in", "Zoom in", "Super+Alt+equal"),
    ("zoom-out", "Zoom out", "Super+Alt+minus"),
    (
        "screen-reader",
        "Turn the screen reader on or off",
        "Super+Alt+S",
    ),
];

impl Config {
    /// The keys for a shortcut action, the user's or the default.
    pub fn shortcut(&self, action: &str) -> String {
        self.shortcuts
            .get(action)
            .cloned()
            .or_else(|| {
                SHORTCUTS
                    .iter()
                    .find(|s| s.0 == action)
                    .map(|s| s.2.to_string())
            })
            .unwrap_or_default()
    }
}

impl Default for Display {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: String::new(),
            order: 0,
            primary: false,
            scale: 1.0,
            rotation: 0,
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

/// A built-in wallpaper: a two-colour gradient with three soft glows of
/// colour over it and a faint Ferrite mark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wallpaper {
    pub name: &'static str,
    pub top: u32,
    pub bottom: u32,
    /// (x, y, radius) as fractions of the width/height, colour, strength 0..1.
    pub glows: [(f32, f32, f32, u32, f32); 3],
    /// Made for the light style.
    pub light: bool,
}

const fn wp(
    name: &'static str,
    top: u32,
    bottom: u32,
    glows: [(f32, f32, f32, u32, f32); 3],
    light: bool,
) -> Wallpaper {
    Wallpaper {
        name,
        top,
        bottom,
        glows,
        light,
    }
}

/// Built-in wallpapers. The first dark one and the first light one are the
/// defaults of each style.
pub const WALLPAPERS: &[Wallpaper] = &[
    wp(
        "Ember",
        0x1b1220,
        0x0f0a0c,
        [
            (0.86, 1.02, 0.78, 0xe0622a, 0.55),
            (0.52, 1.10, 0.48, 0xd63c63, 0.30),
            (0.06, -0.08, 0.60, 0x2a6f8a, 0.30),
        ],
        false,
    ),
    wp(
        "Aurora",
        0x0c1322,
        0x070912,
        [
            (0.18, 1.05, 0.70, 0x1fb39f, 0.45),
            (0.80, 0.95, 0.62, 0x7a52e0, 0.45),
            (0.55, -0.15, 0.55, 0x2c74d6, 0.30),
        ],
        false,
    ),
    wp(
        "Patina",
        0x0e1817,
        0x080c0c,
        [
            (0.12, 1.00, 0.70, 0x23a58c, 0.45),
            (0.92, 0.90, 0.55, 0xc8743a, 0.40),
            (0.70, -0.12, 0.50, 0x5c9e4a, 0.25),
        ],
        false,
    ),
    wp(
        "Dusk",
        0x1d1226,
        0x0d0912,
        [
            (0.80, 1.05, 0.72, 0xd8487c, 0.50),
            (0.20, 1.00, 0.60, 0x7a4fd6, 0.40),
            (0.85, -0.10, 0.45, 0xe0942a, 0.25),
        ],
        false,
    ),
    wp(
        "Graphite",
        0x1b1b1e,
        0x0c0c0d,
        [
            (0.82, 1.05, 0.75, 0x8a8a96, 0.28),
            (0.10, -0.10, 0.55, 0x5a6070, 0.20),
            (0.50, 0.50, 0.01, 0x000000, 0.0),
        ],
        false,
    ),
    wp(
        "Dawn",
        0xf8f0ea,
        0xf2e2d8,
        [
            (0.88, 1.05, 0.75, 0xf2a072, 0.60),
            (0.45, 1.15, 0.50, 0xec8fae, 0.45),
            (0.05, -0.10, 0.65, 0x9cc6f0, 0.50),
        ],
        true,
    ),
    wp(
        "Lagoon",
        0xeef5f4,
        0xe1ecef,
        [
            (0.15, 1.05, 0.70, 0x7fd6c6, 0.55),
            (0.85, 0.95, 0.60, 0xb3a4f0, 0.50),
            (0.70, -0.10, 0.50, 0xf6c58a, 0.40),
        ],
        true,
    ),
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

    /// The light style is on.
    pub fn light(&self) -> bool {
        self.appearance.style.eq_ignore_ascii_case("light")
    }

    /// The wallpaper in use, if it is a built-in one (None: a picture file).
    pub fn wallpaper(&self) -> Option<&'static Wallpaper> {
        let name = &self.appearance.wallpaper;
        if name.contains('/') {
            return None;
        }
        Some(
            WALLPAPERS
                .iter()
                .find(|w| w.name.eq_ignore_ascii_case(name))
                .unwrap_or(&WALLPAPERS[0]),
        )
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

#[test]
fn existing_desktops_keep_their_appearance() {
    let a: Appearance = toml::from_str("wallpaper='Ember'").unwrap();
    assert!(!a.dynamic_wallpaper);
    assert_eq!(a.panel_layout, PanelLayout::Ferrite);
    for hour in 0..24 {
        assert!(
            WALLPAPERS
                .iter()
                .any(|w| w.name == daylight_wallpaper(hour))
        );
    }
}
