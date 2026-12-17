//! The app catalogue: AppStream collections. Fedora's comes with the
//! appstream-data package; Flathub's is downloaded by flatpak.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Fedora,
    Flathub,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Fedora => "Ferrite",
            Source::Flathub => "Flathub",
        }
    }
}

#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub source: Source,
    /// RPM name (Fedora) or Flatpak ref id (Flathub).
    pub package: String,
    pub name: String,
    pub summary: String,
    /// Paragraphs; list items start with "• ".
    pub description: Vec<String>,
    pub icon: Option<PathBuf>,
    pub categories: Vec<String>,
    pub keywords: Vec<String>,
    pub developer: String,
    pub license: String,
    pub homepage: String,
    pub desktop_id: String,
}

/// The categories shown in the sidebar: (label, freedesktop categories).
pub const CATEGORIES: &[(&str, &[&str])] = &[
    (
        "Create",
        &[
            "Graphics",
            "2DGraphics",
            "3DGraphics",
            "Photography",
            "AudioVideoEditing",
        ],
    ),
    (
        "Work",
        &[
            "Office",
            "WordProcessor",
            "Spreadsheet",
            "Presentation",
            "Finance",
            "ProjectManagement",
        ],
    ),
    ("Play", &["Game"]),
    (
        "Audio & Video",
        &["AudioVideo", "Audio", "Video", "Player", "Music"],
    ),
    (
        "Internet",
        &[
            "Network",
            "WebBrowser",
            "Email",
            "Chat",
            "InstantMessaging",
            "FileTransfer",
        ],
    ),
    ("Develop", &["Development", "IDE", "TextEditor", "Debugger"]),
    ("Learn", &["Education", "Science", "Math", "Astronomy"]),
    (
        "Utilities",
        &["Utility", "System", "Settings", "Accessibility"],
    ),
];

/// Where AppStream collections and their icons live.
fn fedora_roots() -> Vec<PathBuf> {
    vec!["/usr/share/swcatalog".into(), "/usr/share/app-info".into()]
}

pub fn flathub_root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let base = home.join(".local/share/flatpak/appstream/flathub");
    // .../flathub/<arch>/active
    let arch = std::fs::read_dir(&base)
        .ok()?
        .flatten()
        .find(|e| e.path().join("active").is_dir())?
        .path();
    Some(arch.join("active"))
}

/// Is there no list of Flathub's apps yet, or one older than a day?
pub fn flathub_is_old() -> bool {
    let Some(list) = flathub_root() else {
        return true;
    };
    // `active` is a link that's replaced with every new list.
    std::fs::symlink_metadata(list)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() > 24 * 3600)
}

fn open_xml(path: &Path) -> Option<Box<dyn BufRead>> {
    let f = std::fs::File::open(path).ok()?;
    if path.extension().is_some_and(|e| e == "gz") {
        Some(Box::new(std::io::BufReader::new(
            flate2::read::GzDecoder::new(f),
        )))
    } else {
        Some(Box::new(std::io::BufReader::new(f)))
    }
}

/// Load every catalogue there is. Apps that can't be installed or shown
/// (no package, not an application) are left out.
pub fn load() -> Vec<App> {
    let mut apps = Vec::new();
    for root in fedora_roots() {
        let Ok(rd) = std::fs::read_dir(root.join("xml")) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if name.ends_with(".xml.gz") || name.ends_with(".xml") {
                parse(&p, &root.join("icons"), Source::Fedora, &mut apps);
            }
        }
    }
    if let Some(root) = flathub_root() {
        for f in ["appstream.xml.gz", "appstream.xml"] {
            let p = root.join(f);
            if p.exists() {
                parse(&p, &root.join("icons"), Source::Flathub, &mut apps);
                break;
            }
        }
    }
    // One entry per (source, id).
    let mut seen = HashMap::new();
    apps.retain(|a| seen.insert((a.source, a.id.clone()), ()).is_none());
    apps
}

