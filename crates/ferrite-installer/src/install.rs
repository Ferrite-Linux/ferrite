//! The install itself, run on a background thread.
//!
//! 1. [`Target::prepare`] makes partitions: on the whole disk, or beside
//!    another system; encrypted unless that was turned off.
//! 2. `bootc install to-filesystem` writes the Ferrite image: the newest one
//!    from the internet if there's a connection, or the one on the disc.
//! 3. The boot loader (GRUB, through bootupd), with Ferrite's theme and the
//!    other systems in its menu.
//! 4. We leave `/etc/ferrite/firstboot.json`, `/etc/hostname` and the Wi-Fi
//!    connection in the new system's /etc. On first boot,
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

use crate::layout::Place;
use crate::others;
use crate::target::{self, Target};

pub const STEPS: [&str; 4] = [
    "Preparing the disk",
    "Writing Ferrite",
    "Setting up your account",
    "Finishing up",
];

#[derive(Clone, Debug)]
pub struct Plan {
    pub disk: String,
    pub place: Place,
    pub sequence: Option<u64>,
    /// Encrypt the system; this unlocks it.
    pub passphrase: Option<String>,
    /// The image on this installer: `oci:DIR` or another transport.
    pub source_image: String,
    /// The newest image is there to download.
    pub online: bool,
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
    /// Done, with the recovery key of an encrypted system.
    Done(Option<String>),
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
        dry_run(&plan, &tx)
    } else {
        install(&plan, &tx)
    };
    let _ = tx.send(match result {
        Ok(key) => Progress::Done(key),
        Err(e) => Progress::Failed(e),
    });
}

fn dry_run(plan: &Plan, tx: &Sender<Progress>) -> Result<Option<String>, String> {
    for (i, step) in STEPS.iter().enumerate() {
        let _ = tx.send(Progress::Step(i));
        let _ = tx.send(Progress::Log(format!("(dry run) {step}")));
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(plan
        .passphrase
        .as_ref()
        .map(|_| "dry-run-no-key-was-made".into()))
}

/// How `bootc` names `image`.
fn imgref(image: &str) -> String {
    const TRANSPORTS: [&str; 5] = [
        "oci:",
        "oci-archive:",
        "dir:",
        "docker://",
        "containers-storage:",
    ];
    if TRANSPORTS.iter().any(|t| image.starts_with(t)) {
        image.into()
    } else {
        format!("containers-storage:{image}")
    }
}

fn install(plan: &Plan, tx: &Sender<Progress>) -> Result<Option<String>, String> {
    let log = |s: String| {
        let _ = tx.send(Progress::Log(s));
    };

    tx.send(Progress::Step(0)).ok();
    if let Some(dir) = plan.source_image.strip_prefix("oci:")
        && !plan.online
        && !Path::new(dir).join("index.json").exists()
    {
        return Err(format!(
            "The Ferrite image is missing from the install media ({dir})."
        ));
    }
    // Before anything changes: afterwards our own files are there too.
    let others = match plan.place {
        Place::Erase => Vec::new(),
        _ => others::find(&plan.disk),
    };
    let mut target = Target::prepare(plan, &log)?;

    tx.send(Progress::Step(1)).ok();
    let mut sources = vec![imgref(&plan.source_image)];
    if plan.online {
        sources.insert(0, format!("docker://{}", plan.target_image));
    }
    let mut result = Err("There's no image to install.".to_string());
    for (i, source) in sources.iter().enumerate() {
        if i > 0 {
            log("That didn't work. Using the version on this installer.".into());
        }
        target.mount(&log)?;
        let mut c = cmd_of(
            "bootc",
            &[
                "install",
                "to-filesystem",
                "--skip-finalize",
                "--skip-fetch-check",
                "--bootloader",
                "none",
                "--source-imgref",
                source,
                "--target-imgref",
                &plan.target_image,
            ],
        );
        for k in &target.kargs {
            c.args(["--karg", k]);
        }
        c.arg(target::ROOT);
        result = run_logged(c, &log);
        if result.is_ok() {
            break;
        }
    }
    result?;
    let root = Path::new(target::ROOT);
    boot_loader(&target, &log)?;
    ferrite_sys::bootmenu::install(
        &root.join("boot"),
        Path::new("/usr/share/ferrite/grub"),
        Some(&others),
    )?;

    tx.send(Progress::Step(2)).ok();
    write_config(plan, root)?;
    if let Some(esp) = &target.esp {
        mount_esp(root, esp)?;
    }
    keep_network(root, &log);

    tx.send(Progress::Step(3)).ok();
    target.finish(&log)
}

/// GRUB on the new system's disk, and its entry in the computer's boot menu.
fn boot_loader(t: &Target, log: &impl Fn(String)) -> Result<(), String> {
    let uefi = crate::layout::uefi();
    let mut components = Vec::new();
    if cfg!(target_arch = "x86_64") && (!uefi || !t.alongside) {
        components.push("BIOS");
    }
    if t.esp.is_some() {
        components.push("EFI");
    }
    let mut args = vec!["backend", "install", "--write-uuid", "--device", &t.disk];
    for c in &components {
        args.extend(["--component", c]);
    }
    args.push(target::ROOT);
    run_logged(cmd_of("bootupctl", &args), log)?;
    if uefi && let Some(esp) = &t.esp {
        // Not fatal: most computers also find it without an entry.
        if let Err(e) = firmware_entry(&t.disk, esp, log) {
            log(e);
        }
    }
    Ok(())
}

/// "Ferrite" in the firmware's boot menu, first in line. bootupd would call
/// it "Fedora" and remove another system's entry of that name.
fn firmware_entry(disk: &str, esp: &str, log: &impl Fn(String)) -> Result<(), String> {
    let name = |dev: &str| dev.rsplit('/').next().unwrap_or("").to_string();
    let number = fs::read_to_string(format!("/sys/class/block/{}/partition", name(esp)))
        .map_err(|e| format!("{esp}: {e}"))?;
    let list = Command::new("efibootmgr")
        .output()
        .map_err(|e| format!("efibootmgr: {e}"))?;
    for old in stale_entries(&String::from_utf8_lossy(&list.stdout)) {
        run_logged(cmd_of("efibootmgr", &["-q", "-b", &old, "-B"]), log)?;
    }
    let shim = if cfg!(target_arch = "aarch64") {
        "\\EFI\\fedora\\shimaa64.efi"
    } else {
        "\\EFI\\fedora\\shimx64.efi"
    };
    run_logged(
        cmd_of(
            "efibootmgr",
            &[
                "-q",
                "--create",
                "--disk",
                disk,
                "--part",
                number.trim(),
                "--loader",
                shim,
                "--label",
                "Ferrite",
            ],
        ),
        log,
    )
}

/// Entries of an earlier Ferrite on a partition that's gone.
fn stale_entries(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|l| {
            let (id, rest) = l.strip_prefix("Boot")?.split_at_checked(4)?;
            let rest = rest.trim_start_matches('*').trim_start();
            let (label, path) = rest.split_once('\t')?;
            if label != "Ferrite" {
                return None;
            }
            let uuid = path.split(',').nth(2)?;
            (!Path::new("/dev/disk/by-partuuid").join(uuid).exists()).then(|| id.to_string())
        })
        .collect()
}

