//! Doing things: rpm-ostree for Fedora packages (layered on the image, so
//! they survive updates), flatpak for Flathub apps, both as the signed-in
//! user (polkit lets administrators at the computer do this without a
//! password prompt; Ferrite has no polkit agent).

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

pub const FLATHUB_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    InstallRpm(String),
    RemoveRpm {
        name: String,
        layered: bool,
    },
    InstallFlatpak(String),
    RemoveFlatpak(String),
    /// Add Flathub for this user and fetch its catalogue.
    SetUpFlathub,
    CheckUpdates,
    /// Download and stage the system update; update Flatpak apps.
    Update,
}

impl Job {
    pub fn label(&self) -> String {
        match self {
            Job::InstallRpm(n) | Job::InstallFlatpak(n) => format!("Installing {n}"),
            Job::RemoveRpm { name, .. } | Job::RemoveFlatpak(name) => format!("Removing {name}"),
            Job::SetUpFlathub => "Adding Flathub".into(),
            Job::CheckUpdates => "Checking for updates".into(),
            Job::Update => "Downloading updates".into(),
        }
    }

    /// The package or app this job is about.
    pub fn subject(&self) -> Option<&str> {
        match self {
            Job::InstallRpm(n) | Job::InstallFlatpak(n) | Job::RemoveFlatpak(n) => Some(n),
            Job::RemoveRpm { name, .. } => Some(name),
            _ => None,
        }
    }
}

pub enum Progress {
    Line(String),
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
            let _ = tx.send(Progress::Line(s.clone()));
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
        Job::InstallRpm(name) => {
            // Straight onto the running system when nothing else waits for
            // a restart; otherwise kept for the next boot and added now
            // with dnf (an update is staged).
            let (ok, lines) = if update_waiting() {
                (false, Vec::new())
            } else {
                run(
                    &tx,
                    "rpm-ostree",
                    &[
                        "install",
                        "--idempotent",
                        "--allow-inactive",
                        "--apply-live",
                        "-y",
                        name,
                    ],
                )
            };
            if ok {
                Ok((format!("{name} is installed."), false))
            } else {
                let (ok, lines2) = run(
                    &tx,
                    "rpm-ostree",
                    &["install", "--idempotent", "--allow-inactive", "-y", name],
                );
                if !ok {
                    Err(reason(&[lines, lines2].concat()))
                } else if live_change(&tx, "live-install", name) {
                    Ok((format!("{name} is installed."), false))
                } else {
                    Ok((
                        format!("{name} is installed. Restart to start using it."),
                        true,
                    ))
                }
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
            } else if live_change(&tx, "live-remove", name) {
                Ok((format!("{name} is removed."), false))
            } else {
                Ok((format!("{name} will be gone after a restart."), true))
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
        Job::InstallFlatpak(id) => {
            let _ = run(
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
            let (ok, lines) = run(
                &tx,
                "flatpak",
                &["install", "--user", "-y", "--noninteractive", "flathub", id],
            );
            if ok {
                Ok((format!("{id} is installed."), false))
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
        Job::Update => {
            let mut restart = false;
            let (ok, lines) = run(&tx, "rpm-ostree", &["upgrade"]);
            let no_update = lines
                .iter()
                .any(|l| l.contains("No upgrade available") || l.contains("No updates available"));
            if ok && !no_update {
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
                Ok(("The update is ready. Restart to finish.".into(), true))
            } else {
                Ok(("Everything is up to date.".into(), false))
            }
        }
    };
    let _ = tx.send(Progress::Done(result));
}

/// Apply a package change (already kept for the next boot) to the running
/// system: `ferrite-admin live-install|live-remove`, which polkit lets
/// administrators run.
fn live_change(tx: &Sender<Progress>, verb: &str, name: &str) -> bool {
    run(tx, "pkexec", &["/usr/libexec/ferrite-admin", verb, name]).0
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

fn update_waiting() -> bool {
    Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v["deployments"].as_array().map(|d| image_waits(d)))
        .unwrap_or(false)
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
    /// A new deployment is waiting for a restart.
    pub restart_pending: bool,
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
        s.restart_pending = image_waits(deps);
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
