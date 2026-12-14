//! Removable drives: notice when one is plugged in and mount it, the way
//! people expect a USB stick to just show up.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

use crate::{Props, bus_err, get};

const UDISKS: &str = "org.freedesktop.UDisks2";

#[derive(Clone, Debug)]
pub struct Mounted {
    pub label: String,
    pub mount_point: String,
    /// The drive's object path, to eject it.
    pub drive: String,
}

/// Call `f` for every filesystem on a removable drive that gets plugged
/// in, after mounting it. Runs until the bus goes away; use a thread.
pub fn watch(mut f: impl FnMut(Result<Mounted, String>)) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        UDISKS,
        "/org/freedesktop/UDisks2",
        "org.freedesktop.DBus.ObjectManager",
    )
    .map_err(bus_err)?;
    let signals = proxy.receive_signal("InterfacesAdded").map_err(bus_err)?;
    for msg in signals {
        let Ok((path, ifaces)) = msg
            .body()
            .deserialize::<(OwnedObjectPath, HashMap<String, Props>)>()
        else {
            continue;
        };
        let (Some(block), true) = (
            ifaces.get("org.freedesktop.UDisks2.Block"),
            ifaces.contains_key("org.freedesktop.UDisks2.Filesystem"),
        ) else {
            continue;
        };
        if get::<bool>(block, "HintIgnore").unwrap_or(false)
            || !get::<bool>(block, "HintAuto").unwrap_or(true)
            || get::<bool>(block, "HintSystem").unwrap_or(true)
        {
            continue;
        }
        let Some(drive) = get::<OwnedObjectPath>(block, "Drive").filter(|d| d.as_str() != "/")
        else {
            continue;
        };
        let removable = conn
            .call_method(
                Some(UDISKS),
                drive.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &("org.freedesktop.UDisks2.Drive",),
            )
            .ok()
            .and_then(|r| r.body().deserialize::<Props>().ok())
            .is_some_and(|d| {
                get::<bool>(&d, "Removable").unwrap_or(false)
                    || get::<String>(&d, "ConnectionBus").is_some_and(|b| b == "usb" || b == "sdio")
            });
        if !removable {
            continue;
        }
        let label: String = get(block, "IdLabel")
            .filter(|l: &String| !l.is_empty())
            .unwrap_or_else(|| {
                let size: u64 = get(block, "Size").unwrap_or(0);
                format!("{:.0} GB drive", size as f64 / 1e9)
            });
        // Give udev a moment; the filesystem may still be settling.
        std::thread::sleep(std::time::Duration::from_millis(400));
        let opts: HashMap<&str, Value> = HashMap::new();
        let r = conn
            .call_method(
                Some(UDISKS),
                path.as_str(),
                Some("org.freedesktop.UDisks2.Filesystem"),
                "Mount",
                &(opts,),
            )
            .map_err(bus_err)
            .and_then(|m| m.body().deserialize::<String>().map_err(|e| e.to_string()));
        f(match r {
            Ok(mount_point) => Ok(Mounted {
                label,
                mount_point,
                drive: drive.to_string(),
            }),
            Err(e) if e.contains("AlreadyMounted") => continue,
            Err(e) => Err(format!("{label} couldn't be opened: {e}")),
        });
    }
    Ok(())
}

/// Unmount everything on `drive`, then power it off so it can be pulled out.
pub fn eject(drive: &str) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let r = conn
        .call_method(
            Some(UDISKS),
            "/org/freedesktop/UDisks2",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .map_err(bus_err)?;
    let objs: HashMap<OwnedObjectPath, HashMap<String, Props>> =
        r.body().deserialize().map_err(|e| e.to_string())?;
    for (path, ifaces) in &objs {
        let (Some(b), Some(fs)) = (
            ifaces.get("org.freedesktop.UDisks2.Block"),
            ifaces.get("org.freedesktop.UDisks2.Filesystem"),
        ) else {
            continue;
        };
        if get::<OwnedObjectPath>(b, "Drive").is_none_or(|d| d.as_str() != drive) {
            continue;
        }
        if get::<Vec<Vec<u8>>>(fs, "MountPoints").is_some_and(|m| !m.is_empty()) {
            let opts: HashMap<&str, Value> = HashMap::new();
            conn.call_method(
                Some(UDISKS),
                path.as_str(),
                Some("org.freedesktop.UDisks2.Filesystem"),
                "Unmount",
                &(opts,),
            )
            .map_err(|e| {
                let s = bus_err(e);
                if s.contains("busy") {
                    "Something is still using the drive. Close its files and try again.".into()
                } else {
                    s
                }
            })?;
        }
    }
    let opts: HashMap<&str, Value> = HashMap::new();
    let r = conn.call_method(
        Some(UDISKS),
        drive,
        Some("org.freedesktop.UDisks2.Drive"),
        "PowerOff",
        &(opts,),
    );
    if r.is_err() {
        let opts: HashMap<&str, Value> = HashMap::new();
        let _ = conn.call_method(
            Some(UDISKS),
            drive,
            Some("org.freedesktop.UDisks2.Drive"),
            "Eject",
            &(opts,),
        );
    }
    Ok(())
}
