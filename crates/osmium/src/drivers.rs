//! The Drivers page's data: every device in the computer (from sysfs), the
//! driver running it, and what Ferrite can still add. Linux carries the
//! drivers for nearly all hardware itself; the exceptions it can fix are
//! NVIDIA's graphics driver and Broadcom's Wi-Fi driver (RPM Fusion), Intel's
//! video decoder, firmware a device asked for that isn't installed, and
//! firmware updates from the device makers (fwupd).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Graphics,
    Network,
    Wireless,
    Bluetooth,
    Audio,
    Camera,
    Input,
    Storage,
    Printer,
    Usb,
    Other,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Graphics => "Graphics",
            Kind::Network => "Wired network",
            Kind::Wireless => "Wi-Fi",
            Kind::Bluetooth => "Bluetooth",
            Kind::Audio => "Sound",
            Kind::Camera => "Cameras",
            Kind::Input => "Keyboards, mice and touchpads",
            Kind::Storage => "Storage",
            Kind::Printer => "Printers and scanners",
            Kind::Usb => "USB and other connections",
            Kind::Other => "Other devices",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Device {
    pub kind: Kind,
    pub name: String,
    pub vendor: String,
    /// The kernel driver bound to it, if any.
    pub driver: Option<String>,
    vendor_id: u16,
    class: u32,
}

/// Something Ferrite can install for this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    /// NVIDIA's own driver (RPM Fusion); `gpu` names the card.
    Nvidia { gpu: String },
    /// Broadcom's `wl` Wi-Fi driver (RPM Fusion), for a card with no driver.
    BroadcomWifi { card: String },
    /// Intel's VA-API driver: video decoding on the GPU.
    IntelVideo { gpu: String },
    /// A firmware file a driver asked for, from a package not installed.
    Firmware { package: String, file: String },
}

impl Fix {
    pub fn key(&self) -> String {
        match self {
            Fix::Nvidia { .. } => "nvidia".into(),
            Fix::BroadcomWifi { .. } => "broadcom-wl".into(),
            Fix::IntelVideo { .. } => "intel-video".into(),
            Fix::Firmware { package, .. } => package.clone(),
        }
    }

    /// Its heading on the page.
    pub fn title(&self) -> &'static str {
        match self {
            Fix::Nvidia { .. } => "NVIDIA graphics driver",
            Fix::BroadcomWifi { .. } => "Broadcom Wi-Fi driver",
            Fix::IntelVideo { .. } => "Intel video acceleration",
            Fix::Firmware { .. } => "Missing firmware",
        }
    }

    /// How a sentence names it: "Installing the NVIDIA graphics driver".
    pub fn the(&self) -> String {
        match self {
            Fix::IntelVideo { .. } => "Intel video acceleration".into(),
            Fix::Firmware { package, .. } => format!("the firmware in {package}"),
            f => format!("the {}", f.title()),
        }
    }

    /// Packages, and whether they come from RPM Fusion.
    pub fn packages(&self) -> (Vec<&str>, bool) {
        match self {
            Fix::Nvidia { .. } => (vec!["akmod-nvidia", "xorg-x11-drv-nvidia-cuda"], true),
            Fix::BroadcomWifi { .. } => (vec!["broadcom-wl"], true),
            Fix::IntelVideo { .. } => (vec!["libva-intel-media-driver"], false),
            Fix::Firmware { package, .. } => (vec![package.as_str()], false),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub devices: Vec<Device>,
    pub fixes: Vec<Fix>,
    /// Devices with newer firmware from their makers (fwupd).
    pub firmware_updates: Vec<String>,
    pub secure_boot: bool,
}

pub fn scan() -> Scan {
    let mut devices = pci();
    devices.extend(usb());
    devices.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    let installed = |p: &str| {
        Command::new("rpm")
            .args(["-q", "--quiet", p])
            .status()
            .is_ok_and(|s| s.success())
    };
    let mut fixes = fixes_for(&devices, &installed);
    for (package, file) in missing_firmware(&kernel_log()) {
        if !installed(&package) && !fixes.iter().any(|f| f.key() == package) {
            fixes.push(Fix::Firmware { package, file });
        }
    }
    Scan {
        devices,
        fixes,
        firmware_updates: firmware_updates(),
        secure_boot: Command::new("mokutil")
            .arg("--sb-state")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("SecureBoot enabled")),
    }
}

