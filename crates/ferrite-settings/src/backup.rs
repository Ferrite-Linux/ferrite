//! A schedule is bound to an existing destination using a random marker.
//! Never recreate a missing mount or overwrite an earlier snapshot.
use crate::welcome::{Copied, copy_to};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

fn config() -> PathBuf {
    ferrite_ui::picker::home().join(".config/ferrite/backup.json")
}
pub fn enabled() -> bool {
    config().is_file()
}
fn timer(action: &str) -> io::Result<()> {
    if Command::new("systemctl")
        .args(["--user", action, "--now", "ferrite-backup.timer"])
        .status()?
        .success()
    {
        Ok(())
    } else {
        Err(io::Error::other("Could not change the backup timer."))
    }
}
pub fn disable() -> io::Result<()> {
    timer("disable")?;
    fs::remove_file(config())
}
pub fn enable(source: &Path, dest: &Path) -> io::Result<()> {
    let src = source.canonicalize()?;
    let dst = dest.canonicalize()?;
    if !src.is_dir() || !dst.is_dir() || dst.starts_with(&src) {
        return Err(io::Error::other("Choose a destination outside the source."));
    }
    let id = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    let id = id.trim();
    let marker = dst.join(format!(".ferrite-{id}"));
    fs::File::create_new(&marker)?;
    let path = config();
    fs::create_dir_all(path.parent().unwrap())?;
    let temp = path.with_extension(format!("{id}.tmp"));
    let data = serde_json::to_vec(&(src, dst, id))?;
    use std::io::Write;
    fs::File::create_new(&temp)?.write_all(&data)?;
    fs::rename(temp, &path)?;
    if let Err(e) = timer("enable") {
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}
pub fn run() -> io::Result<()> {
    let path = config();
    let (src, dst, id): (PathBuf, PathBuf, String) = serde_json::from_slice(&fs::read(&path)?)?;
    let result = snapshot(&src, &dst, &id);
    let status = match &result {
        Ok(c) => format!(
            "Latest daily copy saved in {}.{}",
            c.dir.display(),
            c.problems()
        ),
        Err(e) => format!("The last daily backup failed. {e}"),
    };
    fs::write(path.with_extension("status"), status)?;
    result.map(|_| ())
}
pub fn status() -> String {
    fs::read_to_string(config().with_extension("status")).unwrap_or_default()
}
fn snapshot(src: &Path, dst: &Path, id: &str) -> io::Result<Copied> {
    if dst.canonicalize()? != dst
        || src.canonicalize()? != src
        || !dst
            .join(format!(".ferrite-{id}"))
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    {
        return Err(io::Error::other("Reconnect the original backup folder."));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // Always the same name until it's whole: what's left of a copy cut short
    // (switched off, unplugged) goes before the next one, so they can't pile up.
    let partial = dst.join(format!(".ferrite-partial-{id}"));
    if partial.symlink_metadata().is_ok() {
        fs::remove_dir_all(&partial)?;
    }
    let mut copy = copy_to(src, &partial)?;
    let version = dst.join(format!("Ferrite backup {stamp}"));
    fs::rename(&partial, &version)?;
    copy.dir = version;
    Ok(copy)
}
#[test]
fn disconnected_destination_and_restore() {
    let root = std::env::temp_dir().join(format!("ferrite-daily-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let src = root.join("src");
    let dst = root.join("external");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    fs::write(src.join("file"), "first").unwrap();
    assert!(snapshot(&src, &dst, "test").is_err());
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    fs::write(dst.join(".ferrite-test"), []).unwrap();
    // What an interrupted backup left goes away.
    fs::create_dir(dst.join(".ferrite-partial-test")).unwrap();
    fs::write(dst.join(".ferrite-partial-test/half"), "x").unwrap();
    let old = snapshot(&src, &dst, "test").unwrap().dir;
    assert!(!dst.join(".ferrite-partial-test").exists());
    assert!(!old.join("half").exists());
    fs::write(src.join("file"), "second").unwrap();
    let new = snapshot(&src, &dst, "test").unwrap().dir;
    assert_ne!(old, new);
    let restored = crate::welcome::copy_tree(&old, &root).unwrap().dir;
    assert_eq!(fs::read_to_string(restored.join("file")).unwrap(), "first");
    assert_eq!(fs::read_to_string(new.join("file")).unwrap(), "second");
    fs::remove_dir_all(root).unwrap();
}
