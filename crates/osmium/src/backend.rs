//! Doing things: rpm-ostree for Fedora packages (layered on the image, so
//! they survive updates, and applied to the running system right away),
//! flatpak for Flathub apps, both as the signed-in user (polkit lets
//! administrators at the computer do this without a password prompt).
//!
//! System updates are only downloaded here; they are installed when the
//! computer restarts (`ferrite restart`). A deployed update would stop
//! packages from being applied live until then.

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

pub const FLATHUB_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    InstallRpm(Vec<String>),
    RemoveRpm {
        name: String,
        layered: bool,
    },
    InstallFlatpak(Vec<String>),
    RemoveFlatpak(String),
    /// Add Flathub for this user and fetch its catalogue.
    SetUpFlathub,
    CheckUpdates,
    Rollback(String),
    /// Download and stage the system update; update Flatpak apps.
    Update,
    /// A driver or firmware from the Drivers page.
    Driver(crate::drivers::Fix),
    /// Install firmware updates from the device makers (fwupd).
    FirmwareUpdate,
}

impl Job {
    pub fn label(&self) -> String {
        match self {
            Job::InstallRpm(n) | Job::InstallFlatpak(n) => {
                format!("Installing {}", install_label(n))
            }
            Job::RemoveRpm { name, .. } | Job::RemoveFlatpak(name) => format!("Removing {name}"),
            Job::SetUpFlathub => "Adding Flathub".into(),
            Job::Rollback(_) => "Preparing previous system".into(),
            Job::CheckUpdates => "Checking for updates".into(),
            Job::Update => "Downloading updates".into(),
            Job::Driver(f) => format!("Installing {}", f.the()),
            Job::FirmwareUpdate => "Updating firmware".into(),
        }
    }

    pub fn concerns(&self, package: &str) -> bool {
        match self {
            Self::InstallRpm(ids) | Self::InstallFlatpak(ids) => ids.iter().any(|id| id == package),
            Self::RemoveRpm { name, .. } | Self::RemoveFlatpak(name) => name == package,
            _ => false,
        }
    }

    /// A missing catalogue entry aborts resolution before installation. Only
    /// retry the remaining requested IDs on this specific failure. Never retry
    /// cancellations, policy denials, offline errors or partial deployments.
    pub fn remaining_after_missing(&self, message: &str) -> Option<Self> {
        let ids = match self {
            Self::InstallRpm(ids) | Self::InstallFlatpak(ids) => ids,
            _ => return None,
        };
        let missing = message
            .strip_prefix("Nothing matches ")
            .and_then(|s| s.strip_suffix(" in remote flathub"))
            .or_else(|| message.strip_prefix("Packages not found: "))
            .or_else(|| message.strip_prefix("Package not found: "))?;
        let left: Vec<_> = ids
            .iter()
            .filter(|id| !missing.split(", ").any(|name| name == id.as_str()))
            .cloned()
            .collect();
        (!left.is_empty() && left.len() < ids.len()).then_some({
            if matches!(self, Self::InstallRpm(_)) {
                Self::InstallRpm(left)
            } else {
                Self::InstallFlatpak(left)
            }
        })
    }

    pub fn independent(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::InstallRpm(_), Self::InstallFlatpak(_))
                | (Self::InstallFlatpak(_), Self::InstallRpm(_))
        )
    }

    /// Keep one writer per package manager, and never cross an update,
    /// removal, driver or authentication boundary.
    pub fn take_next(queue: &mut Vec<Job>, active: Option<&Job>) -> Option<Self> {
        let mut index = match active {
            Some(current) => queue
                .iter()
                .take_while(|j| matches!(j, Self::InstallRpm(_) | Self::InstallFlatpak(_)))
                .position(|j| current.independent(j))?,
            None if queue.is_empty() => return None,
            None => 0,
        };
        let mut job = queue.remove(index);
        while let Some(next) = queue.get(index) {
            if job.independent(next) {
                index += 1;
                continue;
            }
            match (&mut job, next) {
                (Self::InstallRpm(ids), Self::InstallRpm(more))
                | (Self::InstallFlatpak(ids), Self::InstallFlatpak(more))
                    if ids.len() + more.len() <= 16 =>
                {
                    ids.extend_from_slice(more)
                }
                _ => break,
            }
            queue.remove(index);
        }
        Some(job)
    }
}
fn install_label(ids: &[String]) -> String {
    match ids {
        [only] => only.clone(),
        _ => format!("{} apps", ids.len()),
    }
}

