//! What udisks2 knows about drives, read from its object tree, and the
//! changes Disks asks it to make.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const DEST: &str = "org.freedesktop.UDisks2";
type Props = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

fn get<T: TryFrom<OwnedValue>>(p: &Props, key: &str) -> Option<T> {
    p.get(key)?.try_clone().ok()?.try_into().ok()
}

fn bytes_str(b: Vec<u8>) -> String {
    String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or(&[])).to_string()
}

#[derive(Clone, Debug, Default)]
pub struct Health {
    pub supported: bool,
    pub failing: bool,
    /// Kelvin, 0 when unknown.
    pub temperature: f64,
    pub power_on_hours: u64,
    pub bad_sectors: i64,
    pub selftest: String,
    pub selftest_percent_left: i32,
    pub nvme: bool,
}

#[derive(Clone, Debug)]
pub struct Volume {
    pub block: String,
    pub device: String,
    pub size: u64,
    /// ext4, vfat, crypto_LUKS, swap…, empty when there's nothing on it.
    pub fs: String,
    pub label: String,
    pub mounts: Vec<String>,
    pub can_mount: bool,
    pub partition: Option<Part>,
    pub system: bool,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub number: u32,
    pub offset: u64,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub path: String,
    pub model: String,
    pub vendor: String,
    pub serial: String,
    pub size: u64,
    pub removable: bool,
    pub ejectable: bool,
    pub can_power_off: bool,
    pub media: bool,
    pub rotational: bool,
    pub connection: String,
    /// The whole-disk block.
    pub block: Option<String>,
    pub device: String,
    pub table: Option<String>,
    pub volumes: Vec<Volume>,
    pub health: Health,
    /// Holds a mount the running system needs.
    pub system: bool,
}

impl Drive {
    pub fn title(&self) -> String {
        let m = format!("{} {}", self.vendor.trim(), self.model.trim())
            .trim()
            .to_string();
        if m.is_empty() { self.device.clone() } else { m }
    }

    /// Unpartitioned gaps of at least 1 MiB: (offset, size).
    pub fn free_space(&self) -> Vec<(u64, u64)> {
        if self.table.is_none() {
            return Vec::new();
        }
        const MIB: u64 = 1 << 20;
        let mut parts: Vec<(u64, u64)> = self
            .volumes
            .iter()
            .filter_map(|v| v.partition.as_ref().map(|p| (p.offset, v.size)))
            .collect();
        parts.sort();
        let mut out = Vec::new();
        let mut at = MIB;
        // GPT keeps a backup table at the end.
        let end = self.size.saturating_sub(MIB);
        for (o, s) in parts {
            if o > at + MIB {
                out.push((at, o - at));
            }
            at = at.max(o + s);
        }
        if end > at + MIB {
            out.push((at, end - at));
        }
        out
    }
}

const SYSTEM_MOUNTS: &[&str] = &[
    "/",
    "/sysroot",
    "/boot",
    "/boot/efi",
    "/var",
    "/etc",
    "/usr",
    "/home",
];

