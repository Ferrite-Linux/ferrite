//! What's on a disk already, and where Ferrite could go without touching it.

use std::path::Path;
use std::process::Command;

use serde::Deserialize;

/// Partitions start and end on whole mebibytes.
pub const MIB: u64 = 1024 * 1024;
const GB: u64 = 1_000_000_000;
/// The least Ferrite gets beside another system: the system, an update next
/// to it, and some room for files.
pub const MIN_ROOM: u64 = 20 * GB;
/// What the other system keeps free when its partition is made smaller.
const KEEP_FREE: u64 = 8 * GB;

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub node: String,
    /// In bytes.
    pub start: u64,
    pub size: u64,
    pub kind: String,
    pub fstype: String,
    pub label: String,
}

impl Part {
    fn end(&self) -> u64 {
        self.start + self.size
    }

    pub fn is_esp(&self) -> bool {
        self.kind
            .eq_ignore_ascii_case("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")
            || self.kind == "ef"
    }

    fn is_extended(&self) -> bool {
        matches!(self.kind.as_str(), "5" | "f" | "85")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// Otherwise the old kind, with a master boot record.
    pub gpt: bool,
    pub sector: u64,
    pub first: u64,
    pub last: u64,
    pub parts: Vec<Part>,
}

/// Unused space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: u64,
    pub size: u64,
}

/// A partition that can be made smaller.
#[derive(Clone, Debug, PartialEq)]
pub struct Shrink {
    pub part: Part,
    /// How much of it can go to Ferrite at most.
    pub room: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Erase,
    Free(Region),
    /// Take this much from the end of the partition.
    Shrink(Shrink, u64),
}

/// Everything the Disk page wants to know about a disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Nothing on it at all.
    pub blank: bool,
    /// The systems on it, by name.
    pub systems: Vec<String>,
    /// The largest unused space Ferrite fits in.
    pub free: Option<Region>,
    pub shrink: Option<Shrink>,
    /// Why Ferrite can't go beside what's there.
    pub reason: Option<String>,
}

#[derive(Deserialize)]
struct Sfdisk {
    partitiontable: RawTable,
}

#[derive(Deserialize)]
struct RawTable {
    label: String,
    sectorsize: Option<u64>,
    firstlba: Option<u64>,
    lastlba: Option<u64>,
    #[serde(default)]
    partitions: Vec<RawPart>,
}

#[derive(Deserialize)]
struct RawPart {
    node: String,
    start: u64,
    size: u64,
    #[serde(rename = "type")]
    kind: String,
}

fn parse_table(json: &str, disk_size: u64) -> Option<Table> {
    let raw: Sfdisk = serde_json::from_str(json).ok()?;
    let t = raw.partitiontable;
    let sector = t.sectorsize.unwrap_or(512);
    let gpt = t.label == "gpt";
    if !gpt && t.label != "dos" {
        return None;
    }
    let mut last = t
        .lastlba
        .map_or(disk_size, |l| (l + 1) * sector)
        .min(disk_size);
    if !gpt {
        // A master boot record can't count further than this.
        last = last.min((u32::MAX as u64) * sector);
    }
    Some(Table {
        gpt,
        sector,
        first: t.firstlba.map_or(MIB, |l| l * sector).max(MIB),
        last,
        parts: t
            .partitions
            .into_iter()
            .map(|p| Part {
                node: p.node,
                start: p.start * sector,
                size: p.size * sector,
                kind: p.kind,
                fstype: String::new(),
                label: String::new(),
            })
            .collect(),
    })
}

