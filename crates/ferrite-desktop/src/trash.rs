//! The Trash, as the freedesktop.org spec lays it out: files in
//! ~/.local/share/Trash/files, where they came from in Trash/info.

use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("Trash")
}

#[derive(Clone, Debug)]
pub struct Trashed {
    /// Where it is now (inside Trash/files).
    pub path: PathBuf,
    /// Where it was.
    pub original: PathBuf,
    pub deleted: String,
}

fn encode(p: &Path) -> String {
    let mut out = String::new();
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Move `path` to the Trash.
pub fn trash(path: &Path) -> std::io::Result<()> {
    trash_with_receipt(path).map(|_| ())
}

pub fn trash_with_receipt(path: &Path) -> std::io::Result<Trashed> {
    let path = std::path::absolute(path)?;
    let d = dir();
    std::fs::create_dir_all(d.join("files"))?;
    std::fs::create_dir_all(d.join("info"))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let target = crate::unique_name(&d.join("files"), &name);
    let tname = target.file_name().unwrap().to_string_lossy().to_string();
    let deleted = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(&path),
        deleted
    );
    std::fs::write(d.join("info").join(format!("{tname}.trashinfo")), info)?;
    if let Err(e) = crate::move_path(&path, &target) {
        let _ = std::fs::remove_file(d.join("info").join(format!("{tname}.trashinfo")));
        return Err(e);
    }
    Ok(Trashed {
        path: target,
        original: path,
        deleted: deleted.replace('T', " "),
    })
}

/// What's in the Trash.
pub fn list() -> Vec<Trashed> {
    let d = dir();
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(d.join("files")) else {
        return v;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let info = std::fs::read_to_string(d.join("info").join(format!("{name}.trashinfo")))
            .unwrap_or_default();
        let mut original = PathBuf::from(&name);
        let mut deleted = String::new();
        for l in info.lines() {
            if let Some(p) = l.strip_prefix("Path=") {
                original = PathBuf::from(decode(p));
            } else if let Some(t) = l.strip_prefix("DeletionDate=") {
                deleted = t.replace('T', " ");
            }
        }
        v.push(Trashed {
            path: e.path(),
            original,
            deleted,
        });
    }
    v
}

/// Put a trashed item back where it was (or next to it if the name is taken).
pub fn restore(item: &Trashed) -> std::io::Result<PathBuf> {
    let parent = item.original.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(parent)?;
    let name = item
        .original
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let to = crate::unique_name(parent, &name);
    crate::move_path(&item.path, &to)?;
    forget(item);
    Ok(to)
}

/// Delete a trashed item for good.
pub fn delete(item: &Trashed) -> std::io::Result<()> {
    crate::remove_recursive(&item.path)?;
    forget(item);
    Ok(())
}

fn forget(item: &Trashed) {
    if let Some(n) = item.path.file_name() {
        let _ = std::fs::remove_file(
            dir()
                .join("info")
                .join(format!("{}.trashinfo", n.to_string_lossy())),
        );
    }
}

/// Delete everything in the Trash.
pub fn empty() -> std::io::Result<()> {
    for item in list() {
        delete(&item)?;
    }
    Ok(())
}
