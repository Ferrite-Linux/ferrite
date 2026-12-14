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

#[derive(Clone, Debug)]
pub struct NetDevice {
    pub device: String,
    pub kind: String,
    pub state: String,
    pub connection: String,
}

impl NetDevice {
    pub fn kind_label(&self) -> &str {
        match self.kind.as_str() {
            "ethernet" => "Wired",
            "wifi" => "Wi-Fi",
            other => other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Wifi {
    pub ssid: String,
    pub signal: u32,
    pub secure: bool,
    pub in_use: bool,
}

/// nmcli's terse output separates fields with ':' and escapes ':' as '\:'.
fn split_terse(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut esc = false;
    for c in line.chars() {
        if esc {
            fields.last_mut().unwrap().push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == ':' {
            fields.push(String::new());
        } else {
            fields.last_mut().unwrap().push(c);
        }
    }
    fields
}

pub fn network_scan() -> Result<String, String> {
    let devices = run(&[
        "nmcli",
        "-t",
        "-f",
        "DEVICE,TYPE,STATE,CONNECTION",
        "device",
    ])
    .map_err(|_| "NetworkManager isn't available.".to_string())?;
    let wifi = run(&[
        "nmcli",
        "-t",
        "-f",
        "IN-USE,SSID,SIGNAL,SECURITY",
        "device",
        "wifi",
        "list",
    ])
    .unwrap_or_default();
    Ok(format!("{devices}\n--\n{wifi}"))
}

pub fn parse_network(text: &str) -> (Vec<NetDevice>, Vec<Wifi>) {
    let (dev, wifi) = text.split_once("\n--\n").unwrap_or((text, ""));
    let devices = dev
        .lines()
        .map(split_terse)
        .filter(|f| f.len() >= 4 && f[1] != "loopback" && !f[1].is_empty())
        .map(|f| NetDevice {
            device: f[0].clone(),
            kind: f[1].clone(),
            state: f[2].clone(),
            connection: f[3].clone(),
        })
        .collect();
    let mut nets: Vec<Wifi> = Vec::new();
    for f in wifi.lines().map(split_terse).filter(|f| f.len() >= 4) {
        if f[1].is_empty() {
            continue;
        }
        let w = Wifi {
            ssid: f[1].clone(),
            signal: f[2].parse().unwrap_or(0),
            secure: !f[3].is_empty() && f[3] != "--",
            in_use: f[0] == "*",
        };
        match nets.iter_mut().find(|n| n.ssid == w.ssid) {
            Some(n) if n.signal < w.signal => *n = w,
            Some(_) => {}
            None => nets.push(w),
        }
    }
    nets.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal.cmp(&a.signal)));
    (devices, nets)
}

pub fn wifi_connect(ssid: &str, password: &str) -> Result<String, String> {
    let mut cmd = vec!["nmcli", "device", "wifi", "connect", ssid];
    if !password.is_empty() {
        cmd.extend(["password", password]);
    }
    run(&cmd).map(|_| format!("Connected to {ssid}."))
}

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
