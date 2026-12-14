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
    let mut args = vec![
        "install",
        "--idempotent",
        "--allow-inactive",
        "--apply-live",
    ];
    if yes {
        args.push("--assumeyes");
    }
    args.extend_from_slice(pkgs);
    // With an update waiting, rpm-ostree can't change the running system
    // (the next boot has a different base): keep the package for the next
    // boot, and put it on the running system with dnf.
    if !update_waiting() && run_root("rpm-ostree", &args) == 0 {
        println!("Installed: {} (ready to use now).", pkgs.join(", "));
        return ExitCode::SUCCESS;
    }
    let staged = run_root(
        "rpm-ostree",
        &[
            &["install", "--idempotent", "--allow-inactive", "--assumeyes"][..],
            pkgs,
        ]
        .concat(),
    );
    if staged != 0 {
        return ExitCode::FAILURE;
    }
    if live_change("install", pkgs) {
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
        ok &= run_root("rpm-ostree", &[&["uninstall"][..], &ours].concat()) == 0;
    }
    if !base.is_empty() {
        println!(
            "{} came with Ferrite itself: hiding it from the next boot (`ferrite reset` undoes this).",
            base.join(", ")
        );
        ok &= run_root("rpm-ostree", &[&["override", "remove"][..], &base].concat()) == 0;
    }
    if !ok {
        return ExitCode::FAILURE;
    }
    if live_change("remove", pkgs) {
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

fn has_local_changes() -> bool {
    default_deployment().is_some_and(|d| {
        !list_field(
            &d,
            &[
                "requested-packages",
                "requested-local-packages",
                "requested-base-removals",
                "requested-base-local-replacements",
            ],
        )
        .is_empty()
    })
}

/// System update. bootc can't upgrade a deployment that has layered packages,
/// rpm-ostree can (and re-applies the layers on the new image).
pub fn update(apply: bool) -> ExitCode {
    let code = if has_local_changes() {
        let mut args = vec!["upgrade"];
        if apply {
            args.push("--reboot");
        }
        run_root("rpm-ostree", &args)
    } else {
        let mut args = vec!["upgrade"];
        if apply {
            args.push("--apply");
        }
        run_root("bootc", &args)
    };
    if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(code.clamp(1, 255) as u8)
    }
}

/// Where the desktop looks for a staged update: the new version's name, or
/// "new" if the image has none. In /run, so it's gone after the restart that
/// starts the update.
pub const UPDATE_READY: &str = "/run/ferrite/update-ready";

/// The automatic update: download and stage the newest image (never
/// restart), then leave word for the desktop.
pub fn auto_update() -> ExitCode {
    let code = update(false);
    mark_staged();
    code
}

/// Write [`UPDATE_READY`] if an update is staged, remove it if not.
pub fn mark_staged() {
    if !crate::is_root() {
        return;
    }
    let staged = Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| staged_version(&String::from_utf8_lossy(&o.stdout)));
    match staged {
        Some(v) => {
            let _ = std::fs::create_dir_all("/run/ferrite");
            let _ = std::fs::write(UPDATE_READY, format!("{v}\n"));
        }
        None => {
            let _ = std::fs::remove_file(UPDATE_READY);
        }
    }
}

/// Make an install or removal (already kept for the next boot) on the
/// running system too, with dnf in a throwaway layer over /usr.
fn live_change(verb: &str, pkgs: &[&str]) -> bool {
    let mut args = vec![verb, "--transient", "-y"];
    if verb == "install" {
        args.push("--setopt=install_weak_deps=False");
    }
    args.push("--");
    args.extend_from_slice(pkgs);
    if run_root(DNF5, &args) == 0 {
        return true;
    }
    // /usr already writable (`bootc usr-overlay`): dnf refuses --transient
    // there, and doesn't need it.
    args.retain(|a| *a != "--transient");
    run_root("test", &["-w", "/usr"]) == 0 && run_root(DNF5, &args) == 0
}

/// Whether a new system image waits for the next boot.
fn update_waiting() -> bool {
    Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .ok()
        .and_then(|o| staged_version(&String::from_utf8_lossy(&o.stdout)))
        .is_some()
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

/// Drop all layered packages and removals: back to the plain Ferrite image.
pub fn reset() -> ExitCode {
    if run_root("rpm-ostree", &["reset"]) == 0 {
        println!("Back to the plain Ferrite image after the next restart.");
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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

/// Run as root (through sudo when needed); returns the exit code.
pub fn run_root(prog: &str, args: &[&str]) -> i32 {
    let mut cmd = if crate::is_root() {
        Command::new(prog)
    } else {
        let mut c = Command::new("sudo");
        c.arg(prog);
        c
    };
    match cmd.args(args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("ferrite: failed to run {prog}: {e}");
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
}
