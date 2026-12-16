//! Preview only. A dedicated blank disk gets its own GPT, ESP and /boot.
//! No passwords are written to files, arguments, or the install log.
use super::install::{Plan, Progress, cmd_of, run_logged, write_config};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::Sender,
};

pub fn available() -> bool {
    fs::read_to_string("/proc/cmdline").is_ok_and(|s| {
        s.split_ascii_whitespace()
            .any(|w| w == "ferrite.test_luks=1")
    })
}
pub fn valid_key(s: &str) -> bool {
    s.len() >= 12 && s.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
}
const TABLE: &str =
    "label: gpt\nsize=600MiB,type=U\nsize=2GiB,type=L\ntype=CA7D7CCB-63ED-4C53-861C-1742536059CC\n";
fn input(prog: &str, args: &[&str], data: &[u8]) -> Result<(), String> {
    let mut child = cmd_of(prog, args)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let sent = child.stdin.take().unwrap().write_all(data);
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() && sent.is_ok() {
        Ok(())
    } else {
        Err(format!("{prog} failed ({status})"))
    }
}
fn partition(disk: &str, num: u8) -> String {
    let separator = if disk.ends_with(|c: char| c.is_ascii_digit()) {
        "p"
    } else {
        ""
    };
    format!("{disk}{separator}{num}")
}
fn cleanup(cmd: &str, arg: &str) -> Result<(), String> {
    if Command::new(cmd)
        .arg(arg)
        .status()
        .is_ok_and(|s| s.success())
    {
        Ok(())
    } else {
        Err(format!("Could not release {arg}"))
    }
}
pub fn install(p: &Plan, tx: &Sender<Progress>) -> Result<(), String> {
    if !available()
        || !p.blank
        || !valid_key(&p.password)
        || !Path::new("/sys/firmware/efi").exists()
    {
        return Err(
            "Encrypted installation needs the test boot option, UEFI and an empty drive.".into(),
        );
    }
    let log = |line| {
        let _ = tx.send(Progress::Log(line));
    };
    let run = |cmd, args: &[&str]| run_logged(cmd_of(cmd, args), &log);
    let root = "/run/ferrite-installer/encrypted";
    let boot = "/run/ferrite-installer/encrypted/boot";
    let esp = "/run/ferrite-installer/encrypted/boot/efi";
    let mapper = "ferrite-install-root";
    let dev = "/dev/mapper/ferrite-install-root";
    if Path::new(dev).exists() || Path::new(root).exists() {
        return Err("Reboot the live system before retrying.".into());
    }
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let disk = p.disk.as_str();
    let parts = [partition(disk, 1), partition(disk, 2), partition(disk, 3)];
    let _ = tx.send(Progress::Step(1));
    super::disks::check_blank(disk, p.sequence)?;
    input(
        "sfdisk",
        &["--lock=yes", "--wipe", "never", disk],
        TABLE.as_bytes(),
    )?;
    run("udevadm", &["settle"])?;
    for part in &parts {
        let out = Command::new("lsblk")
            .args(["-dnpo", "PKNAME", part])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success()
            || String::from_utf8_lossy(&out.stdout).trim() != disk
            || super::disks::sequence(disk) != p.sequence
        {
            return Err("Unexpected partition layout.".into());
        }
    }
    run("mkfs.fat", &["-F", "32", &parts[0]])?;
    run("mkfs.ext4", &["-q", &parts[1]])?;
    let enc = &parts[2];
    input(
        "cryptsetup",
        &[
            "luksFormat",
            "--type",
            "luks2",
            "--batch-mode",
            "--key-file",
            "-",
            enc,
        ],
        p.password.as_bytes(),
    )?;
    let uuid = Command::new("cryptsetup")
        .args(["luksUUID", enc])
        .output()
        .map_err(|e| e.to_string())?;
    let uuid = String::from_utf8_lossy(&uuid.stdout);
    let uuid = uuid.trim();
    if uuid.len() != 36 || !uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err("Invalid encrypted volume UUID".into());
    }
    input(
        "cryptsetup",
        &["open", "--key-file", "-", enc, mapper],
        p.password.as_bytes(),
    )?;
    let mut mounts = vec![];
    let result = (|| {
        run("mkfs.ext4", &["-q", dev])?;
        for (src, dst) in [(dev, root), (&parts[1], boot), (&parts[0], esp)] {
            fs::create_dir_all(dst).map_err(|e| e.to_string())?;
            run("mount", &[src, dst])?;
            mounts.push(dst);
        }
        run(
            "bootc",
            &[
                "install",
                "to-filesystem",
                "--skip-finalize",
                "--skip-fetch-check",
                "--source-imgref",
                &p.source_image,
                "--target-imgref",
                &p.target_image,
                "--karg",
                &format!("rd.luks.uuid=luks-{uuid}"),
                root,
            ],
        )?;
        let _ = tx.send(Progress::Step(2));
        write_config(p, Path::new(root))?;
        let _ = tx.send(Progress::Step(3));
        run("sync", &[])
    })();
    let mut released = Ok(());
    for mount in mounts.iter().rev() {
        if let Err(e) = cleanup("umount", mount) {
            released = Err(e)
        }
    }
    let closed = run("cryptsetup", &["close", mapper]);
    result.and(released).and(closed)
}

#[test]
fn encrypted_targets() {
    assert_eq!(partition("/dev/nvme0n1", 3), "/dev/nvme0n1p3");
    assert_eq!(partition("/dev/vda", 1), "/dev/vda1");
    assert!(!valid_key("short"));
    assert!(!valid_key("very-long-key\n"));
    assert!(valid_key("a longer test password"));
}
