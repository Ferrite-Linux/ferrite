//! Installing packages on an image-based (bootc) system.
//!
//! `/usr` is read-only on a booted Ferrite system, so plain `dnf install` can't
//! work. Packages are layered with rpm-ostree instead: they are added to a new
//! deployment (kept across reboots and updates) and, where possible, applied
//! to the running system right away.
//!
//! `/usr/bin/dnf` is a link to `ferrite`: invoked as `dnf`, we turn
//! install/remove into layering and pass every other command to dnf5. Inside
//! a container build (no /run/ostree-booted) we pass everything through.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

const DNF5: &str = "/usr/bin/dnf5";

pub fn booted_image_system() -> bool {
    Path::new("/run/ostree-booted").exists()
}

/// Entry point when invoked as `dnf`.
pub fn dnf_shim(args: Vec<String>) -> ExitCode {
    if !booted_image_system() || args.iter().any(|a| a == "--transient") {
        return exec(DNF5, &args);
    }
    let mut flags = Vec::new();
    let mut words = Vec::new();
    for a in &args {
        if a.starts_with('-') {
            flags.push(a.as_str());
        } else {
            words.push(a.as_str());
        }
    }
    let Some((&verb, pkgs)) = words.split_first() else {
        return exec(DNF5, &args);
    };
    let yes = flags.iter().any(|f| *f == "-y" || *f == "--assumeyes");
    match verb {
        "install" | "in" => install(pkgs, yes),
        "remove" | "rm" | "erase" | "uninstall" => remove(pkgs),
        "upgrade" | "update" | "up" if pkgs.is_empty() => update(false),
        "upgrade" | "update" | "up" | "reinstall" | "downgrade" | "swap" | "group"
        | "distro-sync" => {
            eprintln!(
                "dnf {verb}: not available on Ferrite's read-only system.\n\
                 Use `ferrite update` for system updates, `dnf install` / `dnf remove` for packages,\n\
                 or add --transient to try it until the next reboot."
            );
            ExitCode::FAILURE
        }
        _ => exec(DNF5, &args),
    }
}

pub fn install(pkgs: &[&str], yes: bool) -> ExitCode {
    if pkgs.is_empty() {
        eprintln!("ferrite install: name at least one package");
        return ExitCode::FAILURE;
    }
    println!(
        "Ferrite's system is read-only: adding {} as a layer (kept across reboots and updates).",
        pkgs.join(", ")
    );
    let mut args = vec!["install", "--idempotent", "--allow-inactive"];
    if yes {
        args.push("--assumeyes");
    }
    // Straight onto the running system, unless a new image already waits
    // for the next boot (only after `rpm-ostree upgrade`: Ferrite's own
    // updates are prepared at restart, so this is rare).
    let _guard =
        crate::image_update::package_cache_guard(|| println!("Finishing Fedora metadata refresh…"));
    let live = staged_update().is_none();
    if live {
        args.push("--apply-live");
    }
    args.extend_from_slice(pkgs);
    if rpm_ostree(&args) != 0 {
        return ExitCode::FAILURE;
    }
    if live {
        println!("Installed: {} (ready to use now).", pkgs.join(", "));
    } else {
        println!("Installed: {}. Restart to start using it.", pkgs.join(", "));
    }
    ExitCode::SUCCESS
}

pub fn remove(pkgs: &[&str]) -> ExitCode {
    if pkgs.is_empty() {
        eprintln!("ferrite remove: name at least one package");
        return ExitCode::FAILURE;
    }
    let layered = layered_packages();
    let (ours, base): (Vec<&str>, Vec<&str>) =
        pkgs.iter().partition(|p| layered.iter().any(|l| l == *p));
    let mut ok = true;
    if !ours.is_empty() {
        ok &= rpm_ostree(&[&["uninstall"][..], &ours].concat()) == 0;
    }
    if !base.is_empty() {
        println!(
            "{} came with Ferrite itself: hiding it (`ferrite reset` undoes this).",
            base.join(", ")
        );
        ok &= rpm_ostree(&[&["override", "remove"][..], &base].concat()) == 0;
    }
    if !ok {
        return ExitCode::FAILURE;
    }
    if staged_update().is_none() && apply_live() {
        println!("Removed.");
    } else {
        println!("Removed after the next restart.");
    }
    ExitCode::SUCCESS
}

