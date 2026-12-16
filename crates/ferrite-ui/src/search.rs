//! Offline semantic retrieval for native controls and software alternatives.
//! Each synonym group is a vector dimension. A destination can have several
//! example vectors, so opposite requests (save energy / go faster) can lead
//! to the same control without cancelling each other out.
use std::sync::LazyLock;

/// Shared names and badges in the launcher and Settings.
pub fn page_details(key: &str) -> (&'static str, crate::Glyph, crate::Hue) {
    use crate::{Glyph, Hue};
    match key {
        "welcome" => ("Welcome", Glyph::Home, Hue::Rust),
        "appearance" => ("Appearance", Glyph::Palette, Hue::Violet),
        "displays" => ("Displays", Glyph::Display, Hue::Ocean),
        "sound" => ("Sound", Glyph::Volume, Hue::Rose),
        "power" => ("Power", Glyph::Battery, Hue::Moss),
        "network" => ("Network", Glyph::Wifi, Hue::Teal),
        "bluetooth" => ("Bluetooth", Glyph::Bluetooth, Hue::Ocean),
        "printers" => ("Printers & scanners", Glyph::Printer, Hue::Slate),
        "input" => ("Keyboard & mouse", Glyph::Keyboard, Hue::Amber),
        "shortcuts" => ("Shortcuts", Glyph::Command, Hue::Slate),
        "notifications" => ("Notifications & lock", Glyph::Bell, Hue::Rust),
        "accessibility" => ("Accessibility", Glyph::Accessibility, Hue::Ocean),
        "users" => ("Users", Glyph::Users, Hue::Teal),
        "time" => ("Date & time", Glyph::Clock, Hue::Amber),
        "about" => ("About", Glyph::Info, Hue::Slate),
        _ => ("Settings", Glyph::Gear, Hue::Slate),
    }
}

pub struct Destination {
    pub label: &'static str,
    pub page: &'static str,
    pub alternatives: &'static [&'static str],
    examples: &'static str,
}

impl Destination {
    pub fn software(&self) -> bool {
        !self.alternatives.is_empty()
    }
}

const fn setting(label: &'static str, page: &'static str, examples: &'static str) -> Destination {
    Destination {
        label,
        page,
        examples,
        alternatives: &[],
    }
}
const fn software(
    label: &'static str,
    examples: &'static str,
    alternatives: &'static [&'static str],
) -> Destination {
    Destination {
        label,
        page: "",
        examples,
        alternatives,
    }
}
pub static INDEX: &[Destination] = &[
    setting(
        "Power mode",
        "power",
        "power|make computer faster|high performance|slow computer|battery saver|save energy|battery lasts longer|speed up laptop",
    ),
    setting(
        "Brightness",
        "power",
        "dim screen|screen too bright|increase brightness",
    ),
    setting(
        "Welcome",
        "welcome",
        "import bookmarks|transfer bookmarks|daily backups|automatic backups|migration|move my files|transfer|copy files|backup|back up|restore|default applications|default browser",
    ),
    setting("Suspend", "power", "sleep laptop|close lid"),
    setting(
        "Appearance",
        "appearance",
        "wallpaper|background|dark mode|light theme|accent colour|desktop style|dock|classic|panel layout|daylight wallpaper|workspaces|window snapping",
    ),
    setting(
        "Displays",
        "displays",
        "monitor|screen resolution|second display|rotate screen|screen scaling|night light|blue light",
    ),
    setting(
        "Sound",
        "sound",
        "system sounds|notification sounds|volume|speakers|microphone|mute|audio output|headphones",
    ),
    setting(
        "Network",
        "network",
        "wifi|wi fi|internet|wireless network|hotspot|vpn|proxy|ethernet",
    ),
    setting(
        "Bluetooth",
        "bluetooth",
        "pair headphones|pair speaker|pair device|wireless mouse",
    ),
    setting(
        "Printers & scanners",
        "printers",
        "print|scan document|add printer",
    ),
    setting(
        "Keyboard & mouse",
        "input",
        "keyboard layout|trackpad|mouse speed|pointer speed|natural scrolling|touchpad",
    ),
    setting(
        "Shortcuts",
        "shortcuts",
        "hotkeys|key bindings|keyboard shortcuts",
    ),
    setting(
        "Notifications & lock",
        "notifications",
        "do not disturb|stop alerts|silence notifications|lock screen",
    ),
    setting(
        "Accessibility",
        "accessibility",
        "bigger text|larger cursor|high contrast|zoom|screen reader|reduce motion|sticky keys",
    ),
    setting(
        "Users",
        "users",
        "accounts|change password|parental controls|screen time|add user",
    ),
    setting("Date & time", "time", "clock|time zone|timezone|date"),
    setting(
        "About",
        "about",
        "system information|hardware details|os version|computer specs",
    ),
    software(
        "Office suites",
        "microsoft office|office|excel|word|powerpoint|spreadsheet|edit docx|presentation",
        &["libreoffice", "onlyoffice"],
    ),
    software(
        "Photo editors",
        "photoshop|edit photos|image editor|digital painting",
        &["gimp", "krita"],
    ),
    software(
        "Video editors",
        "premiere pro|final cut pro|imovie|edit video",
        &["kdenlive", "shotcut"],
    ),
    software(
        "Windows apps",
        "windows programs|run exe|windows applications|wine",
        &["bottles", "wine"],
    ),
    software(
        "Games",
        "pc games|gaming|steam|epic games",
        &["steam", "heroic games launcher"],
    ),
];

