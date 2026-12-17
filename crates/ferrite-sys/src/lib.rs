//! The desktop's view of the system services it uses. Everything here is
//! blocking: call it from a worker thread, not from drawing code.
//!
//! - [`audio`] — PipeWire, through `wpctl`
//! - [`power`] — batteries and backlights (sysfs, logind), power profiles
//! - [`net`] — NetworkManager, through `nmcli` (Wi-Fi, VPN, hotspot, proxy)
//! - [`bluetooth`] — BlueZ over D-Bus, with a pairing agent
//! - [`accounts`] — AccountsService (users), plus parental restrictions
//! - [`printers`] — CUPS, through its command-line tools
//! - [`drives`] — udisks2 (auto-mounting removable drives)

pub mod accounts;
pub mod audio;
pub mod bluetooth;
pub mod bootmenu;
pub mod drives;
pub mod net;
pub mod power;
pub mod printers;

use std::collections::HashMap;
use std::process::{Command, Stdio};

use zbus::zvariant::OwnedValue;

/// Run a command; its stdout, or its stderr as the error.
pub fn run(cmd: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("{} isn't available ({e})", cmd[0]))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let err = err.strip_prefix("Error: ").unwrap_or(&err).to_string();
        Err(if err.is_empty() {
            format!("{} failed", cmd[0])
        } else {
            err
        })
    }
}

/// Split one line of `nmcli -t` output (':' separated, '\:' escaped).
pub fn split_terse(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in line.chars() {
        if esc {
            out.last_mut().unwrap().push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == ':' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    out
}

pub(crate) type Props = HashMap<String, OwnedValue>;

pub(crate) fn get<T: TryFrom<OwnedValue>>(p: &Props, key: &str) -> Option<T> {
    p.get(key)?.try_clone().ok()?.try_into().ok()
}

/// A D-Bus error, said plainly.
pub(crate) fn bus_err(e: zbus::Error) -> String {
    let s = e.to_string();
    if s.contains("NotAuthorized") || s.contains("not authorized") || s.contains("AccessDenied") {
        "You're not allowed to do that.".into()
    } else if s.contains("ServiceUnknown") || s.contains("was not provided") {
        "The service for this isn't running.".into()
    } else {
        s.rsplit_once(": ").map(|(_, m)| m.to_string()).unwrap_or(s)
    }
}