/// The deployment the next boot uses (rpm-ostree lists it first). Package
/// changes land there, also when they were applied live.
fn default_deployment() -> Option<serde_json::Value> {
    let out = Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    v["deployments"].as_array()?.first().cloned()
}

fn list_field(dep: &serde_json::Value, keys: &[&str]) -> Vec<String> {
    keys.iter()
        .flat_map(|k| dep[*k].as_array().cloned().unwrap_or_default())
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect()
}

/// Packages layered on top of the Ferrite image.
pub fn layered_packages() -> Vec<String> {
    default_deployment()
        .map(|d| list_field(&d, &["requested-packages", "requested-local-packages"]))
        .unwrap_or_default()
}

/// Packages that came with Ferrite but are hidden (`dnf remove` of a base package).
fn removed_base_packages() -> Vec<String> {
    default_deployment()
        .map(|d| list_field(&d, &["requested-base-removals"]))
        .unwrap_or_default()
}

/// System update: download the newest image (and the packages layered on
/// it) without installing it. It is installed when the computer restarts
/// (`ferrite restart`), so until then packages can still be added to the
/// running system. `apply`: restart into it now.
pub fn update(apply: bool) -> ExitCode {
    let code = match signed_origin() {
        // Download through the signed origin, which checks the signature;
        // if that fails the system stays as it was, unverified.
        Some(to) => match rpm_ostree(&["rebase", "--download-only", &to]) {
            0 => 0,
            _ => {
                eprintln!("ferrite: the signed image couldn't be checked; updating as before.");
                rpm_ostree(&["upgrade", "--download-only"])
            }
        },
        None => rpm_ostree(&["upgrade", "--download-only"]),
    };
    if code != 0 && code != 77 {
        return ExitCode::from(code.clamp(1, 255) as u8);
    }
    match pending_update() {
        Some(v) if apply => {
            println!("Installing Ferrite {v} and restarting…");
            restart(false)
        }
        Some(v) => {
            println!(
                "Ferrite {v} is ready. Run `ferrite restart`. Pending app changes may need a separate restart first."
            );
            ExitCode::SUCCESS
        }
        None => {
            println!("Ferrite is up to date.");
            ExitCode::SUCCESS
        }
    }
}

/// Restart (or shut down), installing a downloaded update first. If that
/// fails, the computer restarts anyway, on the current version.
pub fn restart(poweroff: bool) -> ExitCode {
    // An apply-live transaction also stages a persistent deployment. Let
    // that deployment boot before asking rpm-ostree to compose another one.
    if let Some(json) = status_json()
        && downloaded(&json).is_some()
    {
        if can_stage_update(&json) {
            install_cached_update(&json);
        } else {
            println!(
                "Keeping the pending deployment. The downloaded update can be applied on a later restart."
            );
        }
    }
    let verb = if poweroff { "poweroff" } else { "reboot" };
    let code = Command::new("systemctl")
        .arg(verb)
        .status()
        .map(|s| s.code().unwrap_or(1))
        .unwrap_or(1);
    if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn can_stage_update(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .is_ok_and(|v| v["deployments"][0]["booted"] == true)
}

fn install_cached_update(json: &str) {
    println!("Installing the update…");
    let signed = serde_json::from_str(json)
        .ok()
        .and_then(|v| crate::image_update::signed_origin(&v))
        .is_some_and(|to| rpm_ostree(&["rebase", "--cache-only", &to]) == 0);
    if !signed && rpm_ostree(&["upgrade", "--cache-only"]) != 0 {
        eprintln!("ferrite: the update couldn't be installed; restarting without it.");
    }
}

/// Where the desktop looks for an update waiting for a restart: the new
/// version's name, or "new" if the image has none. In /run, so it's gone
/// after the restart that installs it.
pub const UPDATE_READY: &str = "/run/ferrite/update-ready";

/// The automatic update: download the newest image (never install or
/// restart), then leave word for the desktop.
pub fn auto_update() -> ExitCode {
    let code = update(false);
    mark_ready();
    code
}

/// Write [`UPDATE_READY`] if an update waits for a restart, remove it if not.
pub fn mark_ready() {
    if !crate::is_root() {
        return;
    }
    match pending_update() {
        Some(v) => {
            let _ = std::fs::create_dir_all("/run/ferrite");
            let _ = std::fs::write(UPDATE_READY, format!("{v}\n"));
        }
        None => {
            let _ = std::fs::remove_file(UPDATE_READY);
        }
    }
}

/// See [`crate::image_update::signed_origin`].
fn signed_origin() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&status_json()?).ok()?;
    crate::image_update::signed_origin(&v)
}

