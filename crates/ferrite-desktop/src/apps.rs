//! Desktop entries (.desktop files): which apps exist, which open a file
//! type, and starting them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct DesktopApp {
    /// The desktop file id, e.g. "org.ferrite.TextEditor.desktop".
    pub id: String,
    pub name: String,
    pub icon: String,
    pub exec: String,
    pub mime_types: Vec<String>,
    pub terminal: bool,
}

fn data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = std::env::var_os("HOME") {
        v.push(PathBuf::from(h).join(".local/share"));
    }
    v.extend(
        std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".into())
            .split(':')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
    );
    v.push("/var/lib/flatpak/exports/share".into());
    v
}

fn parse(id: &str, path: &Path) -> Option<DesktopApp> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut f: HashMap<&str, &str> = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            f.entry(k.trim()).or_insert(v.trim());
        }
    }
    if f.get("Type").copied() != Some("Application")
        || f.get("NoDisplay") == Some(&"true") && !f.contains_key("MimeType")
    {
        return None;
    }
    if f.get("Hidden") == Some(&"true") {
        return None;
    }
    Some(DesktopApp {
        id: id.to_string(),
        name: f.get("Name")?.to_string(),
        icon: f.get("Icon").unwrap_or(&"").to_string(),
        exec: f.get("Exec")?.to_string(),
        mime_types: f
            .get("MimeType")
            .map(|m| {
                m.split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        terminal: f.get("Terminal") == Some(&"true"),
    })
}

/// Every application, first definition of an id wins.
pub fn all_apps() -> Vec<DesktopApp> {
    let mut seen = HashMap::new();
    for d in data_dirs() {
        let Ok(rd) = std::fs::read_dir(d.join("applications")) else {
            continue;
        };
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().to_string();
            if !id.ends_with(".desktop") || seen.contains_key(&id) {
                continue;
            }
            if let Some(a) = parse(&id, &e.path()) {
                seen.insert(id, a);
            }
        }
    }
    let mut v: Vec<DesktopApp> = seen.into_values().collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

/// Default app ids per MIME type from the mimeapps.list files.
fn defaults() -> HashMap<String, Vec<String>> {
    let mut files = Vec::new();
    if let Some(h) = std::env::var_os("HOME") {
        files.push(PathBuf::from(h).join(".config/mimeapps.list"));
    }
    files.push("/etc/xdg/mimeapps.list".into());
    for d in data_dirs() {
        files.push(d.join("applications/mimeapps.list"));
    }
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let mut section = "";
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                section = if line == "[Default Applications]" {
                    "d"
                } else {
                    ""
                };
                continue;
            }
            if section != "d" {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                out.entry(k.trim().to_string()).or_insert_with(|| {
                    v.split(';')
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                });
            }
        }
    }
    out
}

/// Apps that can open `mime` (default first).
pub fn apps_for(mime: &str) -> Vec<DesktopApp> {
    let all = all_apps();
    let top = mime.split('/').next().unwrap_or("");
    let wild = format!("{top}/*");
    let mut v: Vec<DesktopApp> = all
        .iter()
        .filter(|a| a.mime_types.iter().any(|m| m == mime || *m == wild))
        .cloned()
        .collect();
    // Text editors open any text.
    if v.is_empty()
        && (top == "text"
            || mime.contains("json")
            || mime.contains("xml")
            || mime.contains("x-shellscript"))
    {
        v = all
            .iter()
            .filter(|a| a.mime_types.iter().any(|m| m == "text/plain"))
            .cloned()
            .collect();
    }
    if let Some(d) = default_app(mime) {
        v.retain(|a| a.id != d.id);
        v.insert(0, d);
    }
    v
}

/// The app that opens `mime` by default.
pub fn default_app(mime: &str) -> Option<DesktopApp> {
    let all = all_apps();
    let defs = defaults();
    let top = mime.split('/').next().unwrap_or("");
    for key in [mime.to_string(), format!("{top}/*")] {
        if let Some(ids) = defs.get(&key) {
            for id in ids {
                if let Some(a) = all.iter().find(|a| &a.id == id) {
                    return Some(a.clone());
                }
            }
        }
    }
    all.into_iter()
        .find(|a| a.mime_types.iter().any(|m| m == mime))
}

/// Make `app_id` the default for `mime` (in ~/.config/mimeapps.list).
pub fn set_default(mime: &str, app_id: &str) -> std::io::Result<()> {
    let path =
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/mimeapps.list");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut out = String::new();
    let mut in_def = false;
    let mut done = false;
    for line in text.lines() {
        if line.trim().starts_with('[') {
            if in_def && !done {
                out.push_str(&format!("{mime}={app_id};\n"));
                done = true;
            }
            in_def = line.trim() == "[Default Applications]";
        } else if in_def && line.split_once('=').is_some_and(|(k, _)| k.trim() == mime) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !done {
        if !in_def {
            out.push_str("[Default Applications]\n");
        }
        out.push_str(&format!("{mime}={app_id};\n"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, out)
}

/// Split an Exec line into words (handles simple quoting).
fn split_exec(exec: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ' ' if !quoted => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Start `app` with `files` (may be empty). Detached from us.
pub fn launch(app: &DesktopApp, files: &[PathBuf]) -> std::io::Result<()> {
    let mut args = Vec::new();
    let mut used = false;
    for w in split_exec(&app.exec) {
        match w.as_str() {
            "%f" | "%u" => {
                used = true;
                if let Some(f) = files.first() {
                    args.push(f.to_string_lossy().to_string());
                }
            }
            "%F" | "%U" => {
                used = true;
                args.extend(files.iter().map(|f| f.to_string_lossy().to_string()));
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => args.push(w.replace("%%", "%")),
        }
    }
    if !used {
        args.extend(files.iter().map(|f| f.to_string_lossy().to_string()));
    }
    if app.terminal {
        args.splice(0..0, ["alacritty".to_string(), "-e".to_string()]);
    }
    let Some((prog, rest)) = args.split_first() else {
        return Err(std::io::Error::other("empty Exec line"));
    };
    spawn_detached(prog, rest)
}

/// Run a program without waiting for it or keeping it as our child.
pub fn spawn_detached(prog: &str, args: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A new session, so closing our window doesn't take it down.
    unsafe {
        cmd.pre_exec(|| {
            libc_setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ())
}

unsafe extern "C" {
    fn setsid() -> i32;
}
fn libc_setsid() {
    unsafe {
        setsid();
    }
}

/// Open `path` with its default app. Errors say what to do.
pub fn open_path(path: &Path) -> Result<(), String> {
    let mime = crate::mime_type(path);
    let app = default_app(&mime).or_else(|| apps_for(&mime).into_iter().next());
    match app {
        Some(a) => {
            launch(&a, &[path.to_path_buf()]).map_err(|e| format!("Couldn't start {}: {e}", a.name))
        }
        None => Err(format!(
            "No app can open {} files yet. Osmium can find one.",
            crate::kind_name(path, false)
        )),
    }
}
