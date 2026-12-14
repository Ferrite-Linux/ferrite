//! Removable drives (USB sticks, SD cards): listed with lsblk, mounted and
//! ejected through udisks (which needs no root for removable media).

use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// The partition, e.g. /dev/sdb1.
    pub device: String,
    pub label: String,
    pub mount: Option<PathBuf>,
}

pub fn list() -> Vec<Drive> {
    let Ok(out) = Command::new("lsblk")
        .args([
            "-J",
            "-o",
            "PATH,LABEL,SIZE,RM,HOTPLUG,MOUNTPOINT,TYPE,FSTYPE,MODEL",
        ])
        .output()
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };
    let mut drives = Vec::new();
    fn walk(dev: &serde_json::Value, removable: bool, model: &str, out: &mut Vec<Drive>) {
        let rm = removable
            || dev["rm"].as_bool() == Some(true)
            || dev["hotplug"].as_bool() == Some(true);
        let model = dev["model"].as_str().unwrap_or(model).trim().to_string();
        let has_fs = dev["fstype"]
            .as_str()
            .is_some_and(|f| !f.is_empty() && f != "swap");
        if rm && has_fs {
            let size = dev["size"].as_str().unwrap_or("");
            let label = dev["label"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if model.is_empty() {
                        format!("{size} drive")
                    } else {
                        format!("{model} {size}")
                    }
                });
            out.push(Drive {
                device: dev["path"].as_str().unwrap_or("").to_string(),
                label,
                mount: dev["mountpoint"].as_str().map(PathBuf::from),
            });
        }
        if let Some(children) = dev["children"].as_array() {
            for c in children {
                walk(c, rm, &model, out);
            }
        }
    }
    for dev in v["blockdevices"].as_array().into_iter().flatten() {
        walk(dev, false, "", &mut drives);
    }
    drives
}

/// Mount a drive; returns where.
pub fn mount(device: &str) -> Result<PathBuf, String> {
    let out = Command::new("udisksctl")
        .args(["mount", "--no-user-interaction", "-b", device])
        .output()
        .map_err(|e| format!("Couldn't run udisksctl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    if out.status.success()
        && let Some(at) = text.split(" at ").nth(1)
    {
        return Ok(PathBuf::from(at.trim().trim_end_matches('.')));
    }
    Err(format!(
        "Couldn't open the drive: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

/// Unmount and power off, so the drive can be pulled out.
pub fn eject(d: &Drive) -> Result<(), String> {
    let out = Command::new("udisksctl")
        .args(["unmount", "--no-user-interaction", "-b", &d.device])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(if err.contains("busy") {
            "The drive is in use: close the files on it first".into()
        } else {
            format!("Couldn't eject: {}", err.trim())
        });
    }
    // The whole disk (sdb for sdb1).
    let disk: String = d
        .device
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches('p')
        .to_string();
    let _ = Command::new("udisksctl")
        .args(["power-off", "--no-user-interaction", "-b", &disk])
        .output();
    Ok(())
}