pub enum Progress {
    Line(String),
    /// How far along the job is (0..1), when that is known.
    Fraction(f32),
    /// Finished: a message for people, whether a restart is needed, or an error.
    Done(Result<(String, bool), String>),
}

/// Run a command, sending each output line; returns (success, last lines).
fn run(tx: &Sender<Progress>, prog: &str, args: &[&str]) -> (bool, Vec<String>) {
    let child = Command::new(prog)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (false, vec![format!("Couldn't run {prog}: {e}")]),
    };
    let err = child.stderr.take().unwrap();
    let err_lines = std::thread::spawn(move || {
        BufReader::new(err)
            .lines()
            .map_while(Result::ok)
            .collect::<Vec<_>>()
    });
    let mut tail = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap())
        .split(b'\n')
        .map_while(Result::ok)
    {
        // Progress bars redraw with \r: keep the latest state.
        let s = String::from_utf8_lossy(&line);
        let s = s
            .rsplit('\r')
            .find(|p| !p.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        if !s.is_empty() {
            if prog == "rpm-ostree"
                && let Some((step, f)) = step(&s)
            {
                if !step.is_empty() {
                    let _ = tx.send(Progress::Line(step));
                }
                let _ = tx.send(Progress::Fraction(f));
            } else if prog != "rpm-ostree" {
                let _ = tx.send(Progress::Line(s.clone()));
            }
            tail.push(s);
            if tail.len() > 12 {
                tail.remove(0);
            }
        }
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    let errs = err_lines.join().unwrap_or_default();
    tail.extend(errs.into_iter().filter(|l| !l.trim().is_empty()));
    (ok, tail)
}

/// rpm-ostree prints a line as each step ends ("Writing rpmdb...done"):
/// what it is doing now, in plain words, and how far along it is. An empty
/// text keeps the one shown.
fn step(line: &str) -> Option<(String, f32)> {
    let l = line.trim();
    if let Some(rest) = l.strip_prefix("Will download:") {
        // "Will download: 9 packages (138.4 MB)"
        let size = rest
            .split_once('(')
            .and_then(|(_, r)| r.split_once(')'))
            .map(|(s, _)| s.trim().to_string());
        return Some((
            size.map_or("Downloading".into(), |s| format!("Downloading {s}")),
            0.12,
        ));
    }
    let table: &[(&str, &str, f32)] = &[
        ("Checking out tree", "Looking up what's needed", 0.04),
        ("Updating metadata", "Refreshing Fedora package lists", 0.06),
        ("Enabled rpm-md", "Checking the package cache", 0.07),
        ("Resolving dependencies", "", 0.1),
        ("Downloading from", "", 0.3),
        ("Importing packages", "Installing", 0.4),
        (
            "Writing rpmdb",
            "Saving the system (this takes a moment)",
            0.5,
        ),
        ("Writing OSTree commit", "Finishing", 0.85),
        ("Staging deployment", "", 0.9),
        ("Updating /usr", "", 0.97),
        ("Successfully updated running", "Done", 1.0),
        ("Receiving", "Downloading the update", 0.2),
        ("Fetching", "Downloading the update", 0.2),
        ("Pulling", "Downloading the update", 0.1),
    ];
    table
        .iter()
        .find(|(k, _, _)| l.starts_with(k))
        .map(|(_, t, f)| (t.to_string(), *f))
}

/// Install a driver from the Drivers page. NVIDIA's and Broadcom's come from
/// RPM Fusion, whose repositories the image carries switched off; they are
/// switched on first. Kernel drivers start working after a restart; the
/// rest right away.
fn install_driver(
    tx: &Sender<Progress>,
    fix: &crate::drivers::Fix,
) -> Result<(String, bool), String> {
    use crate::drivers::Fix;
    let (packages, fusion) = fix.packages();
    let waiting = update_waiting();
    if fusion && !rpmfusion_on() {
        if !std::path::Path::new("/etc/yum.repos.d/rpmfusion-nonfree.repo").exists() {
            return Err(
                "This version of Ferrite can't add RPM Fusion. Update Ferrite first.".into(),
            );
        }
        let _ = tx.send(Progress::Line("Switching on RPM Fusion".into()));
        let (ok, lines) = run(
            tx,
            "pkexec",
            &["/usr/libexec/ferrite-admin", "enable-rpmfusion"],
        );
        if !ok {
            return Err(reason(&lines));
        }
    }
    let kernel = matches!(fix, Fix::Nvidia { .. } | Fix::BroadcomWifi { .. });
    let live = !kernel && !waiting;
    let mut args = vec!["install", "--idempotent", "--allow-inactive", "-y"];
    if live {
        args.push("--apply-live");
    }
    args.extend(packages);
    let (ok, lines) = run(tx, "rpm-ostree", &args);
    if !ok {
        return Err(reason(&lines));
    }
    if let Fix::Nvidia { .. } = fix {
        // Keep the open-source driver from taking the card first.
        let (ok, lines) = run(
            tx,
            "rpm-ostree",
            &[
                "kargs",
                "--append-if-missing=rd.driver.blacklist=nouveau",
                "--append-if-missing=modprobe.blacklist=nouveau",
                "--append-if-missing=nvidia-drm.modeset=1",
            ],
        );
        if !ok {
            return Err(reason(&lines));
        }
    }
    let name = {
        let t = fix.the();
        let mut c = t.chars();
        c.next()
            .map(|f| f.to_uppercase().chain(c).collect::<String>())
            .unwrap_or(t)
    };
    Ok(match fix {
        Fix::IntelVideo { .. } if live => (format!("{name} is installed."), false),
        Fix::Nvidia { .. } => (
            format!(
                "{name} is installed. Restart to start using it (the first start takes a few minutes longer)."
            ),
            true,
        ),
        _ => (
            format!("{name} is installed. Restart to start using it."),
            true,
        ),
    })
}

/// RPM Fusion's nonfree repository is switched on (the image ships it off).
fn rpmfusion_on() -> bool {
    std::fs::read_to_string("/etc/yum.repos.d/rpmfusion-nonfree.repo").is_ok_and(|t| {
        t.split("\n[")
            .next()
            .is_some_and(|main| main.lines().any(|l| l.replace(' ', "") == "enabled=1"))
    })
}

/// The most useful line of a failure.
fn reason(lines: &[String]) -> String {
    let l = lines
        .iter()
        .rev()
        .find(|l| {
            l.contains("error")
                || l.contains("Error")
                || l.contains("denied")
                || l.contains("not found")
        })
        .or_else(|| lines.last())
        .cloned()
        .unwrap_or_else(|| "It didn't work.".into());
    let l = l
        .trim_start_matches("error: ")
        .trim_start_matches("Error: ")
        .to_string();
    if l.contains("Not authorized") || l.contains("not authorized") {
        "Only administrators can change the software on this computer.".into()
    } else if l.contains("Could not resolve host")
        || l.contains("Curl error")
        || l.contains("Couldn't resolve")
    {
        "Couldn't reach the internet. Check the network and try again.".into()
    } else {
        l
    }
}

pub fn perform(job: Job, tx: Sender<Progress>) {
    let result = match &job {
        Job::InstallRpm(ids) => {
            // Straight onto the running system. Only when a new image is
            // already deployed (after `rpm-ostree upgrade` by hand) can the
            // package wait for the restart.
            let _guard = crate::image_update::package_cache_guard(|| {
                let _ = tx.send(Progress::Line("Finishing Fedora metadata refresh…".into()));
            });
            let live = !update_waiting();
            let mut args = vec!["install", "--idempotent", "--allow-inactive", "-y"];
            if live {
                args.push("--apply-live");
            }
            args.extend(ids.iter().map(String::as_str));
            let (ok, lines) = run(&tx, "rpm-ostree", &args);
            if !ok {
                Err(reason(&lines))
            } else if live {
                Ok((format!("Installed {}.", install_label(ids)), false))
            } else {
                Ok((
                    format!("Installed {}. Restart to finish.", install_label(ids)),
                    true,
                ))
            }
        }
        Job::RemoveRpm { name, layered } => {
            let args: Vec<&str> = if *layered {
                vec!["uninstall", name]
            } else {
                vec!["override", "remove", name]
            };
            let (ok, lines) = run(&tx, "rpm-ostree", &args);
            if !ok {
                Err(reason(&lines))
            } else if !update_waiting()
                && run(&tx, "pkexec", &["/usr/libexec/ferrite-admin", "apply-live"]).0
            {
                Ok((format!("{name} is removed."), false))
            } else {
                Ok((format!("{name} will be gone after a restart."), true))
            }
        }
        Job::Driver(fix) => install_driver(&tx, fix),
        Job::FirmwareUpdate => {
            let (ok, lines) = run(
                &tx,
                "fwupdmgr",
                &["update", "--assume-yes", "--no-reboot-check"],
            );
            let reboot = lines.iter().any(|l| l.to_lowercase().contains("reboot"));
            if !ok {
                Err(reason(&lines))
            } else if reboot {
                Ok((
                    "The firmware update is ready. It's installed when you restart.".into(),
                    true,
                ))
            } else {
                Ok(("The firmware is up to date.".into(), false))
            }
        }
        Job::SetUpFlathub => {
            let (ok, lines) = run(
                &tx,
                "flatpak",
                &[
                    "remote-add",
                    "--user",
                    "--if-not-exists",
                    "flathub",
                    FLATHUB_URL,
                ],
            );
            if !ok {
                Err(reason(&lines))
            } else {
                let (ok, lines) = run(
                    &tx,
                    "flatpak",
                    &["update", "--user", "--appstream", "flathub"],
                );
                if ok {
                    Ok(("Flathub's apps are here.".into(), false))
                } else {
                    Err(reason(&lines))
                }
            }
        }
        Job::InstallFlatpak(ids) => {
            // A Flathub entry comes from its local appstream checkout. Avoid
            // fetching the .flatpakrepo descriptor again for every app.
            let mut args = vec!["install", "--user", "-y", "--noninteractive", "flathub"];
            args.extend(ids.iter().map(String::as_str));
            let (mut ok, mut lines) = run(&tx, "flatpak", &args);
            if !ok
                && lines.iter().any(|s| {
                    s.contains("No remote refs found for")
                        || s.contains("No remote named")
                        || s.contains("Remote \"flathub\" not found")
                })
            {
                let added = run(
                    &tx,
                    "flatpak",
                    &[
                        "remote-add",
                        "--user",
                        "--if-not-exists",
                        "flathub",
                        FLATHUB_URL,
                    ],
                );
                (ok, lines) = if added.0 {
                    run(&tx, "flatpak", &args)
                } else {
                    added
                };
            }
            if ok {
                Ok((format!("Installed {}.", install_label(ids)), false))
            } else {
                Err(reason(&lines))
            }
        }
        Job::RemoveFlatpak(id) => {
            let (ok, lines) = run(&tx, "flatpak", &["uninstall", "-y", "--noninteractive", id]);
            if ok {
                Ok((format!("{id} is removed."), false))
            } else {
                Err(reason(&lines))
            }
        }
        Job::CheckUpdates => {
            let (ok, lines) = run(&tx, "rpm-ostree", &["upgrade", "--check"]);
            let flat = flatpak_updates();
            let system = if ok
                && lines.iter().any(|l| {
                    l.contains("AvailableUpdate") || l.contains("Version:") || l.contains("Digest:")
                }) {
                Some(
                    lines
                        .iter()
                        .find(|l| l.trim_start().starts_with("Version:"))
                        .map(|l| l.trim().to_string())
                        .unwrap_or_else(|| "A new version of Ferrite".into()),
                )
            } else {
                None
            };
            let failed = !ok
                && !lines.iter().any(|l| {
                    l.contains("No updates available") || l.contains("No upgrade available")
                });
            if failed && flat == 0 {
                Err(reason(&lines))
            } else {
                let mut parts = Vec::new();
                if let Some(s) = system {
                    parts.push(format!("System: {s}"));
                }
                if flat > 0 {
                    parts.push(format!(
                        "{flat} app update{}",
                        if flat == 1 { "" } else { "s" }
                    ));
                }
                Ok((
                    if parts.is_empty() {
                        "Everything is up to date.".into()
                    } else {
                        parts.join(" · ")
                    },
                    false,
                ))
            }
        }
        Job::Rollback(expected) => {
            if status_json().and_then(|v| rollback_target(&v)).as_ref() != Some(expected) {
                Err("The system changed. Check the available images again.".into())
            } else {
                let (ok, lines) = run(&tx, "pkexec", &["/usr/bin/ferrite", "rollback"]);
                if ok {
                    Ok(("Previous system selected for the next start.".into(), true))
                } else {
                    Err(reason(&lines))
                }
            }
        }
        Job::Update => {
            let mut restart = false;
            // Downloaded only: installed at the next restart.
            // Through the signed origin when the system can check it (see
            // image_update::signed_origin); as before if that fails.
            let signed = status_json()
                .and_then(|v| crate::image_update::signed_origin(&v))
                .map(|to| run(&tx, "rpm-ostree", &["rebase", "--download-only", &to]))
                .filter(|(ok, _)| *ok);
            let (ok, lines) =
                signed.unwrap_or_else(|| run(&tx, "rpm-ostree", &["upgrade", "--download-only"]));
            let no_update = lines
                .iter()
                .any(|l| l.contains("No upgrade available") || l.contains("No updates available"));
            if ok && !no_update && restart_waits() {
                restart = true;
            }
            let flat_ok = if has_flatpak() {
                run(&tx, "flatpak", &["update", "-y", "--noninteractive"]).0
            } else {
                true
            };
            if !ok && !no_update {
                Err(reason(&lines))
            } else if !flat_ok {
                Err("Some apps couldn't be updated.".into())
            } else if restart {
                Ok((
                    "Update downloaded. Pending app changes take priority at restart.".into(),
                    true,
                ))
            } else {
                Ok(("Everything is up to date.".into(), false))
            }
        }
    };
    let _ = tx.send(Progress::Done(result));
}

/// The base image a deployment is built on (without layered packages).
fn base(d: &serde_json::Value) -> Option<&str> {
    d["base-checksum"].as_str().or(d["checksum"].as_str())
}

/// Whether the next boot has a different system image (an update): package
/// changes alone don't need a restart.
fn image_waits(deps: &[serde_json::Value]) -> bool {
    let Some(first) = deps.first() else {
        return false;
    };
    let booted = deps
        .iter()
        .find(|d| d["booted"].as_bool() == Some(true))
        .unwrap_or(first);
    first["booted"].as_bool() != Some(true) && base(first) != base(booted)
}

/// An update downloaded and not yet deployed (`rpm-ostree upgrade
/// --download-only`): a newer image in the repo, or rpm-ostree's cached
/// update for an ostree remote.
fn update_downloaded(v: &serde_json::Value) -> bool {
    if crate::image_update::downloaded(v).is_some() {
        return true;
    }
    let Some(cached) = v.get("cached-update").filter(|c| c.is_object()) else {
        return false;
    };
    let deps = v["deployments"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    match cached["checksum"].as_str() {
        Some(c) => !deps.iter().any(|d| base(d) == Some(c)),
        None => true,
    }
}

// Bind confirmation to the previous deployment. A staged change, downloaded
// update or another OS in this slot makes a rollback ambiguous.
fn rollback_target(v: &serde_json::Value) -> Option<String> {
    let deps = v["deployments"].as_array()?;
    let current = deps.first()?;
    let prev = deps.get(1)?;
    if current["booted"] != true
        || prev["booted"] != false
        || current["osname"].as_str()? != prev["osname"].as_str()?
        || base(current)? == base(prev)?
        || update_downloaded(v)
    {
        return None;
    }
    Some(prev["checksum"].as_str()?.to_owned())
}

#[test]
fn rollback_requires_a_previous_system_without_pending_changes() {
    use serde_json::json;
    let mut v = json!({"deployments":[{"osname":"fe","booted":true,"checksum":"new"},{"osname":"fe","booted":false,"checksum":"old"}]});
    assert_eq!(rollback_target(&v).as_deref(), Some("old"));
    v["cached-update"] = json!({"checksum":"next"});
    assert_eq!(rollback_target(&v), None);
    v["cached-update"] = json!(null);
    v["deployments"][1]["osname"] = json!("other");
    assert_eq!(rollback_target(&v), None);
    v["deployments"][1]["osname"] = json!("fe");
    v["deployments"][0]["booted"] = json!(false);
    assert_eq!(rollback_target(&v), None);
}

fn status_json() -> Option<serde_json::Value> {
    Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
}

/// A new image is deployed for the next boot: package changes can't be
/// applied live until the restart.
fn update_waiting() -> bool {
    status_json()
        .and_then(|v| v["deployments"].as_array().map(|d| image_waits(d)))
        .unwrap_or(false)
}

/// A restart brings an update (deployed, or downloaded and installed by
/// `ferrite restart`).
fn restart_waits() -> bool {
    status_json().is_some_and(|v| {
        update_downloaded(&v) || v["deployments"].as_array().is_some_and(|d| image_waits(d))
    })
}

pub fn has_flatpak() -> bool {
    std::path::Path::new("/usr/bin/flatpak").exists()
}

fn flatpak_updates() -> usize {
    if !has_flatpak() {
        return 0;
    }
    Command::new("flatpak")
        .args(["remote-ls", "--updates", "--columns=application"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        })
        .unwrap_or(0)
}

/// What is installed right now, and what the next boot will have.
#[derive(Default, Clone)]
pub struct State {
    pub rpms: HashSet<String>,
    /// Layered on top of the image (removable), from the next deployment.
    pub layered: HashSet<String>,
    /// Image packages hidden from the next boot.
    pub hidden: HashSet<String>,
    pub flatpaks: HashSet<String>,
    /// An update waits for a restart.
    pub restart_pending: bool,
    pub packages_first: bool,
    pub rollback: Option<String>,
    pub image: String,
    pub version: String,
}

pub fn state() -> State {
    let mut s = State::default();
    if let Ok(o) = Command::new("rpm")
        .args(["-qa", "--qf", "%{NAME}\n"])
        .output()
    {
        s.rpms = String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::to_string)
            .collect();
    }
    if let Ok(o) = Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout)
        && let Some(deps) = v["deployments"].as_array()
        && let Some(first) = deps.first()
    {
        let list = |k: &str| -> HashSet<String> {
            first[k]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        };
        s.layered = list("requested-packages");
        s.layered.extend(list("requested-local-packages"));
        s.hidden = list("requested-base-removals");
        s.rollback = rollback_target(&v);
        let image_pending = image_waits(deps);
        s.restart_pending = image_pending || update_downloaded(&v);
        s.packages_first = s.restart_pending && !image_pending && first["booted"] == false;
        let booted = deps
            .iter()
            .find(|d| d["booted"].as_bool() == Some(true))
            .unwrap_or(first);
        s.version = booted["version"].as_str().unwrap_or("").to_string();
        s.image = booted["container-image-reference"]
            .as_str()
            .unwrap_or("")
            .trim_start_matches("ostree-unverified-registry:")
            .trim_start_matches("ostree-image-signed:docker://")
            .to_string();
    }
    if has_flatpak()
        && let Ok(o) = Command::new("flatpak")
            .args(["list", "--app", "--columns=application"])
            .output()
    {
        s.flatpaks = String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
    }
    s
}

