//! The install itself, run on a background thread.
//!
//! 1. `bootc install to-disk` writes the Ferrite image to the disk (run from
//!    the Ferrite image with podman, as bootc expects).
//! 2. We mount the new root and leave `/etc/ferrite/firstboot.json` and
//!    `/etc/hostname` in the new system's /etc. On first boot,
//!    `ferrite firstboot` creates the user from it, so files get the right
//!    SELinux labels and the password never touches disk unhashed.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde::Serialize;

pub const STEPS: [&str; 4] = [
    "Checking the installer",
    "Writing Ferrite to the disk",
    "Setting up your account",
    "Finishing up",
];

#[derive(Clone, Debug)]
pub struct Plan {
    pub disk: String,
    pub blank: bool,
    pub encrypted: bool,
    pub sequence: Option<u64>,
    /// An earlier attempt found this disk blank and wrote to it.
    pub retry: bool,
    /// Image to install, in this system's container storage.
    pub source_image: String,
    /// Image the installed system will update from.
    pub target_image: String,
    pub username: String,
    pub full_name: String,
    pub password: String,
    pub hostname: String,
    pub dry_run: bool,
}

#[derive(Debug)]
pub enum Progress {
    Step(usize),
    Log(String),
    Done,
    Failed(String),
}

#[derive(Serialize)]
struct FirstBoot<'a> {
    username: &'a str,
    full_name: &'a str,
    password_hash: String,
    groups: [&'a str; 1],
}

pub fn run(plan: Plan, tx: Sender<Progress>) {
    let result = if plan.dry_run {
        dry_run(&tx)
    } else {
        install(&plan, &tx)
    };
    let _ = tx.send(match result {
        Ok(()) => Progress::Done,
        Err(e) => Progress::Failed(e),
    });
}

fn dry_run(tx: &Sender<Progress>) -> Result<(), String> {
    for (i, step) in STEPS.iter().enumerate() {
        let _ = tx.send(Progress::Step(i));
        let _ = tx.send(Progress::Log(format!("(dry run) {step}")));
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}

fn install(plan: &Plan, tx: &Sender<Progress>) -> Result<(), String> {
    let log = |s: String| {
        let _ = tx.send(Progress::Log(s));
    };

    tx.send(Progress::Step(0)).ok();
    if plan.sequence.is_none()
        || super::disks::sequence(&plan.disk) != plan.sequence
        || !super::disks::list()?.iter().any(|d| d.path == plan.disk)
    {
        return Err("The disk changed or is no longer available. Start again.".into());
    }
    if plan.blank && !plan.retry {
        super::disks::check_blank(&plan.disk, plan.sequence)?;
    }
    if (plan.blank || plan.encrypted) && !plan.source_image.starts_with("oci:") {
        return Err("This option requires the live installer.".into());
    }
    let write_cmd = if let Some(dir) = plan.source_image.strip_prefix("oci:") {
        // Live ISO: the payload is an OCI layout on the install media. Run the
        // live system's own bootc on it directly; nothing is copied to RAM.
        if !Path::new(dir).join("index.json").exists() {
            return Err(format!(
                "The Ferrite image is missing from the install media ({dir})."
            ));
        }
        if plan.encrypted {
            return super::encrypted::install(plan, tx);
        }
        let mut c = Command::new("bootc");
        c.args(["install", "to-disk"]);
        if !plan.blank || plan.retry {
            c.arg("--wipe");
        }
        c.arg("--skip-fetch-check")
            .args(["--source-imgref", &plan.source_image])
            .args(["--target-imgref", &plan.target_image])
            .arg(&plan.disk);
        c
    } else {
        // Image in local container storage: bootc runs inside it, as documented.
        let status = Command::new("podman")
            .args(["image", "exists", &plan.source_image])
            .status()
            .map_err(|e| format!("podman: {e}"))?;
        if !status.success() {
            return Err(format!(
                "The Ferrite image {} is not on this installer.",
                plan.source_image
            ));
        }
        let mut c = Command::new("podman");
        c.args([
            "run",
            "--rm",
            "--privileged",
            "--pid=host",
            "--security-opt",
            "label=type:unconfined_t",
            "-v",
            "/dev:/dev",
            "-v",
            "/var/lib/containers:/var/lib/containers",
            &plan.source_image,
            "bootc",
            "install",
            "to-disk",
            "--wipe",
            "--skip-fetch-check",
            "--target-imgref",
            &plan.target_image,
            &plan.disk,
        ]);
        c
    };

    tx.send(Progress::Step(1)).ok();
    run_logged(write_cmd, &log)?;

    tx.send(Progress::Step(2)).ok();
    let mnt = PathBuf::from("/run/ferrite-installer/target");
    fs::create_dir_all(&mnt).map_err(|e| e.to_string())?;
    let root_part = find_partition(&plan.disk, "root")?;
    run_logged(cmd_of("mount", &[&root_part, mnt.to_str().unwrap()]), &log)?;
    let result = write_config(plan, &mnt);
    let _ = Command::new("umount").arg(&mnt).status();
    result?;

    tx.send(Progress::Step(3)).ok();
    let _ = Command::new("sync").status();
    Ok(())
}

pub(super) fn cmd_of(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// Run a command, forwarding each output line to `log`. Fails with the last
/// lines of output if the command fails.
pub(super) fn run_logged(mut cmd: Command, log: &impl Fn(String)) -> Result<(), String> {
    let desc = format!("{:?}", cmd.get_program());
    log(format!(
        "$ {} {}",
        cmd.get_program().to_string_lossy(),
        cmd.get_args()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    ));
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{desc}: {e}"))?;
    let stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
            .collect::<Vec<_>>()
    });
    let mut tail: Vec<String> = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
    {
        log(line.clone());
        tail.push(line);
    }
    let err_lines = err_thread.join().unwrap_or_default();
    for l in &err_lines {
        log(l.clone());
    }
    tail.extend(err_lines);
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        let last: Vec<_> = tail.iter().rev().take(6).rev().cloned().collect();
        Err(format!(
            "{} failed ({status}).\n{}",
            cmd.get_program().to_string_lossy(),
            last.join("\n")
        ))
    }
}