fn fixes_for(devices: &[Device], installed: &dyn Fn(&str) -> bool) -> Vec<Fix> {
    let mut fixes = Vec::new();
    let gpu = |vendor: u16| {
        devices
            .iter()
            .find(|d| d.vendor_id == vendor && d.class >> 16 == 0x03)
    };
    if let Some(d) = gpu(0x10de)
        && !installed("akmod-nvidia")
    {
        fixes.push(Fix::Nvidia {
            gpu: d.name.clone(),
        });
    }
    if let Some(d) = devices
        .iter()
        .find(|d| d.vendor_id == 0x14e4 && d.class >> 8 == 0x0280 && d.driver.is_none())
        && !installed("broadcom-wl")
    {
        fixes.push(Fix::BroadcomWifi {
            card: d.name.clone(),
        });
    }
    if let Some(d) = gpu(0x8086)
        && !installed("libva-intel-media-driver")
        && !installed("intel-media-driver")
    {
        fixes.push(Fix::IntelVideo {
            gpu: d.name.clone(),
        });
    }
    fixes
}

// ---------- devices ----------

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn hex(p: &Path) -> Option<u32> {
    u32::from_str_radix(read(p)?.trim_start_matches("0x"), 16).ok()
}

fn driver(dev: &Path) -> Option<String> {
    std::fs::read_link(dev.join("driver"))
        .ok()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

fn pci() -> Vec<Device> {
    let Ok(dir) = std::fs::read_dir("/sys/bus/pci/devices") else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    for e in dir.flatten() {
        let p = e.path();
        let (Some(v), Some(d), Some(class)) = (
            hex(&p.join("vendor")),
            hex(&p.join("device")),
            hex(&p.join("class")),
        ) else {
            continue;
        };
        // Bridges, the chipset's own parts and processors: not things anyone
        // installs a driver for.
        if matches!(class >> 16, 0x06 | 0x08 | 0x0b | 0x11 | 0x12 | 0x13) {
            continue;
        }
        raw.push((v as u16, d as u16, class, driver(&p)));
    }
    let names = Ids::load("/usr/share/hwdata/pci.ids", raw.iter().map(|r| (r.0, r.1)));
    raw.into_iter()
        .map(|(v, d, class, driver)| Device {
            kind: pci_kind(class),
            name: names.device(v, d),
            vendor: names.vendor(v),
            driver,
            vendor_id: v,
            class,
        })
        .collect()
}

fn pci_kind(class: u32) -> Kind {
    match (class >> 16, (class >> 8) & 0xff) {
        (0x03, _) => Kind::Graphics,
        // "Other network controller": what Wi-Fi cards say they are.
        (0x02, 0x80) => Kind::Wireless,
        (0x02, _) => Kind::Network,
        (0x0d, 0x11) => Kind::Bluetooth,
        (0x0d, _) => Kind::Wireless,
        (0x04, 0x00) | (0x04, 0x80) => Kind::Camera,
        (0x04, _) => Kind::Audio,
        (0x01, _) => Kind::Storage,
        (0x09, _) => Kind::Input,
        (0x0c, _) => Kind::Usb,
        _ => Kind::Other,
    }
}

fn usb() -> Vec<Device> {
    let base = Path::new("/sys/bus/usb/devices");
    let Ok(dir) = std::fs::read_dir(base) else {
        return Vec::new();
    };
    let entries: Vec<String> = dir
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let mut raw = Vec::new();
    for name in entries
        .iter()
        .filter(|n| !n.contains(':') && !n.starts_with("usb"))
    {
        let p = base.join(name);
        let (Some(v), Some(d)) = (hex(&p.join("idVendor")), hex(&p.join("idProduct"))) else {
            continue;
        };
        if hex(&p.join("bDeviceClass")) == Some(0x09) {
            continue; // hubs
        }
        // What it is and who drives it: from its interfaces.
        let mut class = None;
        let mut drv = None;
        for i in entries
            .iter()
            .filter(|n| n.starts_with(&format!("{name}:")))
        {
            let ip = base.join(i);
            let c = hex(&ip.join("bInterfaceClass"));
            if class.is_none() || class == Some(0xff) {
                class = c;
            }
            if drv.is_none() {
                drv = driver(&ip);
            }
        }
        raw.push((
            v as u16,
            d as u16,
            class.unwrap_or(0),
            drv,
            read(&p.join("product")),
            read(&p.join("manufacturer")),
        ));
    }
    let names = Ids::load("/usr/share/hwdata/usb.ids", raw.iter().map(|r| (r.0, r.1)));
    raw.into_iter()
        .map(|(v, d, class, driver, product, maker)| Device {
            kind: match class {
                0x01 => Kind::Audio,
                0x03 => Kind::Input,
                0x06 | 0x07 => Kind::Printer,
                0x08 => Kind::Storage,
                0x0e => Kind::Camera,
                0xe0 => Kind::Bluetooth,
                0x02 | 0x0a => Kind::Network,
                _ => Kind::Usb,
            },
            name: product.unwrap_or_else(|| names.device(v, d)),
            vendor: maker.unwrap_or_else(|| names.vendor(v)),
            driver,
            vendor_id: v,
            class: class << 16,
        })
        .collect()
}

/// Names from hwdata's pci.ids / usb.ids, for just the IDs asked for.
struct Ids {
    vendors: HashMap<u16, String>,
    devices: HashMap<(u16, u16), String>,
}

impl Ids {
    fn load(path: &str, want: impl Iterator<Item = (u16, u16)>) -> Self {
        let want: HashSet<(u16, u16)> = want.collect();
        Self::parse(&std::fs::read_to_string(path).unwrap_or_default(), &want)
    }

    fn parse(text: &str, want: &HashSet<(u16, u16)>) -> Self {
        let vendors_wanted: HashSet<u16> = want.iter().map(|w| w.0).collect();
        let mut vendors = HashMap::new();
        let mut devices = HashMap::new();
        let mut current = None;
        for line in text.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            // The device class lists come after the vendors.
            if line.starts_with("C ") {
                break;
            }
            if let Some(rest) = line.strip_prefix('\t') {
                if rest.starts_with('\t') {
                    continue; // subsystems
                }
                let Some(v) = current else { continue };
                if let Some((id, name)) = split_id(rest)
                    && want.contains(&(v, id))
                {
                    devices.insert((v, id), name.to_string());
                }
            } else if let Some((id, name)) = split_id(line) {
                current = vendors_wanted.contains(&id).then_some(id);
                if current.is_some() {
                    vendors.insert(id, name.to_string());
                }
            }
        }
        Ids { vendors, devices }
    }

    fn vendor(&self, v: u16) -> String {
        self.vendors
            .get(&v)
            .map(|n| short_vendor(n))
            .unwrap_or_else(|| format!("Vendor {v:04x}"))
    }

    fn device(&self, v: u16, d: u16) -> String {
        match self.devices.get(&(v, d)) {
            // "GA106 [GeForce RTX 3060]": the name people know is in brackets.
            Some(n) => match (n.find('['), n.rfind(']')) {
                (Some(a), Some(b)) if b > a + 1 => n[a + 1..b].to_string(),
                _ => n.clone(),
            },
            None => format!("Device {v:04x}:{d:04x}"),
        }
    }
}