/// Fedora packages matching `q` that aren't in the app catalogue.
pub fn search_packages(q: &str) -> Result<Vec<(String, String)>, String> {
    let pat = format!("*{}*", q.trim());
    let out = Command::new("dnf5")
        .args([
            "repoquery",
            "--available",
            "--latest-limit=1",
            "--quiet",
            "--qf",
            "%{name}\t%{summary}\n",
            &pat,
        ])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| format!("Couldn't search: {e}"))?;
    if !out.status.success() {
        return Err(reason(
            &String::from_utf8_lossy(&out.stderr)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        ));
    }
    let mut v: Vec<(String, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(n, s)| (n.to_string(), s.to_string()))
        .collect();
    v.sort();
    v.dedup_by(|a, b| a.0 == b.0);
    // Development and debug packages last.
    v.sort_by_key(|(n, _)| (n.ends_with("-devel") || n.contains("-debug"), n.len()));
    v.truncate(300);
    Ok(v)
}

#[cfg(test)]
mod scheduler {
    use super::*;
    fn rpm(n: &str) -> Job {
        Job::InstallRpm(vec![n.into()])
    }
    fn flat(n: &str) -> Job {
        Job::InstallFlatpak(vec![n.into()])
    }
    #[test]
    fn interleaved_apps_share_two_transactions() {
        let mut q = vec![
            rpm("a"),
            flat("b"),
            rpm("c"),
            flat("d"),
            Job::Update,
            rpm("e"),
        ];
        let first = Job::take_next(&mut q, None).unwrap();
        assert_eq!(first, Job::InstallRpm(vec!["a".into(), "c".into()]));
        assert_eq!(
            Job::take_next(&mut q, Some(&first)),
            Some(Job::InstallFlatpak(vec!["b".into(), "d".into()]))
        );
        assert_eq!(q, vec![Job::Update, rpm("e")]);
    }

