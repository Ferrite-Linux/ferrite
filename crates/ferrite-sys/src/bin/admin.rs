//! ferrite-admin: the root half of parental restrictions. Installed as
//! /usr/libexec/ferrite-admin.
//!
//!   ferrite-admin restrict USER [--minutes N] [--apps a.desktop,b.desktop] [--software]
//!   ferrite-admin unrestrict USER
//!       (run by Settings through pkexec; polkit allows administrators)
//!   ferrite-admin live-install PKG...  /  live-remove PKG...
//!       (run by Osmium through pkexec when rpm-ostree can't apply a
//!        package change live, e.g. while an update waits for a restart:
//!        the change is made to the running system with `dnf --transient`;
//!        rpm-ostree has already kept it for the next boot)
//!   ferrite-admin enforce
//!       (run every minute by ferrite-usage.timer: counts the minutes each
//!        restricted user is logged in, and ends sessions past the limit)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use ferrite_sys::accounts::{
    RESTRICTIONS_DIR, Restrictions, USAGE_DIR, restrictions, restrictions_to_toml, today, users,
};

fn die(msg: &str) -> ! {
    eprintln!("ferrite-admin: {msg}");
    std::process::exit(1);
}

/// Whether /usr is writable now (a temporary overlay is on it).
fn usr_writable() -> bool {
    Command::new("test")
        .args(["-w", "/usr"])
        .status()
        .is_ok_and(|s| s.success())
}

/// A package name as dnf takes it, never an option.
fn valid_package(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('-')
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._+:~^".contains(c))
}

fn is_root() -> bool {
    ferrite_sys::accounts::current_uid() == 0
}

/// Only people's accounts that aren't administrators can be restricted.
fn check_user(user: &str) {
    match users().into_iter().find(|u| u.name == user) {
        None => die("no such account"),
        Some(u) if u.admin => die("administrators can't be restricted"),
        Some(_) => {}
    }
}

fn write_atomic(path: &Path, text: &str) {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).unwrap_or_else(|e| die(&e.to_string()));
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, path))
        .unwrap_or_else(|e| die(&e.to_string()));
}

fn main() {
    if !is_root() {
        die("must run as root (through pkexec)");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some(verb @ ("live-install" | "live-remove")) => {
            let pkgs = &args[1..];
            if pkgs.is_empty() || !pkgs.iter().all(|p| valid_package(p)) {
                die("name packages to change");
            }
            let dnf = |transient: bool| {
                let mut cmd = Command::new("/usr/bin/dnf5");
                if verb == "live-install" {
                    cmd.args(["install", "--setopt=install_weak_deps=False"]);
                } else {
                    cmd.arg("remove");
                }
                if transient {
                    cmd.arg("--transient");
                }
                cmd.args(["-y", "--"])
                    .args(pkgs)
                    .status()
                    .is_ok_and(|s| s.success())
            };
            // /usr already writable (`bootc usr-overlay`): dnf refuses
            // --transient there, and doesn't need it.
            let ok = dnf(true) || (usr_writable() && dnf(false));
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("restrict") => {
            let user = args.get(1).unwrap_or_else(|| die("which user?"));
            check_user(user);
            let mut r = Restrictions::default();
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--minutes" => {
                        r.daily_minutes = args
                            .get(i + 1)
                            .and_then(|m| m.parse().ok())
                            .unwrap_or_else(|| die("bad --minutes"));
                        i += 1;
                    }
                    "--apps" => {
                        r.apps = args
                            .get(i + 1)
                            .map(|a| {
                                a.split(',')
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        if r.apps
                            .iter()
                            .any(|a| !a.ends_with(".desktop") || a.contains('/'))
                        {
                            die("apps are desktop file ids");
                        }
                        i += 1;
                    }
                    "--software" => r.software = true,
                    o => die(&format!("unknown option {o}")),
                }
                i += 1;
            }
            write_atomic(
                &PathBuf::from(RESTRICTIONS_DIR).join(format!("{user}.toml")),
                &restrictions_to_toml(&r),
            );
        }
        Some("unrestrict") => {
            let user = args.get(1).unwrap_or_else(|| die("which user?"));
            check_user(user);
            let _ =
                std::fs::remove_file(PathBuf::from(RESTRICTIONS_DIR).join(format!("{user}.toml")));
        }
        Some("enforce") => enforce(),
        _ => die("usage: ferrite-admin restrict|unrestrict|enforce"),
    }
}

/// Users with an active graphical session right now.
fn active_users() -> Vec<String> {
    let out = Command::new("loginctl")
        .args(["list-sessions", "--no-legend", "-o", "json"])
        .output()
        .ok();
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    // Avoid a JSON dependency: pull "user":"name" pairs out of objects with "state":"active".
    text.split('}')
        .filter(|o| o.contains("\"state\":\"active\""))
        .filter_map(|o| {
            o.split("\"user\":\"")
                .nth(1)
                .and_then(|r| r.split('"').next())
                .map(str::to_string)
        })
        .collect()
}

fn enforce() {
    let active = active_users();
    let day = today();
    for u in users() {
        let Some(r) = restrictions(&u.name) else {
            continue;
        };
        if r.daily_minutes == 0 || !active.contains(&u.name) {
            continue;
        }
        let path = PathBuf::from(USAGE_DIR).join(format!("{}.toml", u.name));
        let mut map: BTreeMap<String, u32> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        // Only the last week is kept.
        while map.len() > 7 {
            let first = map.keys().next().cloned().unwrap();
            map.remove(&first);
        }
        let used = map.entry(day.clone()).or_insert(0);
        *used += 1;
        let used = *used;
        write_atomic(&path, &toml::to_string(&map).unwrap_or_default());
        // The desktop warns ahead; at the limit (plus a minute's grace) the session ends.
        if used > r.daily_minutes {
            let _ = Command::new("loginctl")
                .args(["terminate-user", &u.name])
                .status();
        }
    }
}
