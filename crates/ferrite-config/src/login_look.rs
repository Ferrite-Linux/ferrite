//! The login screen looks like the desktop of whoever signs in. It runs as
//! its own user and can't read anyone's settings, so every desktop leaves
//! the part about looks where it can: one file per account, named by uid.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{Appearance, Config};

/// Made at startup by systemd-tmpfiles: everyone can add a file, and only
/// change their own.
const DIR: &str = "/var/lib/ferrite-login";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoginLook {
    pub appearance: Appearance,
    pub high_contrast: bool,
    pub large_text: bool,
}

impl LoginLook {
    pub fn of(cfg: &Config) -> Self {
        let mut appearance = cfg.appearance.clone();
        // Someone's own picture can't be read there, and its name is private.
        if appearance.wallpaper.contains('/') {
            appearance.wallpaper = Appearance::default().wallpaper;
        }
        Self {
            appearance,
            high_contrast: cfg.accessibility.high_contrast,
            large_text: cfg.accessibility.large_text,
        }
    }

    /// Settings with this look, and everything else as it comes.
    pub fn config(self) -> Config {
        let mut cfg = Config {
            appearance: self.appearance,
            ..Default::default()
        };
        cfg.accessibility.high_contrast = self.high_contrast;
        cfg.accessibility.large_text = self.large_text;
        cfg
    }

    /// Leave it for the login screen. Also marks this account as the last
    /// one that was used.
    pub fn publish(&self) -> io::Result<()> {
        let uid = fs::metadata("/proc/self")?.uid();
        self.write(Path::new(DIR), uid)
    }

    fn write(&self, dir: &Path, uid: u32) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        let new = dir.join(format!(".{uid}.{}", std::process::id()));
        fs::write(&new, text)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o644))?;
        fs::rename(&new, dir.join(uid.to_string()))
    }

    /// The look of account `uid`, and when its desktop last started.
    pub fn published(uid: u32) -> Option<(Self, SystemTime)> {
        Self::read(&PathBuf::from(DIR).join(uid.to_string()), uid)
    }

    /// The look of whoever used a desktop last.
    pub fn latest() -> Option<Self> {
        fs::read_dir(DIR)
            .ok()?
            .flatten()
            .filter_map(|e| Self::published(e.file_name().to_str()?.parse().ok()?))
            .max_by_key(|(_, t)| *t)
            .map(|(look, _)| look)
    }

    fn read(path: &Path, uid: u32) -> Option<(Self, SystemTime)> {
        // Anyone can put files there: only a plain, small one counts, and
        // only from the account it's about.
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.uid() != uid {
            return None;
        }
        let mut text = String::new();
        let file = fs::File::open(path).ok()?;
        file.take(16 * 1024).read_to_string(&mut text).ok()?;
        Some((toml::from_str(&text).ok()?, meta.modified().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_survive_the_trip_without_private_names() {
        let dir = std::env::temp_dir().join(format!("ferrite-look-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let mut cfg = Config::default();
        cfg.appearance.accent = "Ocean".into();
        cfg.appearance.wallpaper = "/home/ada/private.png".into();
        let look = LoginLook::of(&cfg);
        look.write(&dir, uid).unwrap();
        let path = dir.join(uid.to_string());
        let (back, _) = LoginLook::read(&path, uid).unwrap();
        assert_eq!(back, look);
        assert_eq!(back.config().accent(), cfg.accent());
        assert!(!fs::read_to_string(&path).unwrap().contains("private"));
        // Somebody else's file doesn't count.
        assert!(LoginLook::read(&path, uid + 1).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
