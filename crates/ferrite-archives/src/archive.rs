//! Reading and writing archives: zip, tar (plain, .gz, .xz, .zst), 7z, and
//! single compressed files. Entry paths that would land outside the
//! destination (absolute, or with ..) are refused.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comp {
    None,
    Gz,
    Xz,
    Zst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Tar(Comp),
    SevenZ,
    /// One compressed file (notes.txt.gz).
    Single(Comp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    TarGz,
    TarXz,
    TarZst,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Zip, Format::TarGz, Format::TarXz, Format::TarZst];
    pub fn ext(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::TarGz => "tar.gz",
            Format::TarXz => "tar.xz",
            Format::TarZst => "tar.zst",
        }
    }
    pub fn note(self) -> &'static str {
        match self {
            Format::Zip => "Opens anywhere",
            Format::TarGz => "Keeps permissions",
            Format::TarXz => "Smallest, slowest",
            Format::TarZst => "Small and fast",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    /// "folder/file.txt", no leading or trailing slash.
    pub path: String,
    pub dir: bool,
    pub size: u64,
}

pub fn detect(p: &Path) -> Option<Kind> {
    let n = p.file_name()?.to_string_lossy().to_lowercase();
    Some(
        if n.ends_with(".zip") || n.ends_with(".jar") || n.ends_with(".cbz") || n.ends_with(".epub")
        {
            Kind::Zip
        } else if n.ends_with(".tar") {
            Kind::Tar(Comp::None)
        } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
            Kind::Tar(Comp::Gz)
        } else if n.ends_with(".tar.xz") || n.ends_with(".txz") {
            Kind::Tar(Comp::Xz)
        } else if n.ends_with(".tar.zst") || n.ends_with(".tzst") {
            Kind::Tar(Comp::Zst)
        } else if n.ends_with(".7z") {
            Kind::SevenZ
        } else if n.ends_with(".gz") {
            Kind::Single(Comp::Gz)
        } else if n.ends_with(".xz") {
            Kind::Single(Comp::Xz)
        } else if n.ends_with(".zst") {
            Kind::Single(Comp::Zst)
        } else {
            return None;
        },
    )
}

/// The archive's name without its extension(s): "photos" for photos.tar.gz.
pub fn stem(p: &Path) -> String {
    let n = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let lower = n.to_lowercase();
    for ext in [
        ".tar.gz", ".tar.xz", ".tar.zst", ".tgz", ".txz", ".tzst", ".tar", ".zip", ".7z", ".gz",
        ".xz", ".zst", ".jar", ".cbz", ".epub",
    ] {
        if lower.ends_with(ext) {
            return n[..n.len() - ext.len()].to_string();
        }
    }
    n
}

fn decompress(r: impl Read + 'static, c: Comp) -> Result<Box<dyn Read>, String> {
    Ok(match c {
        Comp::None => Box::new(r),
        Comp::Gz => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Comp::Zst => Box::new(
            ruzstd::decoding::StreamingDecoder::new(r)
                .map_err(|e| format!("Not a zstd file: {e}"))?,
        ),
        Comp::Xz => {
            // lzma-rs decodes whole streams: fine for the sizes people open here.
            let mut out = Vec::new();
            lzma_rs::xz_decompress(&mut BufReader::new(r), &mut out)
                .map_err(|e| format!("Not an xz file: {e:?}"))?;
            Box::new(std::io::Cursor::new(out))
        }
    })
}

/// A relative path that stays inside the destination, or None.
pub fn safe(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in Path::new(name.trim_start_matches("./")).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn clean(name: &str) -> String {
    name.trim_start_matches("./").trim_matches('/').to_string()
}

pub fn list(p: &Path) -> Result<Vec<Item>, String> {
    let kind = detect(p).ok_or("This isn't an archive Archives knows")?;
    let f = File::open(p).map_err(|e| format!("Couldn't open it: {e}"))?;
    let mut items = Vec::new();
    match kind {
        Kind::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(f))
                .map_err(|e| format!("Not a readable zip file: {e}"))?;
            for i in 0..z.len() {
                let e = z.by_index(i).map_err(|e| e.to_string())?;
                let name = e.name().map(|n| n.to_string()).unwrap_or_default();
                items.push(Item {
                    path: clean(&name),
                    dir: e.is_dir(),
                    size: e.size(),
                });
            }
        }
        Kind::Tar(c) => {
            let mut a = tar::Archive::new(decompress(BufReader::new(f), c)?);
            for e in a
                .entries()
                .map_err(|e| format!("Not a readable tar file: {e}"))?
            {
                let e = e.map_err(|e| format!("The archive is damaged: {e}"))?;
                let path = e
                    .path()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default();
                let dir = e.header().entry_type().is_dir();
                items.push(Item {
                    path: clean(&path),
                    dir,
                    size: e.header().size().unwrap_or(0),
                });
            }
        }
        Kind::SevenZ => {
            let r = sevenz_rust2::ArchiveReader::open(p, sevenz_rust2::Password::empty())
                .map_err(|e| format!("Not a readable 7z file: {e}"))?;
            for e in &r.archive().files {
                items.push(Item {
                    path: clean(e.name()),
                    dir: e.is_directory(),
                    size: e.size(),
                });
            }
        }
        Kind::Single(_) => items.push(Item {
            path: stem(p),
            dir: false,
            size: 0,
        }),
    }
    items.retain(|i| !i.path.is_empty());
    // Folders that only exist as parents of files.
    let mut dirs: HashSet<String> = items
        .iter()
        .filter(|i| i.dir)
        .map(|i| i.path.clone())
        .collect();
    let mut extra = Vec::new();
    for i in &items {
        let mut p = i.path.as_str();
        while let Some((parent, _)) = p.rsplit_once('/') {
            if dirs.insert(parent.to_string()) {
                extra.push(Item {
                    path: parent.to_string(),
                    dir: true,
                    size: 0,
                });
            }
            p = parent;
        }
    }
    items.extend(extra);
    Ok(items)
}

