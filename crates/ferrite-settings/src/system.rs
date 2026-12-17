//! The system side of Settings: commands (nmcli, timedatectl, localectl)
//! and facts about the machine.

use std::process::{Command, Stdio};

fn run(cmd: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", cmd[0]))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("{} failed", cmd[0])
        } else {
            err
        })
    }
}

/// Start a program and forget about it.
pub fn spawn(cmd: &[&str]) {
    if let Ok(mut c) = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || c.wait());
    }
}

// ---------- keyboard ----------

pub fn layout_exists(layout: &str) -> bool {
    let first = layout.split(',').next().unwrap_or("");
    !first.is_empty()
        && std::path::Path::new("/usr/share/X11/xkb/symbols")
            .join(first)
            .exists()
}

// ---------- network ----------

pub use ferrite_sys::net::{NetDevice, Wifi, network_scan, parse_network, wifi_connect};

// ---------- time ----------

pub fn timezones() -> Vec<String> {
    run(&["timedatectl", "list-timezones"])
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn timezone() -> String {
    run(&["timedatectl", "show", "-p", "Timezone", "--value"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "UTC".into())
}

pub fn ntp() -> bool {
    run(&["timedatectl", "show", "-p", "NTP", "--value"]).is_ok_and(|s| s.trim() == "yes")
}

pub fn set_timezone(zone: &str) -> Result<String, String> {
    run(&["timedatectl", "set-timezone", zone]).map(|_| format!("Time zone set to {zone}."))
}

pub fn set_ntp(on: bool) -> Result<String, String> {
    run(&["timedatectl", "set-ntp", if on { "true" } else { "false" }]).map(|_| {
        if on {
            "The time is set automatically.".into()
        } else {
            "Automatic time is off.".into()
        }
    })
}

// ---------- about ----------

pub fn os_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_string())
        })
        .unwrap_or_else(|| "Ferrite".into())
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn gib(kib: u64) -> String {
    format!("{:.1} GB", kib as f64 / 1024.0 / 1024.0 * 1.073_741_824)
}

/// Facts that are quick to read.
pub fn about_quick() -> Vec<(String, String)> {
    let mut v = Vec::new();
    v.push(("Computer name".into(), read("/proc/sys/kernel/hostname")));
    v.push((
        "Kernel".into(),
        format!("Linux {}", read("/proc/sys/kernel/osrelease")),
    ));
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let model = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("model name"))
                .map(|m| m.trim_start_matches([' ', '\t', ':']).to_string())
        })
        .or_else(|| {
            run(&["lscpu"]).ok().and_then(|s| {
                s.lines()
                    .find_map(|l| l.trim().strip_prefix("Model name:"))
                    .map(|m| m.trim().to_string())
            })
        })
        .unwrap_or_else(|| std::env::consts::ARCH.into());
    v.push((
        "Processor".into(),
        format!("{model} × {cpus} ({})", std::env::consts::ARCH),
    ));
    let mem = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("MemTotal:"))
                .and_then(|m| m.trim().trim_end_matches(" kB").trim().parse::<u64>().ok())
        })
        .map(gib)
        .unwrap_or_default();
    v.push(("Memory".into(), mem));
    v
}

/// Facts that take a moment (disk, image, packages), as "key\tvalue" lines.
pub fn about_slow() -> Result<String, String> {
    let mut out = String::new();
    if let Ok(df) = run(&["df", "-k", "--output=size,avail", "/var"])
        && let Some(line) = df.lines().nth(1)
    {
        let n: Vec<u64> = line
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        if n.len() == 2 {
            out += &format!("Disk\t{} free of {}\n", gib(n[1]), gib(n[0]));
        }
    }
    if let Ok(status) = run(&["rpm-ostree", "status", "--json", "--booted"])
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&status)
        && let Some(d) = v["deployments"].as_array().and_then(|d| d.first())
    {
        if let Some(img) = d["container-image-reference"].as_str() {
            let img = img.rsplit(':').nth(1).map(|_| img).unwrap_or(img);
            out += &format!(
                "Image\t{}\n",
                img.trim_start_matches("ostree-unverified-registry:")
            );
        }
        let pkgs: Vec<&str> = d["requested-packages"]
            .as_array()
            .map(|a| a.iter().filter_map(|p| p.as_str()).collect())
            .unwrap_or_default();
        out += &format!(
            "Added packages\t{}\n",
            if pkgs.is_empty() {
                "none".to_string()
            } else {
                pkgs.join(", ")
            }
        );
    }
    Ok(out)
}

/// This computer's name.
pub fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ferrite".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmcli_terse_output() {
        let text = "eth0:ethernet:connected:Wired connection 1\nlo:loopback:connected (externally):lo\n--\n*:Home\\:Net:80:WPA2\n :Cafe:40:\n :Home\\:Net:30:WPA2\n";
        let (d, w) = parse_network(text);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].connection, "Wired connection 1");
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].ssid, "Home:Net");
        assert!(w[0].in_use && w[0].secure);
        assert!(!w[1].secure);
    }
}
