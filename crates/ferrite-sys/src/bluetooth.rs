//! Bluetooth through BlueZ: the adapter, devices, pairing, and an agent
//! that asks the user to confirm pairing codes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

use crate::{Props, bus_err, get};

const BLUEZ: &str = "org.bluez";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adapter {
    pub path: String,
    pub powered: bool,
    pub discovering: bool,
    pub name: String,
    /// rfkill has it switched off (airplane mode or a hardware switch).
    pub blocked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub path: String,
    pub address: String,
    pub name: String,
    /// freedesktop icon name: audio-headset, input-mouse, phone…
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
    pub battery: Option<u8>,
    pub rssi: Option<i16>,
}

impl Device {
    pub fn kind(&self) -> &str {
        match self.icon.as_str() {
            i if i.starts_with("audio-head") => "Headset",
            "audio-card" | "audio-speakers" => "Speaker",
            "input-keyboard" => "Keyboard",
            "input-mouse" => "Mouse",
            "input-gaming" => "Game controller",
            "input-tablet" => "Tablet",
            "phone" => "Phone",
            "computer" => "Computer",
            _ => "Device",
        }
    }
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

fn objects(conn: &Connection) -> Result<Objects, String> {
    let r = conn
        .call_method(
            Some(BLUEZ),
            "/",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .map_err(bus_err)?;
    r.body().deserialize().map_err(|e| e.to_string())
}

/// The adapter and the devices it knows. Ok(None): no Bluetooth hardware.
pub fn state() -> Result<Option<(Adapter, Vec<Device>)>, String> {
    let conn = Connection::system().map_err(bus_err)?;
    let objs = objects(&conn)?;
    let Some((apath, a)) = objs
        .iter()
        .find_map(|(p, i)| i.get("org.bluez.Adapter1").map(|a| (p, a)))
    else {
        return Ok(None);
    };
    let adapter = Adapter {
        path: apath.to_string(),
        powered: get(a, "Powered").unwrap_or(false),
        discovering: get(a, "Discovering").unwrap_or(false),
        name: get(a, "Alias").unwrap_or_default(),
        blocked: get::<String>(a, "PowerState").is_some_and(|s| s == "off-blocked"),
    };
    let mut devices: Vec<Device> = objs
        .iter()
        .filter_map(|(p, i)| {
            let d = i.get("org.bluez.Device1")?;
            let name: String = get(d, "Alias")
                .or_else(|| get(d, "Name"))
                .unwrap_or_default();
            let address: String = get(d, "Address").unwrap_or_default();
            // Unnamed devices nearby are noise: their alias is just the address.
            let paired = get(d, "Paired").unwrap_or(false);
            if !paired && (name.is_empty() || name.replace('-', ":") == address) {
                return None;
            }
            Some(Device {
                path: p.to_string(),
                address,
                name,
                icon: get(d, "Icon").unwrap_or_default(),
                paired,
                connected: get(d, "Connected").unwrap_or(false),
                battery: i
                    .get("org.bluez.Battery1")
                    .and_then(|b| get(b, "Percentage")),
                rssi: get(d, "RSSI"),
            })
        })
        .collect();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Some((adapter, devices)))
}

fn set_prop(
    conn: &Connection,
    path: &str,
    iface: &str,
    name: &str,
    v: Value<'_>,
) -> Result<(), String> {
    conn.call_method(
        Some(BLUEZ),
        path,
        Some("org.freedesktop.DBus.Properties"),
        "Set",
        &(iface, name, v),
    )
    .map_err(bus_err)
    .map(|_| ())
}

pub fn set_powered(adapter: &str, on: bool) -> Result<(), String> {
    if on {
        // Undo a soft block (airplane mode); a hardware switch still wins.
        let _ = crate::run(&["rfkill", "unblock", "bluetooth"]);
    }
    let conn = Connection::system().map_err(bus_err)?;
    set_prop(
        &conn,
        adapter,
        "org.bluez.Adapter1",
        "Powered",
        Value::from(on),
    )
}

pub fn set_discovering(adapter: &str, on: bool) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let m = if on {
        "StartDiscovery"
    } else {
        "StopDiscovery"
    };
    conn.call_method(Some(BLUEZ), adapter, Some("org.bluez.Adapter1"), m, &())
        .map_err(bus_err)
        .map(|_| ())
}

fn device_call(path: &str, method: &str) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    conn.call_method(Some(BLUEZ), path, Some("org.bluez.Device1"), method, &())
        .map_err(bus_err)
        .map(|_| ())
}

/// Pair, trust and connect. Blocks until done (the agent may ask the user).
pub fn pair(path: &str) -> Result<(), String> {
    device_call(path, "Pair").map_err(|e| {
        if e.contains("AuthenticationFailed") || e.contains("Rejected") {
            "Pairing was refused.".into()
        } else {
            e
        }
    })?;
    let conn = Connection::system().map_err(bus_err)?;
    let _ = set_prop(
        &conn,
        path,
        "org.bluez.Device1",
        "Trusted",
        Value::from(true),
    );
    let _ = device_call(path, "Connect");
    Ok(())
}