/// The partition on `disk` whose filesystem label is `label`.
fn find_partition(disk: &str, label: &str) -> Result<String, String> {
    let _ = Command::new("udevadm")
        .args(["settle", "--timeout=10"])
        .status();
    let out = Command::new("lsblk")
        .args(["-nrpo", "PATH,LABEL", disk])
        .output()
        .map_err(|e| e.to_string())?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| {
            let mut it = l.split_whitespace();
            let (p, lab) = (it.next()?, it.next()?);
            (lab == label).then(|| p.to_string())
        })
        .ok_or_else(|| format!("No partition labelled '{label}' on {disk}"))
}

/// /etc of the new deployment: <root>/ostree/deploy/<os>/deploy/<hash>.0/etc
fn deployment_etc(root: &Path) -> Result<PathBuf, String> {
    let deploy_roots = [root.join("ostree/deploy"), root.join("root/ostree/deploy")];
    for base in deploy_roots.iter().filter(|p| p.is_dir()) {
        for os in fs::read_dir(base).map_err(|e| e.to_string())?.flatten() {
            for dep in fs::read_dir(os.path().join("deploy"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let etc = dep.path().join("etc");
                if dep.path().is_dir() && etc.is_dir() {
                    return Ok(etc);
                }
            }
        }
    }
    Err("Could not find the installed system's /etc".into())
}

/// SHA-512 crypt(3) hash of `password`, in the form glibc writes and compares.
pub fn crypt_sha512(password: &str) -> Result<String, String> {
    use sha_crypt::{PasswordHasher, ShaCrypt};
    let hash = ShaCrypt::default()
        .hash_password(password.as_bytes())
        .map_err(|e| format!("hashing password: {e}"))?;
    Ok(canonical_crypt(hash.as_str()))
}

/// sha-crypt 0.6 writes a 22-character salt but, like crypt(3), only uses the
/// first 16. glibc verifies by recomputing and comparing whole strings, so the
/// stored salt must be the 16 characters actually used, or logins fail.
fn canonical_crypt(hash: &str) -> String {
    let mut parts: Vec<String> = hash.split('$').map(str::to_string).collect();
    // ["", "6", ("rounds=N",)? salt, digest]
    let salt_idx = if parts.get(2).is_some_and(|p| p.starts_with("rounds=")) {
        3
    } else {
        2
    };
    if parts.len() > salt_idx + 1 {
        parts[salt_idx].truncate(16);
    }
    parts.join("$")
}

pub(super) fn write_config(plan: &Plan, root: &Path) -> Result<(), String> {
    let etc = deployment_etc(root)?;
    let fb = FirstBoot {
        username: &plan.username,
        full_name: &plan.full_name,
        password_hash: crypt_sha512(&plan.password)?,
        groups: ["wheel"],
    };
    let dir = etc.join("ferrite");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("firstboot.json");
    fs::write(&path, serde_json::to_vec_pretty(&fb).unwrap()).map_err(|e| e.to_string())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    fs::write(etc.join("hostname"), format!("{}\n", plan.hostname)).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salt_is_truncated_to_what_crypt_uses() {
        let h = "$6$rounds=5000$PEbDhxEWrn4fFeWSjLMNY/$oxzDh67Ur.ZMBxxhOFu1Tj5QU3ZWPYnbyBIzXdl6ujlDpJ0Vs/zeuR99h20VpCK9GeEhzRlKyExyFPD1IZVE40";
        // What glibc's crypt("hunter22", h) returns, checked against libcrypt:
        let glibc = "$6$rounds=5000$PEbDhxEWrn4fFeWS$oxzDh67Ur.ZMBxxhOFu1Tj5QU3ZWPYnbyBIzXdl6ujlDpJ0Vs/zeuR99h20VpCK9GeEhzRlKyExyFPD1IZVE40";
        assert_eq!(canonical_crypt(h), glibc);
        assert_eq!(canonical_crypt(glibc), glibc);
        assert_eq!(
            canonical_crypt("$6$shortsalt$digest"),
            "$6$shortsalt$digest"
        );
    }

    #[test]
    fn generated_hash_has_short_salt() {
        let h = crypt_sha512("hunter22").unwrap();
        let parts: Vec<&str> = h.split('$').collect();
        assert_eq!(parts[1], "6");
        let salt = if parts[2].starts_with("rounds=") {
            parts[3]
        } else {
            parts[2]
        };
        assert!(salt.len() <= 16, "{h}");
    }
}
