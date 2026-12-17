//! Getting the disk ready: partitions, encryption, filesystems, mounts. Only
//! ever writes to the disk that was picked, and beside another system only to
//! the space that was agreed on.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::disks;
use crate::install::{Plan, cmd_of, run_logged};
use crate::layout::{self, MIB, Part, Place, Table};

const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const BIOS_BOOT: &str = "21686148-6449-6E6F-744E-656564454649";
const LINUX: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
const LUKS: &str = "CA7D7CCB-63ED-4C53-861C-1742536059CC";

const ESP_SIZE: u64 = 600 * MIB;
const BOOT_SIZE: u64 = 2048 * MIB;

pub const ROOT: &str = "/run/ferrite-installer/target";
const MAPPER: &str = "ferrite-root";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Esp,
    BiosBoot,
    Boot,
    Root,
}

/// A disk that's ready for the system to be written to.
pub struct Target {
    pub disk: String,
    pub esp: Option<String>,
    boot: String,
    /// The partition of the system, encrypted or not.
    system: String,
    /// What the system's filesystem is on.
    root: String,
    encrypted: bool,
    /// Beside another system.
    pub alongside: bool,
    pub recovery_key: Option<String>,
    pub kargs: Vec<String>,
    mounted: Vec<PathBuf>,
}

/// The partitions to make. An old disk table has no names for what's in them.
fn wanted(p: &Plan, gpt: bool, esp: bool) -> Vec<(Role, Option<u64>)> {
    let mut v = Vec::new();
    // Where GRUB goes on a disk with a modern table and an old BIOS. Beside
    // another system only if that's how this computer starts.
    if cfg!(target_arch = "x86_64") && gpt && (p.place == Place::Erase || !layout::uefi()) {
        v.push((Role::BiosBoot, Some(MIB)));
    }
    if esp {
        v.push((Role::Esp, Some(ESP_SIZE)));
    }
    v.push((Role::Boot, Some(BOOT_SIZE)));
    v.push((Role::Root, None));
    v
}

fn kind(role: Role, gpt: bool, encrypted: bool) -> &'static str {
    match (role, gpt) {
        (Role::Esp, true) => ESP,
        (Role::Esp, false) => "ef",
        (Role::BiosBoot, _) => BIOS_BOOT,
        (Role::Root, true) if encrypted => LUKS,
        (_, true) => LINUX,
        (_, false) => "83",
    }
}

/// sfdisk's input for the partitions, one after the other from `start`.
fn script(
    parts: &[(Role, Option<u64>)],
    gpt: bool,
    encrypted: bool,
    start: u64,
    size: u64,
    sector: u64,
) -> String {
    let mut at = start;
    let mut s = String::new();
    for (role, bytes) in parts {
        let n = bytes.unwrap_or(start + size - at);
        s += &format!(
            "start={}, size={}, type={}{}\n",
            at / sector,
            n / sector,
            kind(*role, gpt, encrypted),
            // Some old computers only start a disk with an active partition.
            if !gpt && *role == Role::Boot && start == MIB {
                ", bootable"
            } else {
                ""
            }
        );
        at += n;
    }
    s
}

