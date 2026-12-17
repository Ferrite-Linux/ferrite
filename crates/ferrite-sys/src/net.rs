//! NetworkManager through `nmcli`: what's connected, Wi-Fi on/off, VPNs,
//! the hotspot, captive portals; and proxy settings.

use std::path::{Path, PathBuf};

use crate::{run, split_terse};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub wifi_enabled: bool,
    pub has_wifi: bool,
    /// "wifi", "ethernet" or "" (nothing connected).
    pub kind: String,
    /// The Wi-Fi network or connection name.
    pub name: String,
    /// 0..=100 for Wi-Fi.
    pub signal: u32,
    pub vpn: Option<String>,
    pub hotspot: bool,
    /// "full", "limited", "portal", "none" or "unknown".
    pub connectivity: String,
}

pub fn status() -> Result<Status, String> {
    let mut s = Status {
        wifi_enabled: run(&["nmcli", "-t", "radio", "wifi"])?.trim() == "enabled",
        ..Default::default()
    };
    for line in run(&["nmcli", "-t", "-f", "TYPE,STATE,CONNECTION", "device"])?.lines() {
        let f = split_terse(line);
        if f.len() < 3 {
            continue;
        }
        if f[0] == "wifi" {
            s.has_wifi = true;
        }
        if f[1] != "connected" {
            continue;
        }
        match f[0].as_str() {
            "wifi" if s.kind != "ethernet" => {
                if f[2] == "Hotspot" {
                    s.hotspot = true;
                    continue;
                }
                s.kind = "wifi".into();
                s.name = f[2].clone();
            }
            "ethernet" => {
                s.kind = "ethernet".into();
                s.name = f[2].clone();
            }
            "wireguard" | "tun" | "vpn" => s.vpn = Some(f[2].clone()),
            _ => {}
        }
    }
    if s.kind == "wifi" {
        for line in run(&[
            "nmcli",
            "-t",
            "-f",
            "ACTIVE,SSID,SIGNAL",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ])
        .unwrap_or_default()
        .lines()
        {
            let f = split_terse(line);
            if f.len() >= 3 && f[0] == "yes" {
                s.name = f[1].clone();
                s.signal = f[2].parse().unwrap_or(0);
            }
        }
    }
    if s.vpn.is_none() {
        for line in run(&[
            "nmcli",
            "-t",
            "-f",
            "TYPE,NAME",
            "connection",
            "show",
            "--active",
        ])
        .unwrap_or_default()
        .lines()
        {
            let f = split_terse(line);
            if f.len() >= 2 && (f[0] == "vpn" || f[0] == "wireguard") {
                s.vpn = Some(f[1].clone());
            }
        }
    }
    s.connectivity = run(&["nmcli", "-t", "networking", "connectivity"])
        .map(|c| c.trim().to_string())
        .unwrap_or_else(|_| "unknown".into());
    Ok(s)
}

pub fn set_wifi(on: bool) -> Result<(), String> {
    run(&["nmcli", "radio", "wifi", if on { "on" } else { "off" }]).map(|_| ())
}