/// Is `path` chosen, by itself or through a chosen folder?
fn wanted(path: &str, only: Option<&HashSet<String>>) -> bool {
    match only {
        None => true,
        Some(set) => set
            .iter()
            .any(|s| path == s || path.starts_with(&format!("{s}/"))),
    }
}

/// Extract (all, or `only` those paths) into `dest`. `progress` gets the
/// number of entries written so far. Returns how many.
pub fn extract(
    p: &Path,
    dest: &Path,
    only: Option<&HashSet<String>>,
    progress: &dyn Fn(usize),
) -> Result<usize, String> {
    let kind = detect(p).ok_or("This isn't an archive Archives knows")?;
    std::fs::create_dir_all(dest).map_err(|e| format!("Couldn't make {}: {e}", dest.display()))?;
    let f = File::open(p).map_err(|e| format!("Couldn't open it: {e}"))?;
    let mut n = 0;
    let write = |rel: &Path, r: &mut dyn Read, mode: Option<u32>| -> Result<(), String> {
        let to = dest.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = BufWriter::new(
            File::create(&to).map_err(|e| format!("Couldn't write {}: {e}", rel.display()))?,
        );
        std::io::copy(r, &mut out).map_err(|e| format!("Couldn't write {}: {e}", rel.display()))?;
        if let Some(m) = mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(m & 0o777));
        }
        Ok(())
    };
    match kind {
        Kind::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(f))
                .map_err(|e| format!("Not a readable zip file: {e}"))?;
            for i in 0..z.len() {
                let mut e = z.by_index(i).map_err(|e| e.to_string())?;
                let name = clean(&e.name().map(|n| n.to_string()).unwrap_or_default());
                if !wanted(&name, only) {
                    continue;
                }
                let Some(rel) = e.enclosed_name() else {
                    continue;
                };
                if e.is_dir() {
                    std::fs::create_dir_all(dest.join(&rel)).map_err(|e| e.to_string())?;
                } else {
                    let mode = e.unix_mode();
                    write(&rel, &mut e, mode)?;
                }
                n += 1;
                progress(n);
            }
        }
        Kind::Tar(c) => {
            let mut a = tar::Archive::new(decompress(BufReader::new(f), c)?);
            a.set_preserve_permissions(true);
            for e in a
                .entries()
                .map_err(|e| format!("Not a readable tar file: {e}"))?
            {
                let mut e = e.map_err(|e| format!("The archive is damaged: {e}"))?;
                let name = clean(
                    &e.path()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default(),
                );
                if !wanted(&name, only) || safe(&name).is_none() {
                    continue;
                }
                // unpack_in refuses paths outside `dest` itself, too.
                e.unpack_in(dest)
                    .map_err(|err| format!("Couldn't write {name}: {err}"))?;
                n += 1;
                progress(n);
            }
        }
        Kind::SevenZ => {
            let mut r = sevenz_rust2::ArchiveReader::open(p, sevenz_rust2::Password::empty())
                .map_err(|e| format!("Not a readable 7z file: {e}"))?;
            let mut err = None;
            r.for_each_entries(|entry, reader| {
                let name = clean(entry.name());
                if wanted(&name, only)
                    && let Some(rel) = safe(&name)
                {
                    if entry.is_directory() {
                        let _ = std::fs::create_dir_all(dest.join(&rel));
                    } else if let Err(e) = write(&rel, reader, None) {
                        err = Some(e);
                        return Ok(false);
                    }
                    n += 1;
                    progress(n);
                } else {
                    // Skip its data.
                    std::io::copy(reader, &mut std::io::sink())?;
                }
                Ok(true)
            })
            .map_err(|e| format!("The archive is damaged: {e}"))?;
            if let Some(e) = err {
                return Err(e);
            }
        }
        Kind::Single(c) => {
            let name = stem(p);
            let rel = safe(&name).ok_or("Bad file name")?;
            let mut r = decompress(BufReader::new(f), c)?;
            write(&rel, &mut r, None)?;
            n = 1;
            progress(n);
        }
    }
    Ok(n)
}