fn output(prog: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(prog).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn read_table(disk: &str, disk_size: u64) -> Option<Table> {
    let mut t = parse_table(&output("sfdisk", &["--json", disk])?, disk_size)?;
    for p in &mut t.parts {
        let get = |tag: &str| {
            output("blkid", &["-p", "-s", tag, "-o", "value", &p.node])
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        (p.fstype, p.label) = (get("TYPE"), get("LABEL"));
    }
    Some(t)
}

impl Table {
    /// Space between the partitions, in whole mebibytes.
    pub fn regions(&self) -> Vec<Region> {
        let mut taken: Vec<(u64, u64)> = self.parts.iter().map(|p| (p.start, p.end())).collect();
        taken.sort();
        taken.push((self.last, self.last));
        let mut at = self.first;
        let mut out = Vec::new();
        for (start, end) in taken {
            let from = at.next_multiple_of(MIB);
            let to = start / MIB * MIB;
            if to > from {
                out.push(Region {
                    start: from,
                    size: to - from,
                });
            }
            at = at.max(end);
        }
        out
    }

    /// Can `n` more partitions be made? With a master boot record there are
    /// four at most, or three and one that holds any number.
    fn has_slots(&self) -> Result<(), String> {
        if self.gpt {
            return Ok(());
        }
        if self.parts.iter().any(Part::is_extended) {
            return Err(
                "This disk's old partition table has an extended partition. Ferrite can't add to that."
                    .into(),
            );
        }
        if self.parts.len() >= 4 {
            return Err(
                "This disk's old partition table only has room for four partitions, and there are four already."
                    .into(),
            );
        }
        if self.parts.iter().any(|p| p.start < MIB) {
            return Err(
                "There's no room for the boot loader before this disk's first partition.".into(),
            );
        }
        Ok(())
    }
}

/// A name for what's in `p`, if it's a system someone starts.
fn system_in(p: &Part) -> Option<String> {
    match p.fstype.as_str() {
        "ntfs" => {
            let l = p.label.to_lowercase();
            // Windows' helper partitions are small or say what they are.
            (p.size > 15 * GB && !l.contains("recovery") && !l.contains("reserved"))
                .then(|| "Windows".to_string())
        }
        "BitLocker" => Some("Windows (encrypted with BitLocker)".into()),
        "crypto_LUKS" => Some("An encrypted Linux system".into()),
        "apfs" => Some("macOS".into()),
        "ext4" | "btrfs" | "xfs" => looking_into(p, |dir| {
            ["", "root", "@", "@rootfs"]
                .iter()
                .find_map(|sub| {
                    let text = std::fs::read_to_string(dir.join(sub).join("etc/os-release"))
                        .or_else(|_| {
                            std::fs::read_to_string(dir.join(sub).join("usr/lib/os-release"))
                        })
                        .ok()?;
                    os_name(&text)
                })
                .or_else(|| dir.join("ostree/deploy").is_dir().then(|| "Linux".into()))
        }),
        _ => None,
    }
}

pub fn os_name(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME=").or(l.strip_prefix("NAME=")))
        .map(|v| v.trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

/// Mount `p` without writing a single byte to it, look, and let go.
pub fn looking_into<T>(p: &Part, look: impl FnOnce(&Path) -> Option<T>) -> Option<T> {
    let dir = Path::new("/run/ferrite-installer/look");
    std::fs::create_dir_all(dir).ok()?;
    let opts = match p.fstype.as_str() {
        "ext4" | "ext3" => "ro,noload",
        "btrfs" => "ro,rescue=nologreplay",
        "xfs" => "ro,norecovery,nouuid",
        _ => "ro",
    };
    let ok = Command::new("mount")
        .args(["-o", opts, &p.node])
        .arg(dir)
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return None;
    }
    let r = look(dir);
    let _ = Command::new("umount").arg(dir).status();
    r
}

/// The first number in `text` after `after`.
fn number_after(text: &str, after: &str) -> Option<u64> {
    let rest = &text[text.find(after)? + after.len()..];
    let digits: String = rest
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// The size `p`'s files need at least.
fn smallest(p: &Part) -> Result<u64, String> {
    match p.fstype.as_str() {
        "ntfs" => {
            let out = Command::new("ntfsresize")
                .args(["--info", "--no-progress-bar", &p.node])
                .output()
                .map_err(|e| format!("ntfsresize: {e}"))?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            number_after(&text, "might resize at").ok_or_else(|| ntfs_problem(&text))
        }
        "ext4" => {
            let text =
                output("dumpe2fs", &["-h", &p.node]).ok_or("Couldn't read the partition.")?;
            let n = |k| number_after(&text, k).ok_or("Couldn't read the partition.");
            let (all, free, block) = (n("Block count:")?, n("Free blocks:")?, n("Block size:")?);
            // resize2fs wants some room for its own tables too.
            Ok((all - free) * block / 10 * 11)
        }
        "btrfs" => {
            let text = output("btrfs", &["filesystem", "show", "--raw", &p.node])
                .ok_or("Couldn't read the partition.")?;
            number_after(&text, " used ")
                .map(|b| b / 10 * 12)
                .ok_or_else(|| "Couldn't read the partition.".into())
        }
        "BitLocker" => Err("Windows is encrypted with BitLocker. Make free space in Windows first (Disk Management, “Shrink Volume”), then come back here.".into()),
        _ => Err("This kind of partition can't be made smaller.".into()),
    }
}

/// What to tell someone whose Windows partition can't be resized now.
pub fn ntfs_problem(text: &str) -> String {
    let t = text.to_lowercase();
    if t.contains("hibernat") || t.contains("unclean") || t.contains("fast restart") {
        "Windows wasn't shut down completely. Start Windows, hold Shift while you choose “Shut down”, then come back here.".into()
    } else if t.contains("chkdsk") || t.contains("inconsistent") || t.contains("scheduled") {
        "Windows wants to check its disk first. Start Windows, run “chkdsk /f”, shut it down completely, then come back here.".into()
    } else {
        "The Windows partition can't be made smaller.".into()
    }
}

pub fn uefi() -> bool {
    Path::new("/sys/firmware/efi").exists()
}

/// Look at a disk. Reads only.
pub fn look(disk: &str, disk_size: u64, blank: bool) -> Found {
    if blank {
        return Found {
            blank: true,
            ..Default::default()
        };
    }
    let Some(table) = read_table(disk, disk_size) else {
        return Found {
            reason: Some("This disk has no partitions Ferrite can go beside.".into()),
            ..Default::default()
        };
    };
    let mut systems: Vec<String> = table.parts.iter().filter_map(system_in).collect();
    systems.dedup();
    let mut found = Found {
        systems,
        ..Default::default()
    };
    if let Err(e) = fits_firmware(&table, uefi()).and_then(|()| table.has_slots()) {
        found.reason = Some(e);
        return found;
    }
    found.free = table
        .regions()
        .into_iter()
        .max_by_key(|r| r.size)
        .filter(|r| r.size >= MIN_ROOM);
    // The partition that has the most to give.
    let mut why = None;
    for p in &table.parts {
        if p.size < MIN_ROOM {
            continue;
        }
        match smallest(p) {
            Ok(min) => {
                let room = p.size.saturating_sub(min + KEEP_FREE) / MIB * MIB;
                if room >= MIN_ROOM && found.shrink.as_ref().is_none_or(|s| s.room < room) {
                    found.shrink = Some(Shrink {
                        part: p.clone(),
                        room,
                    });
                } else if room < MIN_ROOM {
                    why.get_or_insert_with(|| {
                        format!(
                            "There isn't enough unused space: Ferrite needs {} GB.",
                            MIN_ROOM / GB
                        )
                    });
                }
            }
            Err(e) => why = Some(e),
        }
    }
    if found.free.is_none() && found.shrink.is_none() {
        found.reason = Some(why.unwrap_or_else(|| {
            format!(
                "There isn't enough unused space: Ferrite needs {} GB.",
                MIN_ROOM / GB
            )
        }));
    }
    found
}

/// Both systems have to start the same way, or neither can offer the other.
fn fits_firmware(t: &Table, uefi: bool) -> Result<(), String> {
    let esp = t.parts.iter().any(Part::is_esp);
    if uefi && !esp && !t.parts.is_empty() {
        Err("The system on this disk starts in legacy BIOS mode. Start this installer in legacy mode too to keep both.".into())
    } else if !uefi && esp {
        Err("The system on this disk starts with UEFI. Start this installer in UEFI mode too to keep both.".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = r#"{"partitiontable":{"label":"gpt","id":"X","device":"/dev/sda","unit":"sectors",
        "firstlba":34,"lastlba":209715166,"sectorsize":512,"partitions":[
        {"node":"/dev/sda1","start":2048,"size":204800,"type":"C12A7328-F81F-11D2-BA4B-00A0C93EC93B"},
        {"node":"/dev/sda2","start":206848,"size":32768,"type":"E3C9E316-0B5C-4DB8-817D-F92DF00215AE"},
        {"node":"/dev/sda3","start":239616,"size":104857600,"type":"EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"}]}}"#;

    #[test]
    fn finds_the_space_behind_windows() {
        let t = parse_table(WINDOWS, 100 << 30).unwrap();
        let r = t.regions();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].start, (239616 + 104857600) * 512);
        assert_eq!(r[0].start % MIB, 0);
        assert!(r[0].start + r[0].size <= (209715166 + 1) * 512);
        assert!(t.has_slots().is_ok());
        assert!(fits_firmware(&t, true).is_ok());
        assert!(fits_firmware(&t, false).is_err());
    }

    #[test]
    fn old_tables_have_four_places() {
        let part = |n: u64, kind: &str| {
            format!(
                r#"{{"node":"/dev/sda{n}","start":{},"size":2048000,"type":"{kind}"}}"#,
                2048 + n * 2048000
            )
        };
        let table = |kinds: &[&str]| {
            let parts: Vec<String> = kinds
                .iter()
                .enumerate()
                .map(|(i, k)| part(i as u64, k))
                .collect();
            let json = format!(
                r#"{{"partitiontable":{{"label":"dos","sectorsize":512,"partitions":[{}]}}}}"#,
                parts.join(",")
            );
            parse_table(&json, 100 << 30).unwrap()
        };
        assert!(table(&["7", "7", "27"]).has_slots().is_ok());
        assert!(table(&["7", "7", "7", "27"]).has_slots().is_err());
        assert!(table(&["7", "5"]).has_slots().is_err());
        assert!(fits_firmware(&table(&["7"]), false).is_ok());
        assert!(fits_firmware(&table(&["7"]), true).is_err());
    }

    #[test]
    fn reads_what_the_tools_say() {
        let text = "Device name        : /dev/sda3\nYou might resize at 23456789012 bytes or 23457 MB (freeing 30000 MB).";
        assert_eq!(number_after(text, "might resize at"), Some(23456789012));
        let text = "Label: none  uuid: 12-34\n\tTotal devices 1 FS bytes used 7200000000\n";
        assert_eq!(number_after(text, " used "), Some(7200000000));
        assert!(
            ntfs_problem("The NTFS partition is in an unsafe state... hibernated")
                .contains("Shift")
        );
        assert_eq!(
            os_name("NAME=\"Fedora Linux\"\n").as_deref(),
            Some("Fedora Linux")
        );
    }
}
