//! Getting online, and asking what the newest Ferrite is. All of it on
//! threads: the window never waits for the network.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use ferrite_sys::net::{self, NetDevice, Wifi};

#[derive(Clone, Debug, PartialEq)]
pub enum Latest {
    Unknown,
    /// This installer has it already.
    Here,
    /// A newer version, and how much there is to download.
    Newer(String, u64),
    /// Couldn't ask.
    Unreachable,
}

pub struct Network {
    pub devices: Vec<NetDevice>,
    pub wifi: Vec<Wifi>,
    pub looked: bool,
    /// The network picked from the list, and its password.
    pub picked: Option<String>,
    pub password: String,
    pub error: Option<String>,
    pub latest: Latest,
    scan: Option<Receiver<Result<String, String>>>,
    connect: Option<Receiver<Result<String, String>>>,
    check: Option<Receiver<Latest>>,
    last_scan: Option<Instant>,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            devices: Vec::new(),
            wifi: Vec::new(),
            looked: false,
            picked: None,
            password: String::new(),
            error: None,
            latest: Latest::Unknown,
            scan: None,
            connect: None,
            check: None,
            last_scan: None,
        }
    }
}

fn on_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

/// What came out of a thread; a thread that died counts as `lost`.
fn finished<T>(slot: &mut Option<Receiver<T>>, lost: impl FnOnce() -> T) -> Option<T> {
    let r = match slot.as_ref()?.try_recv() {
        Ok(v) => v,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => lost(),
    };
    *slot = None;
    Some(r)
}

impl Network {
    /// The connection in use, as a sentence's subject.
    pub fn connected(&self) -> Option<String> {
        let up = |kind: &str| {
            self.devices
                .iter()
                .find(|d| d.kind == kind && d.state == "connected")
        };
        if up("ethernet").is_some() {
            return Some("Ethernet".into());
        }
        up("wifi").map(|d| d.connection.clone())
    }

    pub fn connecting(&self) -> bool {
        self.connect.is_some()
    }

    pub fn checking(&self) -> bool {
        self.check.is_some()
    }

    pub fn join(&mut self, ssid: &str) {
        let (ssid, password) = (ssid.to_string(), std::mem::take(&mut self.password));
        self.error = None;
        self.connect = Some(on_thread(move || net::wifi_connect(&ssid, &password)));
    }

    pub fn check_again(&mut self) {
        self.latest = Latest::Unknown;
    }

    /// Call often while the page is open. True: something changed.
    pub fn poll(&mut self, here: &str, image: &str) -> bool {
        let mut changed = false;
        if let Some(r) = finished(&mut self.scan, || Err("The search stopped.".into())) {
            self.looked = true;
            match r {
                Ok(text) => (self.devices, self.wifi) = net::parse_network(&text),
                Err(e) => self.error = Some(e),
            }
            changed = true;
        }
        if let Some(r) = finished(&mut self.connect, || Err("That didn't work.".into())) {
            match r {
                Ok(_) => self.picked = None,
                Err(e) => {
                    // A wrong password often shows up as a network that
                    // "could not be found".
                    self.error = Some(
                        if e.contains("Secrets") || e.contains("activation failed") {
                            "Couldn't connect. Check the password and try again.".into()
                        } else {
                            e
                        },
                    );
                }
            }
            self.last_scan = None;
            changed = true;
        }
        if let Some(r) = finished(&mut self.check, || Latest::Unreachable) {
            self.latest = r;
            changed = true;
        }
        if self.scan.is_none()
            && self.connect.is_none()
            && self
                .last_scan
                .is_none_or(|t| t.elapsed() > Duration::from_secs(6))
        {
            self.last_scan = Some(Instant::now());
            self.scan = Some(on_thread(net::network_scan));
        }
        if self.connected().is_none() {
            if self.latest != Latest::Unknown {
                self.latest = Latest::Unknown;
                changed = true;
            }
        } else if self.latest == Latest::Unknown && self.check.is_none() {
            let (here, image) = (here.to_string(), image.to_string());
            self.check = Some(on_thread(move || latest(&here, &image)));
            changed = true;
        }
        changed
    }
}

fn numbers(version: &str) -> Vec<u32> {
    version.split('.').map_while(|n| n.parse().ok()).collect()
}

/// Ask the registry which version it has.
pub fn latest(here: &str, image: &str) -> Latest {
    let ask = || {
        ferrite_sys::run(&[
            "timeout",
            "40",
            "skopeo",
            "inspect",
            "--no-tags",
            &format!("docker://{image}"),
        ])
    };
    // Right after connecting, names often don't resolve yet.
    let answer = ask().or_else(|_| {
        std::thread::sleep(Duration::from_secs(4));
        ask()
    });
    answer
        .ok()
        .and_then(|text| newer(here, &text))
        .unwrap_or(Latest::Unreachable)
}

fn newer(here: &str, inspect: &str) -> Option<Latest> {
    let v: serde_json::Value = serde_json::from_str(inspect).ok()?;
    let version = v["Labels"]["org.opencontainers.image.version"].as_str()?;
    if numbers(version).is_empty() {
        return None;
    }
    if numbers(version) <= numbers(here) {
        return Some(Latest::Here);
    }
    let size = v["LayersData"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["Size"].as_u64())
        .sum();
    Some(Latest::Newer(version.into(), size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_are_downloaded() {
        let answer = |v: &str| {
            format!(
                r#"{{"Labels":{{"org.opencontainers.image.version":"{v}"}},"LayersData":[{{"Size":1000}},{{"Size":234}}]}}"#
            )
        };
        assert_eq!(newer("0.6.0", &answer("0.6.0")), Some(Latest::Here));
        assert_eq!(newer("0.10.0", &answer("0.9.9")), Some(Latest::Here));
        assert_eq!(
            newer("0.6.0", &answer("0.10.0")),
            Some(Latest::Newer("0.10.0".into(), 1234))
        );
        assert_eq!(newer("0.6.0", "{}"), None);
    }
}
