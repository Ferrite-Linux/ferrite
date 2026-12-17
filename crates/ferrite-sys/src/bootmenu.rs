//! GRUB's menu: Ferrite's theme, and other systems on this computer.
//!
//! bootupd's own grub.cfg reads `custom.cfg` from the same folder at its end;
//! everything here goes into that and the files it names. The installer sets
//! it up, and `ferrite boot-menu` brings it up to date on every start.

use std::fs;
use std::path::Path;

/// How GRUB starts another system.
#[derive(Clone, Debug, PartialEq)]
pub enum Start {
    /// This file on an EFI partition.
    Efi(String),
    /// The partition's first sector (Windows with a BIOS).
    Sector,
    /// Its own GRUB menu.
    Config(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub name: String,
    /// Of the filesystem `start` is on.
    pub uuid: String,
    pub start: Start,
}

const MARK: &str = "# Made by Ferrite, and made again when Ferrite updates.";

/// With Secure Boot GRUB only takes the font it has built in. Without any
/// font there would be nothing to read: then it stays with plain text.
const CUSTOM: &str = r#"
# Your own entries can go into user-menu.cfg beside this file.
if [ "$timeout" = 1 ]; then
  set timeout=3
fi
set ferrite_font=
if loadfont $prefix/themes/ferrite/inter-18.pf2; then
  loadfont $prefix/themes/ferrite/inter-14.pf2
  set ferrite_font=1
elif loadfont (memdisk)/fonts/unicode.pf2; then
  set ferrite_font=1
elif loadfont unicode; then
  set ferrite_font=1
fi
if [ "$ferrite_font" = 1 -a -f $prefix/themes/ferrite/theme.txt ]; then
  load_video
  insmod gfxterm
  insmod gfxmenu
  insmod png
  set gfxmode=auto
  set gfxpayload=keep
  if terminal_output gfxterm; then
    set theme=$prefix/themes/ferrite/theme.txt
    export theme
  fi
fi
if [ -f $prefix/ferrite-others.cfg ]; then
  source $prefix/ferrite-others.cfg
fi
if [ -f $prefix/user-menu.cfg ]; then
  source $prefix/user-menu.cfg
fi
"#;

fn others_cfg(others: &[Other]) -> String {
    let mut s = String::from(
        "# The other systems the installer found.\nif [ \"$timeout\" = 3 ]; then\n  set timeout=8\nfi\n",
    );
    for o in others {
        // Nothing in a name can end the quotes it's in.
        let name: String = o
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || " .-_()".contains(*c))
            .collect();
        s += &format!(
            "menuentry '{name}' {{\n  insmod part_gpt\n  insmod part_msdos\n  search --no-floppy --fs-uuid --set=root {}\n",
            o.uuid
        );
        s += &match &o.start {
            Start::Efi(p) => format!("  insmod chain\n  chainloader '{p}'\n"),
            Start::Sector => "  insmod ntfs\n  insmod chain\n  chainloader +1\n".into(),
            Start::Config(p) => format!("  configfile '{p}'\n"),
        };
        s += "}\n";
    }
    s
}

/// Write `data` if it isn't there already: all of it or nothing.
fn put(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == data) {
        return Ok(());
    }
    let new = path.with_extension("new");
    fs::write(&new, data)?;
    fs::File::open(&new)?.sync_all()?;
    fs::rename(&new, path)
}

/// Put the theme from `share` and the menu into `boot`/grub2. `others` is
/// only given by the installer.
pub fn install(boot: &Path, share: &Path, others: Option<&[Other]>) -> Result<(), String> {
    let grub = boot.join("grub2");
    if !grub.is_dir() {
        return Ok(());
    }
    let err = |e: std::io::Error| format!("boot menu: {e}");
    let custom = grub.join("custom.cfg");
    // Someone's own file stays as it is.
    if let Ok(old) = fs::read_to_string(&custom)
        && !old.starts_with(MARK)
    {
        return Ok(());
    }
    if share.is_dir() {
        let theme = grub.join("themes/ferrite");
        fs::create_dir_all(&theme).map_err(err)?;
        for f in fs::read_dir(share).map_err(err)?.flatten() {
            let data = fs::read(f.path()).map_err(err)?;
            put(&theme.join(f.file_name()), &data).map_err(err)?;
        }
    }
    if let Some(o) = others.filter(|o| !o.is_empty()) {
        put(&grub.join("ferrite-others.cfg"), others_cfg(o).as_bytes()).map_err(err)?;
    }
    put(&custom, format!("{MARK}\n{CUSTOM}").as_bytes()).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside_their_quotes() {
        let s = others_cfg(&[Other {
            name: "Win' { reboot }".into(),
            uuid: "ABCD-1234".into(),
            start: Start::Efi("/EFI/Microsoft/Boot/bootmgfw.efi".into()),
        }]);
        assert!(s.contains("menuentry 'Win  reboot ' {\n"));
        assert!(s.contains("chainloader '/EFI/Microsoft/Boot/bootmgfw.efi'"));
    }

    #[test]
    fn leaves_someones_own_menu_alone() {
        let dir = std::env::temp_dir().join(format!("ferrite-boot-{}", std::process::id()));
        let grub = dir.join("grub2");
        fs::create_dir_all(&grub).unwrap();
        install(&dir, Path::new("/nonexistent"), None).unwrap();
        let ours = fs::read_to_string(grub.join("custom.cfg")).unwrap();
        assert!(ours.starts_with(MARK));
        fs::write(grub.join("custom.cfg"), "set timeout=30\n").unwrap();
        install(&dir, Path::new("/nonexistent"), None).unwrap();
        let mine = fs::read_to_string(grub.join("custom.cfg")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(mine, "set timeout=30\n");
    }
}
