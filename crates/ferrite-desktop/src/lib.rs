//! Desktop plumbing shared by Ferrite's apps (freedesktop.org conventions):
//! file types, which app opens what, launching, and the Trash.

pub mod apps;
pub mod print;
pub mod trash;

use std::path::{Path, PathBuf};

pub use apps::{DesktopApp, apps_for, default_app, launch, open_path};

/// The MIME type of `path`: folders are `inode/directory`, others by
/// extension, falling back to a peek at the content.
pub fn mime_type(path: &Path) -> String {
    if path.is_dir() {
        return "inode/directory".into();
    }
    if let Some(m) = mime_guess::from_path(path).first() {
        return m.essence_str().to_string();
    }
    // No extension: text if the start of the file is valid UTF-8.
    let mut buf = [0u8; 512];
    let n = std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut buf))
        .unwrap_or(0);
    if n > 0 && std::str::from_utf8(&buf[..n]).is_ok() && !buf[..n].contains(&0) {
        "text/plain".into()
    } else {
        "application/octet-stream".into()
    }
}

/// A file's type for people: "PNG image", "Folder", ...
pub fn kind_name(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "Folder".into();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    let m = mime_type(path);
    let (top, _) = m.split_once('/').unwrap_or((&m, ""));
    let what = match top {
        "image" => "image",
        "audio" => "audio",
        "video" => "video",
        "text" => "text",
        "font" => "font",
        _ if m.contains("zip")
            || m.contains("tar")
            || m.contains("compressed")
            || m.contains("x-7z")
            || m.contains("xz") =>
        {
            "archive"
        }
        _ if m == "application/pdf" => "document",
        _ => "file",
    };
    if ext.is_empty() {
        format!("{}{}", what[..1].to_uppercase(), &what[1..])
    } else {
        format!("{ext} {what}")
    }
}

/// `file://` URI to a path (percent-decoding).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).to_string()))
}

/// A name for a copy of `path` in `dir` that doesn't exist yet:
/// "photo.png", "photo (2).png", ...
pub fn unique_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|e| e.to_str());
    // ".tar.gz" style double extensions stay together.
    let (stem, ext) = match (stem.strip_suffix(".tar"), ext) {
        (Some(s), Some(e)) => (s.to_string(), Some(format!("tar.{e}"))),
        _ => (stem.to_string(), ext.map(str::to_string)),
    };
    for n in 2.. {
        let candidate = match &ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let p = dir.join(candidate);
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

/// Copy a file or a whole folder.
pub fn copy_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        std::os::unix::fs::symlink(target, to)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_recursive(&e.path(), &to.join(e.file_name()))?;
        }
    } else {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// Move a file or folder, copying across filesystems.
pub fn move_path(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV: different filesystems.
            copy_recursive(from, to)?;
            remove_recursive(from)
        }
        Err(e) => Err(e),
    }
}

pub fn remove_recursive(p: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(p)?;
    if meta.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Total size of a file or folder (folders walked; symlinks not followed).
pub fn disk_usage(p: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| disk_usage(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}