/// Ask NetworkManager to check the internet connection now.
pub fn check_connectivity() -> String {
    run(&["nmcli", "-t", "networking", "connectivity", "check"])
        .map(|c| c.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// The address NetworkManager checks: a captive portal intercepts it, so a
/// browser opened there shows the portal's sign-in page.
pub fn portal_url() -> String {
    std::fs::read_dir("/usr/lib/NetworkManager/conf.d")
        .into_iter()
        .chain(std::fs::read_dir("/etc/NetworkManager/conf.d"))
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .flat_map(|t| t.lines().map(str::to_string).collect::<Vec<_>>())
        .find_map(|l| l.trim().strip_prefix("uri=").map(|u| u.trim().to_string()))
        .unwrap_or_else(|| "http://fedoraproject.org/static/hotspot.txt".into())
}

// ---------- VPN ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Vpn {
    pub name: String,
    pub uuid: String,
    /// "wireguard", "openvpn", "vpn"…
    pub kind: String,
    pub active: bool,
}

pub fn vpns() -> Result<Vec<Vpn>, String> {
    let mut out = Vec::new();
    for line in run(&[
        "nmcli",
        "-t",
        "-f",
        "NAME,UUID,TYPE,ACTIVE",
        "connection",
        "show",
    ])?
    .lines()
    {
        let f = split_terse(line);
        if f.len() < 4 || !(f[2] == "vpn" || f[2] == "wireguard") {
            continue;
        }
        let kind = if f[2] == "vpn" {
            run(&[
                "nmcli",
                "-g",
                "vpn.service-type",
                "connection",
                "show",
                &f[1],
            ])
            .map(|s| s.trim().rsplit('.').next().unwrap_or("vpn").to_string())
            .unwrap_or_else(|_| "vpn".into())
        } else {
            f[2].clone()
        };
        out.push(Vpn {
            name: f[0].clone(),
            uuid: f[1].clone(),
            kind,
            active: f[3] == "yes",
        });
    }
    Ok(out)
}

/// Import a WireGuard `.conf` or an OpenVPN `.ovpn` file.
pub fn import_vpn(file: &Path) -> Result<String, String> {
    let kind = match file
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("conf") => "wireguard",
        Some("ovpn") => "openvpn",
        _ => return Err("Pick a WireGuard (.conf) or OpenVPN (.ovpn) file.".into()),
    };
    let out = run(&[
        "nmcli",
        "connection",
        "import",
        "type",
        kind,
        "file",
        &file.to_string_lossy(),
    ])
    .map_err(|e| {
        if e.contains("plugin") || e.contains("Failed to find VPN plugin") {
            "OpenVPN support isn't installed (NetworkManager-openvpn).".to_string()
        } else {
            e
        }
    })?;
    // WireGuard connections come up as soon as they're imported; leave that to the user.
    Ok(out.trim().to_string())
}

pub fn set_vpn(uuid: &str, up: bool) -> Result<(), String> {
    run(&[
        "nmcli",
        "connection",
        if up { "up" } else { "down" },
        "uuid",
        uuid,
    ])
    .map(|_| ())
}

pub fn delete_connection(uuid: &str) -> Result<(), String> {
    run(&["nmcli", "connection", "delete", "uuid", uuid]).map(|_| ())
}

// ---------- hotspot ----------

pub fn start_hotspot(name: &str, password: &str) -> Result<(), String> {
    if password.chars().count() < 8 {
        return Err("The password needs at least 8 characters.".into());
    }
    run(&[
        "nmcli", "device", "wifi", "hotspot", "con-name", "Hotspot", "ssid", name, "password",
        password,
    ])
    .map(|_| ())
}

pub fn stop_hotspot() -> Result<(), String> {
    run(&["nmcli", "connection", "down", "Hotspot"]).map(|_| ())
}

// ---------- proxy ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proxy {
    pub http: String,
    pub https: String,
    pub no_proxy: String,
}

fn proxy_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("environment.d/90-ferrite-proxy.conf")
}

/// The proxy apps started in new sessions get (systemd's environment.d).
pub fn proxy() -> Proxy {
    let mut p = Proxy::default();
    for line in std::fs::read_to_string(proxy_file())
        .unwrap_or_default()
        .lines()
    {
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim().trim_matches('"').to_string();
            match k.trim() {
                "http_proxy" => p.http = v,
                "https_proxy" => p.https = v,
                "no_proxy" => p.no_proxy = v,
                _ => {}
            }
        }
    }
    p
}

pub fn set_proxy(p: &Proxy) -> Result<(), String> {
    let path = proxy_file();
    if p.http.trim().is_empty() && p.https.trim().is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let mut text = String::from("# Written by Ferrite Settings.\n");
    for (k, v) in [
        ("http_proxy", &p.http),
        ("https_proxy", &p.https),
        ("no_proxy", &p.no_proxy),
    ] {
        let v = v.trim();
        if !v.is_empty() {
            if v.contains(['"', '\n', '$']) {
                return Err("Proxy addresses can't contain quotes or $.".into());
            }
            text.push_str(&format!("{k}=\"{v}\"\n{}=\"{v}\"\n", k.to_uppercase()));
        }
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

// ---------- devices and Wi-Fi networks ----------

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