/// `rpm-ostree status --json`.
fn status_json() -> Option<String> {
    Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// A new image already deployed for the next boot.
fn staged_update() -> Option<String> {
    staged_version(&status_json()?)
}

/// An update that the next (`ferrite restart`) restart brings.
pub fn pending_update() -> Option<String> {
    let j = status_json()?;
    staged_version(&j).or_else(|| downloaded(&j))
}

/// Downloaded and not deployed: the container image in the repo, or what
/// rpm-ostree reports for an ostree remote.
fn downloaded(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    crate::image_update::downloaded(&v).or_else(|| downloaded_version(json))
}

/// The base image a deployment is built on (without layered packages).
fn base(d: &serde_json::Value) -> Option<&str> {
    d["base-checksum"].as_str().or(d["checksum"].as_str())
}

/// The version of the system image waiting for the next boot, if any: an
/// update, not just packages added or removed (those apply right away).
fn staged_version(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let deps = v["deployments"].as_array()?;
    let booted = deps.iter().find(|d| d["booted"].as_bool() == Some(true))?;
    let d = deps
        .first()
        .filter(|d| d["booted"].as_bool() != Some(true))?;
    if base(d) == base(booted) {
        return None;
    }
    Some(
        d["version"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("new")
            .to_string(),
    )
}

/// The version of an image `rpm-ostree upgrade --download-only` fetched and
/// that isn't deployed yet.
fn downloaded_version(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let cached = v.get("cached-update").filter(|c| c.is_object())?;
    let deps = v["deployments"].as_array()?;
    let checksum = cached["checksum"].as_str();
    if checksum.is_some() && deps.iter().any(|d| base(d) == checksum) {
        return None;
    }
    Some(
        cached["version"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("new")
            .to_string(),
    )
}

/// Drop all layered packages and removals: back to the plain Ferrite image.
pub fn reset() -> ExitCode {
    if rpm_ostree(&["reset"]) == 0 {
        println!("Back to the plain Ferrite image after the next restart.");
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// A missing request can also be an intentional removal. Never replay it
// without the user choosing the package, especially for local RPMs.
fn previous_requests(v: &serde_json::Value) -> Option<Vec<String>> {
    let deployments = v["deployments"].as_array()?;
    let i = deployments.iter().position(|d| d["booted"] == true)?;
    let current = &deployments[i];
    let os = current["osname"].as_str()?;
    let previous = deployments[i + 1..]
        .iter()
        .find(|d| d["osname"] == os && d["booted"] == false)?;
    let keys = ["requested-packages", "requested-local-packages"];
    let now = list_field(current, &keys);
    Some(
        list_field(previous, &keys)
            .into_iter()
            .filter(|name| !now.contains(name))
            .collect(),
    )
}

pub fn previous() -> ExitCode {
    let Some(missing) = status_json()
        .and_then(|j| serde_json::from_str(&j).ok())
        .and_then(|v| previous_requests(&v))
    else {
        eprintln!("No previous deployment available to compare.");
        return ExitCode::FAILURE;
    };
    if missing.is_empty() {
        println!("No package requests disappeared since the previous deployment.");
    } else {
        println!("Previously requested packages absent from the booted request list:");
        for package in missing {
            println!("  {package}");
        }
        println!(
            "Check each with rpm -q NAME. Use ferrite install NAME for wanted repository packages."
        );
    }
    ExitCode::SUCCESS
}

pub fn list() -> ExitCode {
    let added = layered_packages();
    let removed = removed_base_packages();
    if added.is_empty() && removed.is_empty() {
        println!("No package changes: this is the plain Ferrite image.");
    }
    for p in added {
        println!("+ {p}");
    }
    for p in removed {
        println!("- {p}");
    }
    ExitCode::SUCCESS
}

/// Put the next deployment on the running system (after a removal). Only
/// root may; ferrite-admin does it, and polkit lets administrators run it.
fn apply_live() -> bool {
    let mut cmd = if crate::is_root() {
        let mut c = Command::new("rpm-ostree");
        c.args(["apply-live", "--allow-replacement"]);
        c
    } else {
        let mut c = Command::new("pkexec");
        c.args(["/usr/libexec/ferrite-admin", "apply-live"]);
        c
    };
    cmd.status().is_ok_and(|s| s.success())
}

/// Run rpm-ostree as we are: its daemon asks polkit, which lets
/// administrators at the computer change packages (and shows ferrite-polkit's
/// password dialog for anyone else). Returns the exit code.
fn rpm_ostree(args: &[&str]) -> i32 {
    match Command::new("rpm-ostree").args(args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("ferrite: failed to run rpm-ostree: {e}");
            1
        }
    }
}

fn exec(prog: &str, args: &[String]) -> ExitCode {
    let err = Command::new(prog).args(args).exec();
    eprintln!("ferrite: cannot run {prog}: {err}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    #[test]
    fn protect_pending_packages_and_rollbacks() {
        assert!(super::can_stage_update(
            r#"{"deployments":[{"booted":true},{"booted":false}]}"#
        ));
        assert!(!super::can_stage_update(
            r#"{"deployments":[{"booted":false,"requested-packages":["blender"]},{"booted":true}]}"#
        ));
        assert!(!super::can_stage_update(
            r#"{"deployments":[{"booted":false},{"booted":true}]}"#
        ));
        assert!(!super::can_stage_update("{}"));
    }

    #[test]
    fn compare_previous_requests_ignores_pending_and_other_systems() {
        let v = serde_json::json!({"deployments":[
            {"booted":false,"osname":"fe","requested-packages":["blender"]},
            {"booted":true,"osname":"fe","requested-packages":["audacity"]},
            {"booted":false,"osname":"other","requested-packages":["other"]},
            {"booted":false,"osname":"fe","requested-packages":["blender","audacity","kdenlive"]}
        ]});
        assert_eq!(
            super::previous_requests(&v).unwrap(),
            ["blender", "kdenlive"]
        );
        assert_eq!(super::previous_requests(&serde_json::json!({})), None);
    }

    #[test]
    fn staged() {
        let j = r#"{"deployments":[{"staged":true,"version":"0.3.0","checksum":"b"},{"booted":true,"version":"0.2.0","checksum":"a"}]}"#;
        assert_eq!(super::staged_version(j).as_deref(), Some("0.3.0"));
        // Only a package added on the same image: nothing to restart for.
        let j = r#"{"deployments":[{"staged":true,"checksum":"c","base-checksum":"a"},{"booted":true,"checksum":"a"}]}"#;
        assert_eq!(super::staged_version(j), None);
        assert_eq!(
            super::staged_version(r#"{"deployments":[{"booted":true}]}"#),
            None
        );
    }

    #[test]
    fn downloaded() {
        // Downloaded, not deployed.
        let j = r#"{"cached-update":{"version":"0.3.2","checksum":"n"},"deployments":[{"booted":true,"checksum":"a"}]}"#;
        assert_eq!(super::downloaded_version(j).as_deref(), Some("0.3.2"));
        // Already deployed (staged): not "downloaded" any more.
        let j = r#"{"cached-update":{"version":"0.3.2","checksum":"n"},"deployments":[{"staged":true,"checksum":"x","base-checksum":"n"},{"booted":true,"checksum":"a"}]}"#;
        assert_eq!(super::downloaded_version(j), None);
        // Nothing found by the last check.
        let j = r#"{"cached-update":null,"deployments":[{"booted":true,"checksum":"a"}]}"#;
        assert_eq!(super::downloaded_version(j), None);
    }
}
