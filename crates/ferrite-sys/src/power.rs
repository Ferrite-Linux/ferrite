//! Batteries, screen brightness and power profiles.

use std::path::{Path, PathBuf};

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

use crate::bus_err;

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

fn num(p: &Path) -> Option<f64> {
    read(p)?.parse().ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    /// 0..=100
    pub percent: f32,
    pub charging: bool,
    pub full: bool,
    /// Minutes until empty (discharging) or full (charging), when known.
    pub minutes: Option<u32>,
}

/// All system batteries combined (laptops with two count as one); None on a desktop.
pub fn battery() -> Option<Battery> {
    let mut now = 0.0;
    let mut full = 0.0;
    let mut rate = 0.0;
    let mut charging = false;
    let mut all_full = true;
    let mut found = false;
    for e in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let d = e.path();
        if read(&d.join("type")).as_deref() != Some("Battery")
            || read(&d.join("scope")).as_deref() == Some("Device")
        {
            continue;
        }
        found = true;
        let status = read(&d.join("status")).unwrap_or_default();
        charging |= status == "Charging";
        all_full &= status == "Full" || status == "Not charging";
        // energy_* (µWh) or charge_* (µAh): either works for a ratio.
        let (n, f, r) = if d.join("energy_now").exists() {
            (
                num(&d.join("energy_now")),
                num(&d.join("energy_full")),
                num(&d.join("power_now")),
            )
        } else {
            (
                num(&d.join("charge_now")),
                num(&d.join("charge_full")),
                num(&d.join("current_now")),
            )
        };
        match (n, f) {
            (Some(n), Some(f)) if f > 0.0 => {
                now += n;
                full += f;
                rate += r.unwrap_or(0.0).abs();
            }
            _ => {
                let cap = num(&d.join("capacity")).unwrap_or(0.0);
                now += cap;
                full += 100.0;
            }
        }
    }
    if !found || full <= 0.0 {
        return None;
    }
    let percent = (now / full * 100.0).clamp(0.0, 100.0) as f32;
    let minutes = (rate > 0.0 && !all_full).then(|| {
        let hours = if charging {
            (full - now) / rate
        } else {
            now / rate
        };
        (hours * 60.0) as u32
    });
    Some(Battery {
        percent,
        charging,
        full: all_full && !charging,
        minutes: minutes.filter(|m| *m < 48 * 60),
    })
}

/// Plugged in (or no battery at all)?
pub fn on_ac() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") else {
        return true;
    };
    let mut any_mains = false;
    for e in rd.flatten() {
        let d = e.path();
        if read(&d.join("type")).as_deref() == Some("Mains") {
            any_mains = true;
            if read(&d.join("online")).as_deref() == Some("1") {
                return true;
            }
        }
    }
    !any_mains
}

/// The screen's backlight: (device directory, current, max).
fn backlight_dev() -> Option<(PathBuf, f64, f64)> {
    let mut best: Option<(PathBuf, f64, f64, u8)> = None;
    for e in std::fs::read_dir("/sys/class/backlight").ok()?.flatten() {
        let d = e.path();
        let max = num(&d.join("max_brightness"))?;
        let cur = num(&d.join("actual_brightness")).or_else(|| num(&d.join("brightness")))?;
        // Prefer the panel's own controls over firmware ones.
        let rank = match read(&d.join("type")).as_deref() {
            Some("raw") => 3,
            Some("platform") => 2,
            _ => 1,
        };
        if max > 0.0 && best.as_ref().is_none_or(|b| rank > b.3) {
            best = Some((d, cur, max, rank));
        }
    }
    best.map(|(d, c, m, _)| (d, c, m))
}

/// 0.0..=1.0, None without a backlight (desktops, VMs).
pub fn brightness() -> Option<f32> {
    let (_, cur, max) = backlight_dev()?;
    Some((cur / max) as f32)
}

/// Through logind, which lets the active session change it without root.
pub fn set_brightness(v: f32) -> Result<(), String> {
    let (dev, _, max) = backlight_dev().ok_or("This screen's brightness can't be changed here.")?;
    let name = dev
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    // Never all the way to black.
    let value = ((v.clamp(0.0, 1.0) as f64 * max).round() as u32)
        .max((max * 0.01).ceil() as u32)
        .max(1);
    let conn = Connection::system().map_err(bus_err)?;
    conn.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1/session/auto",
        Some("org.freedesktop.login1.Session"),
        "SetBrightness",
        &("backlight", name.as_str(), value),
    )
    .map_err(bus_err)?;
    Ok(())
}

pub fn change_brightness(step: f32) -> Result<(), String> {
    let now = brightness().ok_or("No backlight")?;
    set_brightness(now + step)
}

// ---------- power profiles (power-profiles-daemon / tuned-ppd) ----------

const PP: [(&str, &str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
    ),
    (
        "net.hadess.PowerProfiles",
        "/net/hadess/PowerProfiles",
        "net.hadess.PowerProfiles",
    ),
];

fn pp_get(conn: &Connection, prop: &str) -> Option<(OwnedValue, usize)> {
    for (i, (dest, path, iface)) in PP.iter().enumerate() {
        if let Ok(r) = conn.call_method(
            Some(*dest),
            *path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(*iface, prop),
        ) && let Ok(v) = r.body().deserialize::<OwnedValue>()
        {
            return Some((v, i));
        }
    }
    None
}

/// (active, available) of "power-saver", "balanced", "performance"; None without the service.
pub fn profiles() -> Option<(String, Vec<String>)> {
    let conn = Connection::system().ok()?;
    let (active, _) = pp_get(&conn, "ActiveProfile")?;
    let active = String::try_from(active).ok()?;
    let (list, _) = pp_get(&conn, "Profiles")?;
    let list: Vec<std::collections::HashMap<String, OwnedValue>> = list.try_into().ok()?;
    let mut names: Vec<String> = list
        .iter()
        .filter_map(|p| {
            p.get("Profile")
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        })
        .collect();
    let order = ["power-saver", "balanced", "performance"];
    names.sort_by_key(|n| order.iter().position(|o| o == n).unwrap_or(9));
    Some((active, names))
}

pub fn set_profile(name: &str) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let (_, i) = pp_get(&conn, "ActiveProfile").ok_or("Power profiles aren't available.")?;
    let (dest, path, iface) = PP[i];
    conn.call_method(
        Some(dest),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &(iface, "ActiveProfile", Value::from(name)),
    )
    .map_err(bus_err)?;
    Ok(())
}

pub fn profile_label(name: &str) -> &str {
    match name {
        "power-saver" => "Power saver",
        "balanced" => "Balanced",
        "performance" => "Performance",
        o => o,
    }
}

pub fn suspend() {
    let _ = std::process::Command::new("systemctl")
        .arg("suspend")
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}