/// Run `prog` with `data` on its standard input: never in its arguments,
/// which anyone can read.
fn input(prog: &str, args: &[&str], data: &[u8]) -> Result<(), String> {
    let mut child = cmd_of(prog, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{prog}: {e}"))?;
    let sent = child.stdin.take().unwrap().write_all(data);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() && sent.is_ok() {
        Ok(())
    } else {
        Err(format!(
            "{prog} failed ({}).\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Something only someone with this paper in hand knows: 8 groups of letters
/// that are in the same place on every keyboard layout.
fn new_recovery_key() -> Result<String, String> {
    use std::io::Read;
    const LETTERS: &[u8; 16] = b"cbdefghijklnrtuv";
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| e.to_string())?;
    let s: Vec<String> = bytes
        .chunks(2)
        .map(|c| {
            c.iter()
                .flat_map(|b| [LETTERS[(b >> 4) as usize], LETTERS[(b & 15) as usize]])
                .map(char::from)
                .collect()
        })
        .collect();
    Ok(s.join("-"))
}

/// A file that only exists in memory, for the moment it's needed.
struct Secret(PathBuf);

impl Secret {
    fn new(name: &str, data: &str) -> Result<Self, String> {
        let path = Path::new("/run/ferrite-installer").join(name);
        let _ = fs::remove_file(&path);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| e.to_string())?;
        let s = Self(path);
        f.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
        Ok(s)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap_or_default()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Is anything on the disk in use?
fn in_use(disk: &str) -> bool {
    Command::new("lsblk")
        .args(["-nro", "MOUNTPOINTS", disk])
        .output()
        .map_or(true, |o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| !l.trim().is_empty())
        })
}

impl Target {
    /// Partition the disk as planned. Nothing is written before every check
    /// has passed.
    pub fn prepare(p: &Plan, log: &impl Fn(String)) -> Result<Self, String> {
        let run = |cmd: &str, args: &[&str]| run_logged(cmd_of(cmd, args), log);
        fs::create_dir_all(ROOT).map_err(|e| e.to_string())?;
        Self::let_go();
        let disk = p.disk.as_str();
        let size = disks::list()?
            .iter()
            .find(|d| d.path == disk)
            .map(|d| d.size)
            .ok_or("The disk is no longer available. Start again.")?;
        if p.sequence.is_none() || disks::sequence(disk) != p.sequence {
            return Err("The disk changed. Start again.".into());
        }
        if in_use(disk) {
            return Err("Something on this disk is in use. Restart the installer.".into());
        }

        let before = layout::read_table(disk, size);
        let (gpt, start, room) = match &p.place {
            Place::Erase => {
                // An old BIOS is happiest with an old table, as long as that
                // can count to the end of the disk.
                let gpt = layout::uefi() || size > 2_000_000_000_000;
                (gpt, MIB, (size / MIB - 2) * MIB)
            }
            Place::Free(r) => {
                let t = before.as_ref().ok_or("The disk changed. Start again.")?;
                if !t.regions().contains(r) {
                    return Err("The disk changed. Start again.".into());
                }
                (t.gpt, r.start, r.size)
            }
            Place::Shrink(s, take) => {
                let t = before.as_ref().ok_or("The disk changed. Start again.")?;
                if !t.parts.contains(&s.part) || *take > s.room {
                    return Err("The disk changed. Start again.".into());
                }
                let left = (s.part.size - take) / MIB * MIB;
                Self::shrink(disk, &s.part, left, t.sector, log)?;
                let start = (s.part.start + left).next_multiple_of(MIB);
                let end = (s.part.start + s.part.size) / MIB * MIB;
                (t.gpt, start, end - start)
            }
        };
        // Its own, even beside another system, whose boot files stay untouched.
        let esp = p.place == Place::Erase || layout::uefi();
        let sector = before.as_ref().map_or(512, |t| t.sector);
        let parts = wanted(p, gpt, esp);
        let sector = if p.place == Place::Erase {
            fs::read_to_string(format!(
                "/sys/class/block/{}/queue/logical_block_size",
                disk.rsplit('/').next().unwrap_or("")
            ))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(sector)
        } else {
            sector
        };
        let text = script(&parts, gpt, p.passphrase.is_some(), start, room, sector);
        log(text.trim().to_string());
        if p.place == Place::Erase {
            let head = if gpt { "label: gpt\n" } else { "label: dos\n" };
            input(
                "sfdisk",
                &[
                    "--lock=yes",
                    "--wipe=always",
                    "--wipe-partitions=always",
                    disk,
                ],
                format!("{head}{text}").as_bytes(),
            )?;
        } else {
            input(
                "sfdisk",
                &["--lock=yes", "--append", "--wipe-partitions=always", disk],
                text.as_bytes(),
            )?;
        }
        run("udevadm", &["settle", "--timeout=20"])?;

        // Which ones are ours? Those that start where we put them.
        let after = layout::read_table(disk, size).ok_or("Couldn't read the new partitions.")?;
        if p.place != Place::Erase {
            untouched(before.as_ref(), &after, &p.place)?;
        }
        let mut at = start;
        let mut nodes = Vec::new();
        for (role, bytes) in &parts {
            let node = after
                .parts
                .iter()
                .find(|q| q.start == at)
                .map(|q| q.node.clone())
                .ok_or("The new partitions aren't where they should be.")?;
            nodes.push((*role, node));
            at += bytes.unwrap_or(0);
        }
        let node = |role| {
            nodes
                .iter()
                .find(|(r, _)| *r == role)
                .map(|(_, n)| n.clone())
        };
        let system = node(Role::Root).ok_or("No partition for the system.")?;
        let mut t = Self {
            disk: disk.into(),
            esp: node(Role::Esp),
            boot: node(Role::Boot).ok_or("No partition for starting up.")?,
            root: system.clone(),
            system,
            encrypted: p.passphrase.is_some(),
            alongside: p.place != Place::Erase,
            recovery_key: None,
            kargs: Vec::new(),
            mounted: Vec::new(),
        };
        if let Some(esp) = node(Role::Esp) {
            run("mkfs.fat", &["-F", "32", "-n", "EFI-SYSTEM", &esp])?;
        }
        if let Some(pass) = &p.passphrase {
            t.encrypt(pass, log)?;
        }
        Ok(t)
    }

    /// Make a partition `left` bytes big: first what's in it, then itself.
    fn shrink(
        disk: &str,
        part: &Part,
        left: u64,
        sector: u64,
        log: &impl Fn(String),
    ) -> Result<(), String> {
        let run = |cmd: &str, args: &[&str]| run_logged(cmd_of(cmd, args), log);
        let node = part.node.as_str();
        // A little less than the partition, so nothing hangs over its end.
        let inside = left - MIB;
        match part.fstype.as_str() {
            "ntfs" => {
                let size = inside.to_string();
                let args = ["--no-progress-bar", "--size", &size, node];
                let mut test = vec!["--no-action"];
                test.extend(args);
                // It checks first that this would work; only then for real.
                for a in [&test[..], &args[..]] {
                    input("ntfsresize", a, b"y\n").map_err(|e| {
                        log(e.clone());
                        layout::ntfs_problem(&e)
                    })?;
                }
            }
            "ext4" => {
                let check = Command::new("e2fsck")
                    .args(["-f", "-p", node])
                    .output()
                    .map_err(|e| e.to_string())?;
                // 1: it repaired something small.
                if !matches!(check.status.code(), Some(0 | 1)) {
                    return Err(format!(
                        "The other system's partition has errors, so it wasn't changed.\n{}",
                        String::from_utf8_lossy(&check.stdout).trim()
                    ));
                }
                run("resize2fs", &[node, &format!("{}K", inside / 1024)])?;
            }
            "btrfs" => {
                run("mount", &[node, ROOT])?;
                let r = run(
                    "btrfs",
                    &["filesystem", "resize", &inside.to_string(), ROOT],
                );
                run("umount", &[ROOT])?;
                r?;
            }
            _ => return Err("This kind of partition can't be made smaller.".into()),
        }
        let name = disk.rsplit('/').next().unwrap_or("");
        let number = fs::read_to_string(format!(
            "/sys/class/block/{name}/{}/partition",
            node.rsplit('/').next().unwrap_or("")
        ))
        .map_err(|e| e.to_string())?;
        input(
            "sfdisk",
            &["--lock=yes", "-N", number.trim(), disk],
            format!("size={}\n", left / sector).as_bytes(),
        )?;
        run("udevadm", &["settle", "--timeout=20"])
    }

    fn encrypt(&mut self, pass: &str, log: &impl Fn(String)) -> Result<(), String> {
        let dev = self.system.clone();
        input(
            "cryptsetup",
            &[
                "luksFormat",
                "--type",
                "luks2",
                "--batch-mode",
                "--key-file",
                "-",
                &dev,
            ],
            pass.as_bytes(),
        )?;
        let key = new_recovery_key()?;
        {
            let (old, new) = (Secret::new("k1", pass)?, Secret::new("k2", &key)?);
            run_logged(
                cmd_of(
                    "cryptsetup",
                    &[
                        "luksAddKey",
                        "--batch-mode",
                        "--key-file",
                        old.path(),
                        &dev,
                        new.path(),
                    ],
                ),
                log,
            )?;
        }
        let out = Command::new("cryptsetup")
            .args(["luksUUID", &dev])
            .output()
            .map_err(|e| e.to_string())?;
        let uuid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if uuid.len() != 36 || !uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err("Couldn't set up the encryption.".into());
        }
        input(
            "cryptsetup",
            &["open", "--allow-discards", "--key-file", "-", &dev, MAPPER],
            pass.as_bytes(),
        )?;
        self.root = format!("/dev/mapper/{MAPPER}");
        self.recovery_key = Some(key);
        self.kargs = vec![
            // The name is what the question for the password says.
            format!("rd.luks.name={uuid}=ferrite"),
            // SSDs need to hear about deleted files to stay fast.
            "rd.luks.options=discard".into(),
        ];
        Ok(())
    }

    /// Fresh filesystems on our own partitions, mounted at [`ROOT`].
    pub fn mount(&mut self, log: &impl Fn(String)) -> Result<(), String> {
        let run = |cmd: &str, args: &[&str]| run_logged(cmd_of(cmd, args), log);
        self.unmount();
        run("mkfs.btrfs", &["-q", "-f", "-L", "root", &self.root])?;
        run("mkfs.ext4", &["-q", "-F", "-L", "boot", &self.boot])?;
        let root = Path::new(ROOT);
        let mut mounts = vec![
            (self.root.clone(), root.to_path_buf()),
            (self.boot.clone(), root.join("boot")),
        ];
        if let Some(esp) = &self.esp {
            mounts.push((esp.clone(), root.join("boot/efi")));
        }
        for (dev, dir) in mounts {
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            run("mount", &[&dev, dir.to_str().unwrap_or_default()])?;
            self.mounted.push(dir);
        }
        Ok(())
    }

    fn unmount(&mut self) {
        for dir in std::mem::take(&mut self.mounted).iter().rev() {
            let _ = Command::new("umount").arg("-R").arg(dir).status();
        }
    }

    /// Anything an earlier attempt left open.
    fn let_go() {
        let _ = Command::new("umount")
            .args(["-R", "-q", ROOT])
            .stderr(Stdio::null())
            .status();
        if Path::new("/dev/mapper").join(MAPPER).exists() {
            let _ = Command::new("cryptsetup").args(["close", MAPPER]).status();
        }
    }

    pub fn finish(mut self, log: &impl Fn(String)) -> Result<Option<String>, String> {
        run_logged(cmd_of("sync", &[]), log)?;
        self.unmount();
        if self.encrypted {
            // Something like udev often still looks at it for a moment. All
            // is written by now, so staying open isn't a failure.
            let mut closed = false;
            for _ in 0..10 {
                closed = run_logged(cmd_of("cryptsetup", &["close", MAPPER]), &|_| ()).is_ok();
                if closed {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            if !closed {
                log("The encrypted disk stays open until the restart.".into());
            }
        }
        Ok(self.recovery_key.take())
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        self.unmount();
        Self::let_go();
    }
}

/// Every partition that was there still is, where it was. Only the one that
/// was made smaller may have a new end.
fn untouched(before: Option<&Table>, after: &Table, place: &Place) -> Result<(), String> {
    for old in before.iter().flat_map(|t| &t.parts) {
        let smaller = matches!(place, Place::Shrink(s, _) if s.part.node == old.node);
        let same = after.parts.iter().any(|n| {
            n.node == old.node
                && n.start == old.start
                && n.kind == old.kind
                && (n.size == old.size || smaller && n.size < old.size)
        });
        if !same {
            return Err(format!(
                "{} isn't as it was. Stopped before writing Ferrite.",
                old.node
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions_follow_each_other() {
        let parts = [
            (Role::Esp, Some(ESP_SIZE)),
            (Role::Boot, Some(BOOT_SIZE)),
            (Role::Root, None),
        ];
        let s = script(&parts, true, true, 100 * MIB, 30_000 * MIB, 512);
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(
            lines[0],
            format!("start={}, size={}, type={ESP}", 100 * 2048, 600 * 2048)
        );
        assert!(lines[1].starts_with(&format!("start={}", 700 * 2048)));
        assert_eq!(
            lines[2],
            format!(
                "start={}, size={}, type={LUKS}",
                2748 * 2048,
                (30_000 - 2648) * 2048
            )
        );
        // Old table on an empty disk: /boot is the active one.
        let s = script(&parts, false, false, MIB, 30_000 * MIB, 512);
        assert_eq!(s.matches("bootable").count(), 1);
        assert!(s.lines().nth(1).unwrap().ends_with("type=83, bootable"));
    }

    #[test]
    fn recovery_keys_are_long_and_typeable() {
        let k = new_recovery_key().unwrap();
        assert_eq!(k.len(), 8 * 4 + 7);
        assert!(k.chars().all(|c| c.is_ascii_lowercase() || c == '-'));
        assert_ne!(k, new_recovery_key().unwrap());
    }

    #[test]
    fn notices_changed_partitions() {
        let part = |n: u64, size| Part {
            node: format!("/dev/sda{n}"),
            start: n * 1000 * MIB,
            size,
            kind: LINUX.into(),
            fstype: "ext4".into(),
            label: String::new(),
        };
        let table = |parts| Table {
            gpt: true,
            sector: 512,
            first: MIB,
            last: 100_000 * MIB,
            parts,
        };
        let old = table(vec![part(1, 900 * MIB), part(2, 900 * MIB)]);
        let shrunk = table(vec![part(1, 900 * MIB), part(2, 400 * MIB)]);
        let place = Place::Shrink(
            layout::Shrink {
                part: part(2, 900 * MIB),
                room: 500 * MIB,
            },
            500 * MIB,
        );
        assert!(untouched(Some(&old), &shrunk, &place).is_ok());
        let free = Place::Free(layout::Region { start: 0, size: 0 });
        assert!(untouched(Some(&old), &shrunk, &free).is_err());
        let gone = table(vec![part(1, 900 * MIB)]);
        assert!(untouched(Some(&old), &gone, &place).is_err());
    }
}