fn walk(base: &Path, rel: &Path, out: &mut Vec<(PathBuf, PathBuf)>) {
    let full = base.join(rel);
    out.push((full.clone(), rel.to_path_buf()));
    if std::fs::symlink_metadata(&full).is_ok_and(|m| m.is_dir())
        && let Ok(rd) = std::fs::read_dir(&full)
    {
        let mut names: Vec<_> = rd.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for n in names {
            walk(base, &rel.join(n), out);
        }
    }
}

/// Pack `files` (files or folders, kept by their own names) into `out`.
pub fn create(
    files: &[PathBuf],
    out: &Path,
    format: Format,
    progress: &dyn Fn(usize),
) -> Result<usize, String> {
    let mut all = Vec::new();
    for f in files {
        let base = f.parent().unwrap_or(Path::new("/"));
        let Some(name) = f.file_name() else { continue };
        walk(base, Path::new(name), &mut all);
    }
    let tmp = out.with_extension("part");
    let file = File::create(&tmp).map_err(|e| format!("Couldn't create {}: {e}", out.display()))?;
    let mut n = 0;
    let result = (|| -> Result<(), String> {
        match format {
            Format::Zip => {
                let mut z = zip::ZipWriter::new(BufWriter::new(file));
                for (full, rel) in &all {
                    let name = rel.to_string_lossy().to_string();
                    let meta = std::fs::symlink_metadata(full).map_err(|e| e.to_string())?;
                    let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions());
                    let opts = zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated)
                        .unix_permissions(mode & 0o777);
                    if meta.is_dir() {
                        z.add_directory(format!("{name}/"), opts)
                            .map_err(|e| e.to_string())?;
                    } else if meta.is_file() {
                        z.start_file(name, opts).map_err(|e| e.to_string())?;
                        let mut r = File::open(full)
                            .map_err(|e| format!("Couldn't read {}: {e}", full.display()))?;
                        std::io::copy(&mut r, &mut z).map_err(|e| e.to_string())?;
                    }
                    n += 1;
                    progress(n);
                }
                z.finish()
                    .map_err(|e| e.to_string())?
                    .flush()
                    .map_err(|e| e.to_string())?;
            }
            Format::TarGz | Format::TarXz | Format::TarZst => {
                // Build the tar, then compress it.
                let mut tar_bytes = Vec::new();
                {
                    let mut t = tar::Builder::new(&mut tar_bytes);
                    t.follow_symlinks(false);
                    for (full, rel) in &all {
                        let meta = std::fs::symlink_metadata(full).map_err(|e| e.to_string())?;
                        if meta.is_dir() {
                            t.append_dir(rel, full).map_err(|e| e.to_string())?;
                        } else {
                            t.append_path_with_name(full, rel)
                                .map_err(|e| format!("Couldn't read {}: {e}", full.display()))?;
                        }
                        n += 1;
                        progress(n);
                    }
                    t.finish().map_err(|e| e.to_string())?;
                }
                let mut w = BufWriter::new(file);
                match format {
                    Format::TarGz => {
                        let mut gz =
                            flate2::write::GzEncoder::new(&mut w, flate2::Compression::default());
                        gz.write_all(&tar_bytes).map_err(|e| e.to_string())?;
                        gz.finish().map_err(|e| e.to_string())?;
                    }
                    Format::TarXz => {
                        lzma_rs::xz_compress(&mut std::io::Cursor::new(&tar_bytes), &mut w)
                            .map_err(|e| format!("{e:?}"))?;
                    }
                    _ => ruzstd::encoding::compress(
                        std::io::Cursor::new(&tar_bytes),
                        &mut w,
                        ruzstd::encoding::CompressionLevel::Fastest,
                    ),
                }
                w.flush().map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&tmp, out).map_err(|e| e.to_string())?;
            Ok(n)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_paths_are_refused() {
        assert!(safe("../etc/passwd").is_none());
        assert!(safe("/etc/passwd").is_none());
        assert!(safe("a/../../b").is_none());
        assert_eq!(safe("./a/b.txt"), Some(PathBuf::from("a/b.txt")));
    }

    #[test]
    fn round_trip() {
        let dir =
            std::env::temp_dir().join(format!("ferrite-archives-test-{}", std::process::id()));
        let src = dir.join("src/folder");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), "hello").unwrap();
        std::fs::write(src.join("b.txt"), "world").unwrap();
        for f in Format::ALL {
            let out = dir.join(format!("test.{}", f.ext()));
            create(std::slice::from_ref(&src), &out, f, &|_| {}).unwrap();
            let items = list(&out).unwrap();
            assert!(
                items.iter().any(|i| i.path == "folder/a.txt"),
                "{f:?}: {items:?}"
            );
            let dest = dir.join(format!("out-{}", f.ext()));
            extract(&out, &dest, None, &|_| {}).unwrap();
            assert_eq!(
                std::fs::read_to_string(dest.join("folder/b.txt")).unwrap(),
                "world"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
