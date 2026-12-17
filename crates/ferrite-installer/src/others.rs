//! The systems beside Ferrite, and how GRUB starts them.

use std::path::Path;

use ferrite_sys::bootmenu::{Other, Start};

use crate::layout::{self, Part, looking_into};

pub fn uuid(node: &str) -> Option<String> {
    let out = std::process::Command::new("blkid")
        .args(["-p", "-s", "UUID", "-o", "value", node])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).then_some(s)
}

pub fn find(disk: &str) -> Vec<Other> {
    let mut out = Vec::new();
    let Some(table) = layout::read_table(disk, u64::MAX) else {
        return out;
    };
    for p in &table.parts {
        let Some(id) = uuid(&p.node) else { continue };
        let found = if layout::uefi() {
            if !p.is_esp() {
                continue;
            }
            looking_into(p, |dir| Some(on_esp(dir)))
        } else {
            in_bios(p)
        };
        out.extend(found.into_iter().flatten().map(|(name, start)| Other {
            name,
            uuid: id.clone(),
            start,
        }));
    }
    out
}

/// `path` under `dir`, with the names spelled as they are on the disk.
fn real_path(dir: &Path, path: &str) -> Option<String> {
    let (mut at, mut spelled) = (dir.to_path_buf(), String::new());
    for part in path.split('/') {
        let name = std::fs::read_dir(&at)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| n.eq_ignore_ascii_case(part))?;
        at.push(&name);
        spelled += &format!("/{name}");
    }
    Some(spelled)
}

fn on_esp(dir: &Path) -> Vec<(String, Start)> {
    let mut out = Vec::new();
    if let Some(p) = real_path(dir, "EFI/Microsoft/Boot/bootmgfw.efi") {
        out.push(("Windows".to_string(), Start::Efi(p)));
    }
    let arch = if cfg!(target_arch = "aarch64") {
        "aa64"
    } else {
        "x64"
    };
    let mut vendors: Vec<String> = std::fs::read_dir(dir.join("EFI"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !["boot", "microsoft"].contains(&n.to_lowercase().as_str()))
        .collect();
    vendors.sort();
    for v in vendors {
        // The signed first stage if there is one, for Secure Boot.
        let first = ["shim", "grub", "systemd-boot"]
            .iter()
            .find_map(|f| real_path(dir, &format!("EFI/{v}/{f}{arch}.efi")));
        if let Some(p) = first {
            let mut name: String = v.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            if let Some(c) = name.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            if !name.is_empty() {
                out.push((name, Start::Efi(p)));
            }
        }
    }
    out
}

fn in_bios(p: &Part) -> Option<Vec<(String, Start)>> {
    looking_into(p, |dir| {
        if p.fstype == "ntfs" {
            return real_path(dir, "bootmgr").map(|_| vec![("Windows".to_string(), Start::Sector)]);
        }
        [
            "boot/grub/grub.cfg",
            "boot/grub2/grub.cfg",
            "grub/grub.cfg",
            "grub2/grub.cfg",
        ]
        .iter()
        .find(|f| dir.join(f).exists())
        .map(|f| {
            let name = std::fs::read_to_string(dir.join("etc/os-release"))
                .ok()
                .and_then(|t| layout::os_name(&t))
                .unwrap_or_else(|| "Linux".into());
            vec![(name, Start::Config(format!("/{f}")))]
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_windows_and_linux_on_an_efi_partition() {
        let dir = std::env::temp_dir().join(format!("ferrite-esp-{}", std::process::id()));
        let arch = if cfg!(target_arch = "aarch64") {
            "aa64"
        } else {
            "x64"
        };
        for f in [
            "EFI/Microsoft/Boot/bootmgfw.efi".to_string(),
            format!("EFI/ubuntu/shim{arch}.efi"),
            format!("EFI/BOOT/BOOT{arch}.EFI"),
        ] {
            let f = dir.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "").unwrap();
        }
        let found = on_esp(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Windows", "Ubuntu"]);
    }
}