fn parse(path: &Path, icons: &Path, source: Source, out: &mut Vec<App>) {
    let Some(r) = open_xml(path) else { return };
    let mut reader = Reader::from_reader(r);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut origin = String::new();
    let mut cur: Option<App> = None;
    let mut is_app = false;
    // Element path inside the component, and whether the current element is translated.
    let mut stack: Vec<String> = Vec::new();
    let mut translated = 0usize;
    let mut text = String::new();
    let mut icon_cached: Option<(u32, String)> = None;
    let mut url_type = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let mut lang = false;
                let mut ty = String::new();
                let mut width = 0u32;
                for a in e.attributes().flatten() {
                    let k = a.key.as_ref();
                    let v = a
                        .unescape_value()
                        .map(|v| v.to_string())
                        .unwrap_or_default();
                    match k {
                        b"xml:lang" => lang = v != "en" && v != "C",
                        b"type" => ty = v,
                        b"width" => width = v.parse().unwrap_or(0),
                        b"origin" if name == "components" => origin = v,
                        _ => {}
                    }
                }
                if name == "component" {
                    is_app = ty == "desktop-application" || ty == "desktop";
                    cur = Some(App {
                        id: String::new(),
                        source,
                        package: String::new(),
                        name: String::new(),
                        summary: String::new(),
                        description: Vec::new(),
                        icon: None,
                        categories: Vec::new(),
                        keywords: Vec::new(),
                        developer: String::new(),
                        license: String::new(),
                        homepage: String::new(),
                        desktop_id: String::new(),
                    });
                    icon_cached = None;
                    stack.clear();
                    translated = 0;
                } else if cur.is_some() {
                    if lang || translated > 0 {
                        translated += 1;
                    }
                    if name == "icon" {
                        url_type = ty.clone();
                        if ty == "cached" {
                            icon_cached = Some((width, String::new()));
                        }
                    } else if name == "url" {
                        url_type = ty;
                    }
                    stack.push(name);
                }
                text.clear();
            }
            Ok(Event::Text(t)) => {
                if let Ok(s) = t.unescape() {
                    if !text.is_empty() && !text.ends_with(' ') {
                        text.push(' ');
                    }
                    text.push_str(&s);
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "component" {
                    if let Some(mut a) = cur.take()
                        && is_app
                        && !a.id.is_empty()
                        && !a.package.is_empty()
                        && !a.name.is_empty()
                    {
                        if let Some((w, file)) = icon_cached.take() {
                            a.icon = find_icon(icons, &origin, w, &file);
                        }
                        out.push(a);
                    }
                    continue;
                }
                let Some(a) = cur.as_mut() else { continue };
                let parent = stack
                    .len()
                    .checked_sub(2)
                    .and_then(|i| stack.get(i))
                    .cloned()
                    .unwrap_or_default();
                stack.pop();
                if translated > 0 {
                    translated -= 1;
                    text.clear();
                    continue;
                }
                let s = std::mem::take(&mut text);
                match (name.as_str(), parent.as_str()) {
                    ("id", "") => a.id = s,
                    ("pkgname", "") => a.package = s,
                    ("bundle", "") if source == Source::Flathub => {
                        // app/org.example.App/x86_64/stable
                        a.package = s.split('/').nth(1).unwrap_or(&s).to_string();
                    }
                    ("name", "") => a.name = s,
                    ("summary", "") => a.summary = s,
                    ("p", "description") => a.description.push(s),
                    ("li", "ul") | ("li", "ol") => a.description.push(format!("• {s}")),
                    ("category", "categories") => a.categories.push(s),
                    ("keyword", "keywords") => a.keywords.push(s.to_lowercase()),
                    ("developer_name", "") | ("name", "developer") => {
                        if a.developer.is_empty() {
                            a.developer = s;
                        }
                    }
                    ("project_license", "") => a.license = s,
                    ("url", "") if url_type == "homepage" => a.homepage = s,
                    ("launchable", "") => a.desktop_id = s,
                    ("icon", "") => {
                        if let Some((_, f)) = icon_cached.as_mut()
                            && f.is_empty()
                        {
                            *f = s;
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
}

fn find_icon(icons: &Path, origin: &str, width: u32, file: &str) -> Option<PathBuf> {
    if file.is_empty() {
        return None;
    }
    let mut sizes = vec![
        format!("{width}x{width}"),
        "128x128".into(),
        "64x64".into(),
        "48x48".into(),
    ];
    sizes.dedup();
    for s in sizes {
        for base in [icons.join(origin).join(&s), icons.join(&s)] {
            let p = base.join(file);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Match apps to a search: name first, then summary and keywords.
pub fn search(apps: &[App], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let alternatives = ferrite_ui::search::find(&q)
        .into_iter()
        .find(|d| d.software())
        .map(|d| d.alternatives)
        .unwrap_or_default();
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut scored: Vec<(u32, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let name = a.name.to_lowercase();
            if name == q || a.package.eq_ignore_ascii_case(&q) {
                return Some((10000, i));
            }
            if let Some(rank) = alternatives.iter().position(|term| {
                name == *term
                    || name.starts_with(&format!("{term} "))
                    || a.package.eq_ignore_ascii_case(term)
            }) {
                return Some((900 - rank as u32, i));
            }
            let mut score = 0;
            for w in &words {
                let s = if name == *w {
                    100
                } else if name.starts_with(w) {
                    60
                } else if name.contains(w) {
                    40
                } else if a.keywords.iter().any(|k| k.starts_with(w))
                    || a.package.to_lowercase().contains(w)
                {
                    25
                } else if a.summary.to_lowercase().contains(w) {
                    10
                } else {
                    return None;
                };
                score += s;
            }
            Some((score, i))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| apps[a.1].name.cmp(&apps[b.1].name))
    });
    scored.into_iter().map(|(_, a)| a).take(200).collect()
}

pub fn in_category(a: &App, cats: &[&str]) -> bool {
    a.categories.iter().any(|c| cats.contains(&c.as_str()))
}

#[test]
fn alternatives_follow_exact_names() {
    let entry = |name: &str| App {
        name: name.into(),
        package: name.to_lowercase(),
        source: Source::Fedora,
        id: String::new(),
        summary: String::new(),
        description: vec![],
        icon: None,
        categories: vec![],
        keywords: vec![],
        developer: String::new(),
        license: String::new(),
        homepage: String::new(),
        desktop_id: String::new(),
    };
    let apps = [
        entry("Krita"),
        entry("GIMP"),
        entry("Photoshop"),
        entry("Firefox"),
    ];
    let names = |q: &str| {
        search(&apps, q)
            .iter()
            .map(|&i| apps[i].name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names("Photoshop"), ["Photoshop", "GIMP", "Krita"]);
    assert_eq!(names("photo editors"), ["GIMP", "Krita"]);
    assert_eq!(names("Firefox"), ["Firefox"]);
}
