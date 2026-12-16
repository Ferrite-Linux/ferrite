//! Finding disks Ferrite can be installed on.

use std::collections::HashSet;
use std::process::Command;

use serde::Deserialize;

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    /// e.g. /dev/nvme0n1
    pub path: String,
    pub size: u64,
    pub model: String,
    /// e.g. nvme, sata, usb, virtio
    pub transport: String,
    pub removable: bool,
}

impl Disk {
    pub fn title(&self) -> String {
        if self.model.is_empty() {
            format!("{} disk", pretty_transport(&self.transport))
        } else {
            self.model.clone()
        }
    }

    pub fn detail(&self) -> String {
        let mut s = format!("{}  ·  {}", human_size(self.size), self.path);
        if self.removable {
            s.push_str("  ·  removable");
        }
        s
    }
}

pub const MIN_SIZE: u64 = 12 * 1000 * 1000 * 1000;

fn pretty_transport(t: &str) -> &str {
    match t {
        "nvme" => "NVMe",
        "sata" | "ata" => "SATA",
        "usb" => "USB",
        "" | "virtio" => "Virtual",
        other => other,
    }
}

pub fn human_size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 {
        format!("{:.1} TB", gb / 1000.0)
    } else {
        format!("{:.0} GB", gb)
    }
}

#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<Dev>,
}

#[derive(Deserialize)]
struct Dev {
    path: String,
    size: Option<u64>,
    model: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    rm: Option<bool>,
    ro: Option<bool>,
    tran: Option<String>,
}

/// Disks that are big enough and are not the one the live system runs from.
pub fn list() -> Result<Vec<Disk>, String> {
    let out = Command::new("lsblk")
        .args([
            "--json",
            "--bytes",
            "--nodeps",
            "--output",
            "PATH,SIZE,MODEL,TYPE,RM,RO,TRAN",
        ])
        .output()
        .map_err(|e| format!("lsblk: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let parsed: Lsblk =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("lsblk output: {e}"))?;
    let busy = busy_disks();
    Ok(parsed
        .blockdevices
        .into_iter()
        .filter(|d| d.kind == "disk" && !d.ro.unwrap_or(false))
        .filter(|d| !busy.contains(&d.path))
        .map(|d| Disk {
            path: d.path,
            size: d.size.unwrap_or(0),
            model: d.model.unwrap_or_default().trim().to_string(),
            transport: d.tran.unwrap_or_default(),
            removable: d.rm.unwrap_or(false),
        })
        .filter(|d| d.size >= MIN_SIZE)
        .collect())
}

/// Disks holding the running system or the live medium.
fn busy_disks() -> HashSet<String> {
    let mut busy = HashSet::new();
    for mnt in ["/", "/sysroot", "/run/initramfs/live", "/boot"] {
        let Ok(out) = Command::new("findmnt")
            .args(["-no", "SOURCE", mnt])
            .output()
        else {
            continue;
        };
        let source = String::from_utf8_lossy(&out.stdout).trim().to_string();
        // btrfs sources look like /dev/vda3[/root]
        let source = source.split('[').next().unwrap_or("").to_string();
        if !source.starts_with("/dev/") {
            continue;
        }
        if let Ok(out) = Command::new("lsblk")
            .args(["-npso", "PATH,TYPE", &source])
            .output()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let mut it = line.split_whitespace();
                if let (Some(path), Some("disk")) = (it.next(), it.next()) {
                    busy.insert(path.to_string());
                }
            }
        }
    }
    busy
}

pub fn sequence(disk: &str) -> Option<u64> {
    let name = std::path::Path::new(disk).file_name()?.to_str()?;
    std::fs::read_to_string(format!("/sys/class/block/{name}/diskseq"))
        .ok()?
        .trim()
        .parse()
        .ok()
}
fn blank_layout(s: &str) -> bool {
    let Ok(data) = serde_json::from_str::<serde_json::Value>(s) else {
        return false;
    };
    let Some(devs) = data["blockdevices"].as_array() else {
        return false;
    };
    devs.len() == 1
        && devs[0]["type"] == "disk"
        && devs[0]["children"].is_null()
        && devs[0]["mountpoint"].is_null()
        && devs[0]["fstype"].is_null()
        && devs[0]["pttype"].is_null()
}
pub fn check_blank(disk: &str, expected: Option<u64>) -> Result<(), String> {
    let probe = |prog: &str, args: &[&str]| -> Result<String, String> {
        let o = Command::new(prog)
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!("Could not verify the disk with {prog}."));
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    };
    if expected.is_none()
        || sequence(disk) != expected
        || !blank_layout(&probe(
            "lsblk",
            &["--json", "-o", "TYPE,FSTYPE,PTTYPE,MOUNTPOINT,NAME", disk],
        )?)
        || !probe(
            "wipefs",
            &["--no-act", "--noheadings", "--output", "TYPE", disk],
        )?
        .trim()
        .is_empty()
    {
        return Err(
            "Choose a separate blank disk with no partition table, filesystems or mounts.".into(),
        );
    }
    Ok(())
}
#[test]
fn refuses_existing_systems() {
    for disk in [
        r#"{"type":"disk","pttype":"gpt"}"#,
        r#"{"type":"disk","fstype":"ext4"}"#,
        r#"{"type":"disk","children":[{"type":"part"}]}"#,
        r#"{"type":"disk","mountpoint":"/"}"#,
    ] {
        assert!(!blank_layout(&format!(r#"{{"blockdevices":[{disk}]}}"#)));
    }
    assert!(blank_layout(
        r#"{"blockdevices":[{"type":"disk","fstype":null,"mountpoint":null,"pttype":null}]}"#
    ))
}