/// Boot loader updates go to the EFI partition at /boot/efi. Without one,
/// bootupd takes the first on the disk, and that may be another system's.
fn mount_esp(root: &Path, esp: &str) -> Result<(), String> {
    let id = others::uuid(esp).ok_or("The EFI partition has no id.")?;
    let fstab = deployment_etc(root)?.join("fstab");
    let mut text = fs::read_to_string(&fstab).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text += &format!(
        "UUID={id} /boot/efi vfat umask=0077,shortname=winnt,nofail,x-systemd.device-timeout=10 0 2\n"
    );
    fs::write(&fstab, text).map_err(|e| format!("{}: {e}", fstab.display()))
}

/// The new system knows the Wi-Fi network the installer was connected to.
fn keep_network(root: &Path, log: &impl Fn(String)) {
    let Ok(etc) = deployment_etc(root) else {
        return;
    };
    let dir = "NetworkManager/system-connections";
    for e in fs::read_dir(Path::new("/etc").join(dir))
        .into_iter()
        .flatten()
        .flatten()
    {
        let to = etc.join(dir).join(e.file_name());
        let kept = fs::create_dir_all(etc.join(dir))
            .and_then(|()| fs::copy(e.path(), &to))
            .and_then(|_| fs::set_permissions(&to, fs::Permissions::from_mode(0o600)));
        if let Err(e) = kept {
            log(format!("The network connection wasn't kept: {e}"));
        }
    }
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
    fn only_entries_of_gone_partitions_are_stale() {
        let list = "BootOrder: 0003,0001\nBoot0001* Windows Boot Manager\tHD(1,GPT,11111111-1111-1111-1111-111111111111,0x800,0x32000)/\\EFI\nBoot0003* Ferrite\tHD(1,GPT,22222222-2222-2222-2222-222222222222,0x800,0x32000)/\\EFI\nBoot0004* Fedora\tHD(1,GPT,33333333-3333-3333-3333-333333333333,0x800,0x32000)/\\EFI\n";
        assert_eq!(stale_entries(list), ["0003"]);
    }

    #[test]
    fn images_have_a_transport() {
        assert_eq!(imgref("oci:/run/payload"), "oci:/run/payload");
        assert_eq!(
            imgref("localhost/ferrite:latest"),
            "containers-storage:localhost/ferrite:latest"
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