fn split_id(s: &str) -> Option<(u16, &str)> {
    let (id, name) = s.split_once("  ")?;
    Some((u16::from_str_radix(id.trim(), 16).ok()?, name.trim()))
}

fn short_vendor(n: &str) -> String {
    // "Advanced Micro Devices, Inc. [AMD/ATI]" → "AMD/ATI"
    if let (Some(a), Some(b)) = (n.find('['), n.rfind(']'))
        && b > a + 1
    {
        return n[a + 1..b].to_string();
    }
    let mut s = n.to_string();
    for suffix in [
        " Corporation",
        " Corp.",
        ", Inc.",
        " Inc.",
        " Co., Ltd.",
        " Co., Ltd",
        " Semiconductor",
        " Technology",
        " Ltd.",
    ] {
        if let Some(t) = s.strip_suffix(suffix) {
            s = t.to_string();
        }
    }
    s
}

// ---------- firmware ----------

fn kernel_log() -> String {
    // Administrators (wheel) may read the system journal.
    Command::new("journalctl")
        .args([
            "-k",
            "-b",
            "-o",
            "cat",
            "--no-pager",
            "-g",
            "Direct firmware load|firmware: failed to load",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// (package, file) for firmware the kernel asked for and didn't find, when
/// the file is one a Fedora package ships. Drivers also try newer versions
/// that don't exist yet; those are dropped later, because the package
/// that would have them is then already installed.
fn missing_firmware(log: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in log.lines() {
        let file = if let Some(i) = line.find("Direct firmware load for ") {
            let rest = &line[i + "Direct firmware load for ".len()..];
            rest.split(" failed").next()
        } else if let Some(i) = line.find("firmware: failed to load ") {
            let rest = &line[i + "firmware: failed to load ".len()..];
            rest.split(" (").next()
        } else {
            None
        };
        let Some(file) = file.map(str::trim).filter(|f| !f.is_empty()) else {
            continue;
        };
        if ["", ".xz", ".zst"]
            .iter()
            .any(|ext| Path::new(&format!("/usr/lib/firmware/{file}{ext}")).exists())
        {
            continue;
        }
        if let Some(pkg) = firmware_package(file)
            && !out.iter().any(|(p, _)| p == pkg)
        {
            out.push((pkg.to_string(), file.to_string()));
        }
    }
    out
}

/// Which Fedora package ships a firmware file, by where it lives.
fn firmware_package(file: &str) -> Option<&'static str> {
    let table: &[(&str, &str)] = &[
        ("iwlwifi-", "iwlwifi-mvm-firmware"),
        ("intel/ibt-", "iwlbluetooth-firmware"),
        ("intel/sof", "alsa-sof-firmware"),
        ("intel/vsc/", "intel-vsc-firmware"),
        ("intel/ipu", "intel-vsc-firmware"),
        ("i915/", "intel-gpu-firmware"),
        ("xe/", "intel-gpu-firmware"),
        ("amdgpu/", "amd-gpu-firmware"),
        ("radeon/", "amd-gpu-firmware"),
        ("nvidia/", "nvidia-gpu-firmware"),
        ("rtl_nic/", "realtek-firmware"),
        ("rtl_bt/", "realtek-firmware"),
        ("rtlwifi/", "realtek-firmware"),
        ("rtw88/", "realtek-firmware"),
        ("rtw89/", "realtek-firmware"),
        ("brcm/", "brcmfmac-firmware"),
        ("ath", "atheros-firmware"),
        ("qca/", "atheros-firmware"),
        ("mediatek/mt7", "mt7xxx-firmware"),
        ("mediatek/", "mediatek-firmware"),
        ("mrvl/", "libertas-firmware"),
        ("libertas/", "libertas-firmware"),
        ("cirrus/", "cirrus-audio-firmware"),
        ("qcom/", "qcom-firmware"),
        ("ti-connectivity/", "tiwilink-firmware"),
        ("nxp/", "nxpwireless-firmware"),
    ];
    table
        .iter()
        .find(|(prefix, _)| file.starts_with(prefix))
        .map(|(_, p)| *p)
}

/// Names of devices with a firmware update waiting (fwupd).
fn firmware_updates() -> Vec<String> {
    let Ok(o) = Command::new("fwupdmgr")
        .args(["get-updates", "--json", "--no-unreported-check"])
        .output()
    else {
        return Vec::new();
    };
    parse_firmware_updates(&String::from_utf8_lossy(&o.stdout))
}

fn parse_firmware_updates(json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v["Devices"]
        .as_array()
        .map(|ds| {
            ds.iter()
                .filter(|d| d["Releases"].as_array().is_some_and(|r| !r.is_empty()))
                .filter_map(|d| d["Name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// A laptop with an NVIDIA card, for screenshots.
pub fn demo() -> Scan {
    let d = |kind, name: &str, vendor: &str, driver: Option<&str>, vendor_id, class| Device {
        kind,
        name: name.into(),
        vendor: vendor.into(),
        driver: driver.map(str::to_string),
        vendor_id,
        class,
    };
    let devices = vec![
        d(
            Kind::Graphics,
            "Iris Xe Graphics",
            "Intel",
            Some("i915"),
            0x8086,
            0x030000,
        ),
        d(
            Kind::Graphics,
            "GeForce RTX 3050 Mobile",
            "NVIDIA",
            Some("nouveau"),
            0x10de,
            0x030200,
        ),
        d(
            Kind::Network,
            "RTL8111/8168 PCI Express Gigabit Ethernet",
            "Realtek",
            Some("r8169"),
            0x10ec,
            0x020000,
        ),
        d(
            Kind::Wireless,
            "Wi-Fi 6E AX211 160MHz",
            "Intel",
            Some("iwlwifi"),
            0x8086,
            0x028000,
        ),
        d(
            Kind::Audio,
            "Alder Lake PCH-P High Definition Audio",
            "Intel",
            Some("sof-audio-pci-intel-tgl"),
            0x8086,
            0x040380,
        ),
        d(
            Kind::Camera,
            "Integrated Camera",
            "Chicony",
            Some("uvcvideo"),
            0x04f2,
            0x0e0000,
        ),
        d(
            Kind::Input,
            "USB Receiver",
            "Logitech",
            Some("usbhid"),
            0x046d,
            0x030000,
        ),
        d(
            Kind::Storage,
            "NVMe SSD Controller PM9A1",
            "Samsung",
            Some("nvme"),
            0x144d,
            0x010802,
        ),
        d(Kind::Other, "Fingerprint Sensor", "Goodix", None, 0x27c6, 0),
    ];
    Scan {
        fixes: vec![
            Fix::Nvidia {
                gpu: "GeForce RTX 3050 Mobile".into(),
            },
            Fix::IntelVideo {
                gpu: "Iris Xe Graphics".into(),
            },
        ],
        devices,
        firmware_updates: vec!["System Firmware".into()],
        secure_boot: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: &str = "# comment\n\
10de  NVIDIA Corporation\n\
\t2504  GA106 [GeForce RTX 3060 Lite Hash Rate]\n\
\t\t1458 4074  some subsystem\n\
8086  Intel Corporation\n\
\t46a6  Alder Lake-P GT2 [Iris Xe Graphics]\n\
\t51f0  Alder Lake-P PCH CNVi WiFi\n\
1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
C 00  Unclassified device\n\
\t00  Non-VGA unclassified device\n";

    #[test]
    fn names() {
        let want: HashSet<(u16, u16)> =
            [(0x10de, 0x2504), (0x8086, 0x51f0), (0x1002, 0x1234)].into();
        let ids = Ids::parse(IDS, &want);
        assert_eq!(
            ids.device(0x10de, 0x2504),
            "GeForce RTX 3060 Lite Hash Rate"
        );
        assert_eq!(ids.vendor(0x10de), "NVIDIA");
        assert_eq!(ids.device(0x8086, 0x51f0), "Alder Lake-P PCH CNVi WiFi");
        assert_eq!(ids.vendor(0x1002), "AMD/ATI");
        assert_eq!(ids.device(0x1002, 0x1234), "Device 1002:1234");
        // Not asked for: not loaded.
        assert!(!ids.devices.contains_key(&(0x8086, 0x46a6)));
    }

    fn dev(vendor_id: u16, class: u32, driver: Option<&str>) -> Device {
        Device {
            kind: pci_kind(class),
            name: "card".into(),
            vendor: String::new(),
            driver: driver.map(str::to_string),
            vendor_id,
            class,
        }
    }

    #[test]
    fn what_to_fix() {
        let none = |_: &str| false;
        let all = |_: &str| true;
        let nvidia = [dev(0x10de, 0x030000, Some("nouveau"))];
        assert_eq!(
            fixes_for(&nvidia, &none),
            vec![Fix::Nvidia { gpu: "card".into() }]
        );
        assert!(fixes_for(&nvidia, &all).is_empty());
        // A Broadcom card the kernel drives (brcmfmac) needs nothing.
        let bcm = [dev(0x14e4, 0x028000, Some("brcmfmac"))];
        assert!(fixes_for(&bcm, &none).is_empty());
        let bcm = [dev(0x14e4, 0x028000, None)];
        assert_eq!(fixes_for(&bcm, &none).len(), 1);
        assert_eq!(bcm[0].kind, Kind::Wireless);
        let intel = [dev(0x8086, 0x030000, Some("i915"))];
        assert_eq!(
            fixes_for(&intel, &none),
            vec![Fix::IntelVideo { gpu: "card".into() }]
        );
    }

    #[test]
    fn firmware() {
        let log = "iwlwifi 0000:00:14.3: Direct firmware load for iwlwifi-so-a0-gf-a0-99.ucode failed with error -2\n\
                   r8169 0000:02:00.0: firmware: failed to load rtl_nic/rtl8168h-2.fw (-2)\n\
                   unrelated line\n";
        assert_eq!(
            missing_firmware(log),
            vec![
                (
                    "iwlwifi-mvm-firmware".to_string(),
                    "iwlwifi-so-a0-gf-a0-99.ucode".to_string()
                ),
                (
                    "realtek-firmware".to_string(),
                    "rtl_nic/rtl8168h-2.fw".to_string()
                ),
            ]
        );
        assert_eq!(firmware_package("unknown/x.bin"), None);
    }

    #[test]
    fn fwupd() {
        let j = r#"{"Devices":[{"Name":"System Firmware","Releases":[{"Version":"1.2"}]},{"Name":"Dock","Releases":[]}]}"#;
        assert_eq!(parse_firmware_updates(j), vec!["System Firmware"]);
        assert!(parse_firmware_updates(r#"{"Devices":[]}"#).is_empty());
        assert!(parse_firmware_updates("No updates available").is_empty());
    }
}