// Small hand-authored concept embeddings. Unknown terms retain their own
// dimension, lowering confidence instead of becoming a match by themselves.
fn vector(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    let mut v = Vec::new();
    for token in lower.split(|c: char| !c.is_alphanumeric()) {
        let term = match token {
            "" | "a" | "an" | "the" | "my" | "is" | "it" | "how" | "to" | "i" | "can"
            | "please" | "make" | "get" | "for" | "up" | "on" | "mode" | "change" | "settings"
            | "set" | "want" => continue,
            "pc" | "mac" | "machine" | "laptop" | "desktop" | "computer" => "computer",
            "faster" | "fast" | "quicker" | "performance" | "speed" | "boost" | "accelerate" => {
                "performance"
            }
            "laggy" | "sluggish" | "slow" => "slow",
            "saving" | "save" | "saver" => "save",
            "energy" | "battery" => "battery",
            "display" | "monitor" | "screen" | "displays" => "screen",
            "bigger" | "larger" | "large" | "enlarge" => "large",
            "cursor" | "pointer" => "pointer",
            "audio" | "sound" => "sound",
            "colour" | "colors" | "colours" | "color" => "color",
            "hotkey" | "hotkeys" | "shortcut" | "shortcuts" => "shortcuts",
            "programs" | "program" | "applications" | "application" | "app" | "apps" => "apps",
            "passwords" | "password" => "password",
            "videos" | "video" => "video",
            "photos" | "photo" | "pictures" | "image" | "images" => "photo",
            "edit" | "editing" | "editor" | "editors" => "edit",
            "pair" | "connect" => "pair",
            "speakers" | "speaker" => "speaker",
            "font" | "text" => "text",
            "games" | "game" | "gaming" => "game",
            _ => token,
        };
        v.push(term.to_owned());
    }
    v.sort_unstable();
    v.dedup();
    v
}

type Prototypes = Vec<Vec<Vec<String>>>;
static VECTORS: LazyLock<Prototypes> = LazyLock::new(|| {
    INDEX
        .iter()
        .map(|d| {
            std::iter::once(d.label)
                .chain(d.examples.split('|'))
                .map(vector)
                .collect()
        })
        .collect()
});

fn cosine(a: &[String], b: &[String]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.;
    }
    let overlap = a.iter().filter(|x| b.binary_search(x).is_ok()).count();
    overlap as f32 / ((a.len() * b.len()) as f32).sqrt()
}

pub fn find(query: &str) -> Vec<&'static Destination> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let v = vector(&q);
    if matches!(v.as_slice(), [word] if word=="computer") {
        return vec![];
    }
    let mut hits = Vec::new();
    for (d, examples) in INDEX.iter().zip(VECTORS.iter()) {
        let label = d.label.to_lowercase();
        let score = if q == label || d.examples.split('|').any(|s| s == q) {
            2.0
        } else if label.starts_with(&q) {
            1.5
        } else {
            examples.iter().map(|e| cosine(&v, e)).fold(0.0, f32::max)
        };
        if score >= 0.65 {
            hits.push((score, d));
        }
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.into_iter().map(|(_, d)| d).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intent_ranking() {
        for (q, label) in [
            ("make computer faster", "Power mode"),
            ("Can I boost my laptop?", "Power mode"),
            ("speed up my PC", "Power mode"),
            ("mouse speed", "Keyboard & mouse"),
            ("make the text larger", "Accessibility"),
            ("connect headphones", "Bluetooth"),
            ("Wi-Fi", "Network"),
            ("Photoshop", "Photo editors"),
            ("Microsoft Office", "Office suites"),
            ("edit videos", "Video editors"),
            ("run .exe", "Windows apps"),
        ] {
            assert_eq!(find(q).first().map(|d| d.label), Some(label), "{q}");
        }
        for q in ["", "the", "my laptop", "zzzzzz", "x' && reboot"] {
            assert!(find(q).is_empty());
        }
    }
}
