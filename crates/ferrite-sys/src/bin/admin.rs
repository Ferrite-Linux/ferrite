//! ferrite-admin: the root half of parental restrictions. Installed as
//! /usr/libexec/ferrite-admin.
//!
//!   ferrite-admin restrict USER [--minutes N] [--apps a.desktop,b.desktop] [--software]
//!   ferrite-admin unrestrict USER
//!       (run by Settings through pkexec; polkit allows administrators)
//!   ferrite-admin apply-live
//!       (run by Osmium and `ferrite remove` through pkexec after removing a
//!        package: `rpm-ostree apply-live` puts the new deployment on the
//!        running system, and rpm-ostree only lets root do that)
//!   ferrite-admin enable-rpmfusion
//!       (run by Osmium's Drivers page through pkexec: switches on RPM
//!        Fusion's repositories, which the image carries switched off, for
//!        NVIDIA's and Broadcom's drivers)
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

/// `text` with `enabled=1` in the `[section]` (and nothing else changed).
fn enable_section(text: &str, section: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            inside = t == format!("[{section}]");
        }
        if inside && t.replace(' ', "").starts_with("enabled=") {
            out.push_str("enabled=1");
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn main() {
    if !is_root() {
        die("must run as root (through pkexec)");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("apply-live") => {
            let ok = Command::new("rpm-ostree")
                .args(["apply-live", "--allow-replacement"])
                .status()
                .is_ok_and(|s| s.success());
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some("enable-rpmfusion") => {
            let mut found = false;
            for name in [
                "rpmfusion-free",
                "rpmfusion-free-updates",
                "rpmfusion-nonfree",
                "rpmfusion-nonfree-updates",
            ] {
                let path = PathBuf::from(format!("/etc/yum.repos.d/{name}.repo"));
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                found = true;
                write_atomic(&path, &enable_section(&text, name));
            }
            if !found {
                die("RPM Fusion's repositories aren't on this system");
            }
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

#[cfg(test)]
mod tests {
    #[test]
    fn enables_one_section() {
        let repo = "[rpmfusion-free]\nname=RPM Fusion\nenabled=0\n\n[rpmfusion-free-debuginfo]\nenabled=0\n";
        assert_eq!(
            super::enable_section(repo, "rpmfusion-free"),
            "[rpmfusion-free]\nname=RPM Fusion\nenabled=1\n\n[rpmfusion-free-debuginfo]\nenabled=0\n"
        );
    }
}