    #[test]
    fn one_writer_per_backend() {
        let mut q = vec![
            rpm("B"),
            rpm("C"),
            flat("Y"),
            flat("Z"),
            Job::Update,
            flat("W"),
        ];
        let f = Job::take_next(&mut q, Some(&rpm("A"))).unwrap();
        assert_eq!(f, Job::InstallFlatpak(vec!["Y".into(), "Z".into()]));
        assert!(f.concerns("Z"));
        assert_eq!(Job::take_next(&mut q, Some(&rpm("A"))), None);
        assert_eq!(
            Job::take_next(&mut q, Some(&f)),
            Some(Job::InstallRpm(vec!["B".into(), "C".into()]))
        );
        assert_eq!(Job::take_next(&mut q, Some(&f)), None);
        assert_eq!(Job::take_next(&mut q, None), Some(Job::Update));
        assert_eq!(q, vec![flat("W")]);
    }
    #[test]
    fn missing_package_does_not_block_others() {
        let job = Job::InstallFlatpak(vec!["A".into(), "B".into()]);
        assert_eq!(
            job.remaining_after_missing("Nothing matches A in remote flathub"),
            Some(flat("B"))
        );
        for error in [
            "Permission denied",
            "cancelled",
            "Nothing matches OTHER in remote flathub",
            "I/O error",
        ] {
            assert_eq!(job.remaining_after_missing(error), None);
        }
        let job = Job::InstallRpm(vec!["a".into(), "b".into(), "c".into()]);
        assert_eq!(
            job.remaining_after_missing("Packages not found: a, c"),
            Some(rpm("b"))
        );
    }

    #[test]
    fn barriers_and_batch_limit() {
        let mut q = vec![flat("A"), Job::RemoveFlatpak("Z".into()), rpm("B")];
        assert_eq!(Job::take_next(&mut q, Some(&flat("X"))), None);
        assert_eq!(Job::take_next(&mut q, Some(&Job::Update)), None);
        let mut q = (0..17).map(|i| rpm(&format!("pkg{i}"))).collect();
        let batch = Job::take_next(&mut q, None).unwrap();
        assert!(batch.concerns("pkg15"));
        assert_eq!(q, vec![rpm("pkg16")]);
    }
}