pub fn connect(path: &str) -> Result<(), String> {
    device_call(path, "Connect")
}

pub fn disconnect(path: &str) -> Result<(), String> {
    device_call(path, "Disconnect")
}

/// Forget a paired device.
pub fn remove(adapter: &str, device: &str) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let p = ObjectPath::try_from(device).map_err(|e| e.to_string())?;
    conn.call_method(
        Some(BLUEZ),
        adapter,
        Some("org.bluez.Adapter1"),
        "RemoveDevice",
        &(p,),
    )
    .map_err(bus_err)
    .map(|_| ())
}

// ---------- pairing agent ----------

/// What the agent needs from the user. Answer with `reply` (true = accept).
pub enum AgentRequest {
    /// "Does the other device show this number?"
    Confirm {
        device: String,
        passkey: String,
        reply: Sender<bool>,
    },
    /// "Type this number on the other device."
    Show { device: String, passkey: String },
    /// "Type the PIN shown on the other device." Some(pin) to answer.
    Pin {
        device: String,
        reply: Sender<Option<String>>,
    },
    /// The pairing finished or was cancelled; close any question.
    Done,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

struct Agent {
    tx: Mutex<Sender<AgentRequest>>,
}

impl Agent {
    fn send(&self, r: AgentRequest) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(r);
        }
    }
    fn ask<T>(&self, make: impl FnOnce(Sender<T>) -> AgentRequest) -> Option<T> {
        let (tx, rx): (Sender<T>, Receiver<T>) = channel();
        self.send(make(tx));
        rx.recv_timeout(Duration::from_secs(60)).ok()
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn request_pin_code(&self, device: OwnedObjectPath) -> Result<String, AgentError> {
        self.ask(|reply| AgentRequest::Pin {
            device: device.to_string(),
            reply,
        })
        .flatten()
        .ok_or_else(|| AgentError::Rejected("no".into()))
    }

    fn display_pin_code(&self, device: OwnedObjectPath, pincode: String) {
        self.send(AgentRequest::Show {
            device: device.to_string(),
            passkey: pincode,
        });
    }

    fn request_passkey(&self, device: OwnedObjectPath) -> Result<u32, AgentError> {
        self.ask(|reply| AgentRequest::Pin {
            device: device.to_string(),
            reply,
        })
        .flatten()
        .and_then(|p| p.trim().parse().ok())
        .ok_or_else(|| AgentError::Rejected("no".into()))
    }

    fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, _entered: u16) {
        self.send(AgentRequest::Show {
            device: device.to_string(),
            passkey: format!("{passkey:06}"),
        });
    }

    fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
    ) -> Result<(), AgentError> {
        match self.ask(|reply| AgentRequest::Confirm {
            device: device.to_string(),
            passkey: format!("{passkey:06}"),
            reply,
        }) {
            Some(true) => Ok(()),
            _ => Err(AgentError::Rejected("no".into())),
        }
    }

    fn request_authorization(&self, device: OwnedObjectPath) -> Result<(), AgentError> {
        match self.ask(|reply| AgentRequest::Confirm {
            device: device.to_string(),
            passkey: String::new(),
            reply,
        }) {
            Some(true) => Ok(()),
            _ => Err(AgentError::Rejected("no".into())),
        }
    }

    /// Paired devices may use their services without asking again.
    fn authorize_service(&self, _device: OwnedObjectPath, _uuid: String) {}

    fn cancel(&self) {
        self.send(AgentRequest::Done);
    }
}

/// Keeps the agent registered while alive.
pub struct AgentHandle {
    _conn: Connection,
}

const AGENT_PATH: &str = "/org/ferrite/bluetooth_agent";

pub fn start_agent(tx: Sender<AgentRequest>) -> Result<AgentHandle, String> {
    let conn = zbus::blocking::connection::Builder::system()
        .map_err(bus_err)?
        .serve_at(AGENT_PATH, Agent { tx: Mutex::new(tx) })
        .map_err(bus_err)?
        .build()
        .map_err(bus_err)?;
    let p = ObjectPath::try_from(AGENT_PATH).unwrap();
    conn.call_method(
        Some(BLUEZ),
        "/org/bluez",
        Some("org.bluez.AgentManager1"),
        "RegisterAgent",
        &(&p, "KeyboardDisplay"),
    )
    .map_err(bus_err)?;
    let _ = conn.call_method(
        Some(BLUEZ),
        "/org/bluez",
        Some("org.bluez.AgentManager1"),
        "RequestDefaultAgent",
        &(&p,),
    );
    Ok(AgentHandle { _conn: conn })
}