pub fn list() -> Result<Vec<Drive>, String> {
    let conn = Connection::system().map_err(|e| format!("Can't reach the system bus: {e}"))?;
    let reply = conn
        .call_method(
            Some(DEST),
            "/org/freedesktop/UDisks2",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .map_err(|e| format!("The disk service isn't running ({e})"))?;
    let objects: Objects = reply.body().deserialize().map_err(|e| e.to_string())?;
    let mut drives: Vec<Drive> = Vec::new();
    for (path, ifaces) in &objects {
        let Some(d) = ifaces.get("org.freedesktop.UDisks2.Drive") else {
            continue;
        };
        let mut health = Health::default();
        if let Some(a) = ifaces.get("org.freedesktop.UDisks2.Drive.Ata") {
            health.supported = get::<bool>(a, "SmartSupported").unwrap_or(false)
                && get::<bool>(a, "SmartEnabled").unwrap_or(false);
            health.failing = get(a, "SmartFailing").unwrap_or(false);
            health.temperature = get(a, "SmartTemperature").unwrap_or(0.0);
            health.power_on_hours = get::<u64>(a, "SmartPowerOnSeconds").unwrap_or(0) / 3600;
            health.bad_sectors = get(a, "SmartNumBadSectors").unwrap_or(0);
            health.selftest = get(a, "SmartSelftestStatus").unwrap_or_default();
            health.selftest_percent_left = get(a, "SmartSelftestPercentRemaining").unwrap_or(-1);
        }
        if let Some(n) = ifaces.get("org.freedesktop.UDisks2.NVMe.Controller") {
            health.nvme = true;
            health.supported = get::<u64>(n, "SmartUpdated").unwrap_or(0) > 0;
            health.failing = get::<u8>(n, "SmartCriticalWarning")
                .map(|w| w != 0)
                .unwrap_or(false)
                || get::<Vec<String>>(n, "SmartCriticalWarning").is_some_and(|w| !w.is_empty());
            health.temperature = get::<u16>(n, "SmartTemperature")
                .map(f64::from)
                .unwrap_or(0.0);
            health.power_on_hours = get(n, "SmartPowerOnHours").unwrap_or(0);
            health.selftest = get(n, "SmartSelftestStatus").unwrap_or_default();
            health.selftest_percent_left = get(n, "SmartSelftestPercentRemaining").unwrap_or(-1);
        }
        drives.push(Drive {
            path: path.to_string(),
            model: get(d, "Model").unwrap_or_default(),
            vendor: get(d, "Vendor").unwrap_or_default(),
            serial: get(d, "Serial").unwrap_or_default(),
            size: get(d, "Size").unwrap_or(0),
            removable: get(d, "Removable").unwrap_or(false),
            ejectable: get(d, "Ejectable").unwrap_or(false),
            can_power_off: get(d, "CanPowerOff").unwrap_or(false),
            media: get(d, "MediaAvailable").unwrap_or(true),
            rotational: get::<i32>(d, "RotationRate").is_some_and(|r| r != 0),
            connection: get(d, "ConnectionBus").unwrap_or_default(),
            block: None,
            device: String::new(),
            table: None,
            volumes: Vec::new(),
            health,
            system: false,
        });
    }
    for (path, ifaces) in &objects {
        let Some(b) = ifaces.get("org.freedesktop.UDisks2.Block") else {
            continue;
        };
        let drive: OwnedObjectPath = match get(b, "Drive") {
            Some(d) => d,
            None => continue,
        };
        let Some(dr) = drives.iter_mut().find(|d| d.path == drive.as_str()) else {
            continue;
        };
        let device = get::<Vec<u8>>(b, "PreferredDevice")
            .or_else(|| get(b, "Device"))
            .map(bytes_str)
            .unwrap_or_default();
        if get::<String>(b, "CryptoBackingDevice").is_some_and(|c| c != "/") {
            continue;
        }
        let mounts: Vec<String> = ifaces
            .get("org.freedesktop.UDisks2.Filesystem")
            .and_then(|f| get::<Vec<Vec<u8>>>(f, "MountPoints"))
            .unwrap_or_default()
            .into_iter()
            .map(bytes_str)
            .collect();
        let system = mounts.iter().any(|m| SYSTEM_MOUNTS.contains(&m.as_str()));
        if let Some(pt) = ifaces.get("org.freedesktop.UDisks2.PartitionTable") {
            dr.block = Some(path.to_string());
            dr.device = device;
            dr.table = get(pt, "Type");
            continue;
        }
        if let Some(p) = ifaces.get("org.freedesktop.UDisks2.Partition") {
            if get::<bool>(p, "IsContainer").unwrap_or(false) {
                continue;
            }
            dr.system |= system;
            dr.volumes.push(Volume {
                block: path.to_string(),
                device,
                size: get(b, "Size").unwrap_or(0),
                fs: get(b, "IdType").unwrap_or_default(),
                label: get(b, "IdLabel").unwrap_or_default(),
                can_mount: ifaces.contains_key("org.freedesktop.UDisks2.Filesystem"),
                mounts,
                partition: Some(Part {
                    number: get(p, "Number").unwrap_or(0),
                    offset: get(p, "Offset").unwrap_or(0),
                    name: get(p, "Name").unwrap_or_default(),
                }),
                system,
            });
        } else {
            // A whole disk with no table: one volume (or nothing).
            dr.block = Some(path.to_string());
            dr.device = device.clone();
            dr.system |= system;
            let fs: String = get(b, "IdType").unwrap_or_default();
            if !fs.is_empty() {
                dr.volumes.push(Volume {
                    block: path.to_string(),
                    device,
                    size: get(b, "Size").unwrap_or(0),
                    fs,
                    label: get(b, "IdLabel").unwrap_or_default(),
                    can_mount: ifaces.contains_key("org.freedesktop.UDisks2.Filesystem"),
                    mounts,
                    partition: None,
                    system,
                });
            }
        }
    }
    for d in &mut drives {
        d.volumes
            .sort_by_key(|v| v.partition.as_ref().map(|p| p.offset).unwrap_or(0));
    }
    // Drives without a block (an empty card reader) aren't useful.
    drives.retain(|d| d.block.is_some());
    drives.sort_by(|a, b| a.removable.cmp(&b.removable).then(a.device.cmp(&b.device)));
    Ok(drives)
}

fn call(
    path: &str,
    iface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> Result<zbus::Message, String> {
    let conn = Connection::system().map_err(|e| e.to_string())?;
    conn.call_method(Some(DEST), path, Some(iface), method, body)
        .map_err(|e| {
            let s = e.to_string();
            if s.contains("NotAuthorized") {
                "You're not allowed to change this disk.".to_string()
            } else if s.contains("DeviceBusy") || s.contains("target is busy") {
                "Something is still using it. Close the files on it and try again.".to_string()
            } else {
                s.rsplit_once(": ").map(|(_, m)| m.to_string()).unwrap_or(s)
            }
        })
}

fn opts<'a>(pairs: &[(&'a str, Value<'a>)]) -> HashMap<&'a str, Value<'a>> {
    pairs
        .iter()
        .map(|(k, v)| (*k, v.try_clone().expect("plain value")))
        .collect()
}

pub fn mount(block: &str) -> Result<String, String> {
    let r = call(
        block,
        "org.freedesktop.UDisks2.Filesystem",
        "Mount",
        &(opts(&[]),),
    )?;
    r.body().deserialize::<String>().map_err(|e| e.to_string())
}

pub fn unmount(block: &str) -> Result<(), String> {
    call(
        block,
        "org.freedesktop.UDisks2.Filesystem",
        "Unmount",
        &(opts(&[]),),
    )
    .map(|_| ())
}

pub fn set_label(block: &str, label: &str) -> Result<(), String> {
    call(
        block,
        "org.freedesktop.UDisks2.Filesystem",
        "SetLabel",
        &(label, opts(&[])),
    )
    .map(|_| ())
}

/// Erase a partition (or whole unpartitioned disk) and make a new filesystem.
pub fn format(block: &str, fs: &str, label: &str) -> Result<(), String> {
    let mut o = vec![
        ("update-partition-type", Value::from(true)),
        ("tear-down", Value::from(true)),
    ];
    if !label.is_empty() {
        o.push(("label", Value::from(label)));
    }
    call(
        block,
        "org.freedesktop.UDisks2.Block",
        "Format",
        &(fs, opts(&o)),
    )
    .map(|_| ())
}

/// Wipe the whole disk, give it a new GPT table and one partition over it all.
pub fn format_disk(block: &str, fs: &str, label: &str) -> Result<(), String> {
    call(
        block,
        "org.freedesktop.UDisks2.Block",
        "Format",
        &("gpt", opts(&[("erase", Value::from("zero-quick"))])),
    )?;
    if fs.is_empty() {
        return Ok(());
    }
    create_partition(block, 0, 0, fs, label)
}

/// A new partition at `offset` of `size` bytes (0 for "all the space"), formatted.
pub fn create_partition(
    table_block: &str,
    offset: u64,
    size: u64,
    fs: &str,
    label: &str,
) -> Result<(), String> {
    let mut fo = vec![];
    if !label.is_empty() {
        fo.push(("label", Value::from(label)));
    }
    call(
        table_block,
        "org.freedesktop.UDisks2.PartitionTable",
        "CreatePartitionAndFormat",
        &(offset, size, "", label, opts(&[]), fs, opts(&fo)),
    )
    .map(|_| ())
}

pub fn delete_partition(block: &str) -> Result<(), String> {
    call(
        block,
        "org.freedesktop.UDisks2.Partition",
        "Delete",
        &(opts(&[("tear-down", Value::from(true))]),),
    )
    .map(|_| ())
}

pub fn eject(drive: &str, power_off: bool) -> Result<(), String> {
    if power_off {
        call(
            drive,
            "org.freedesktop.UDisks2.Drive",
            "PowerOff",
            &(opts(&[]),),
        )
        .map(|_| ())
    } else {
        call(
            drive,
            "org.freedesktop.UDisks2.Drive",
            "Eject",
            &(opts(&[]),),
        )
        .map(|_| ())
    }
}

pub fn start_selftest(drive: &str, nvme: bool) -> Result<(), String> {
    if nvme {
        call(
            drive,
            "org.freedesktop.UDisks2.NVMe.Controller",
            "SmartSelftestStart",
            &("short", opts(&[])),
        )
        .map(|_| ())
    } else {
        call(
            drive,
            "org.freedesktop.UDisks2.Drive.Ata",
            "SmartSelftestStart",
            &("short", opts(&[])),
        )
        .map(|_| ())
    }
}
