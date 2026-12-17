//! ferrite-installer: Ferrite's graphical installer.
//!
//!   ferrite-installer [--dry-run] [--windowed] [--image REF] [--target-image REF]
//!   ferrite-installer --screenshot DIR      render every page to DIR/*.png
//!
//! Defaults come from /usr/lib/ferrite/installer.conf (KEY=value lines):
//!   SOURCE_IMAGE  image to install: in local container storage, or `oci:DIR`.
//!                 On the live ISO the payload at /run/initramfs/live/payload
//!                 is used automatically (dmsquash-live mounts the disc at /run/initramfs/live).
//!   TARGET_IMAGE  image the installed system will update from

mod app;
mod disks;
mod install;
mod layout;
mod network;
mod others;
mod target;

use std::path::PathBuf;

use app::{Choice, Config, Installer, Page};

/// The payload image (OCI layout) on the live ISO, as dmsquash-live mounts it.
const ISO_PAYLOAD: &str = "/run/initramfs/live/payload";

fn conf_value(key: &str) -> Option<String> {
    let text = std::fs::read_to_string("/usr/lib/ferrite/installer.conf").ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut dry_run = std::env::var_os("FERRITE_INSTALLER_DRY_RUN").is_some();
    let mut windowed = false;
    let mut screenshot: Option<PathBuf> = None;
    let mut headless: Option<String> = None;
    let mut test = Test::default();
    let mut source = if std::path::Path::new(ISO_PAYLOAD)
        .join("index.json")
        .exists()
    {
        format!("oci:{ISO_PAYLOAD}")
    } else {
        conf_value("SOURCE_IMAGE").unwrap_or_else(|| "localhost/ferrite:latest".into())
    };
    let mut target = conf_value("TARGET_IMAGE");
    while let Some(a) = args.next() {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--windowed" => windowed = true,
            "--screenshot" => screenshot = args.next().map(PathBuf::from),
            // Testing: install to DISK with no GUI, user "ferrite" / password "ferrite".
            "--headless-install" => headless = args.next(),
            // With it: beside the system that's there, encrypted, downloaded.
            "--alongside" => test.alongside = true,
            "--encrypt" => test.passphrase = args.next(),
            "--online" => test.online = true,
            "--look" => {
                look();
                return;
            }
            "--image" => source = args.next().expect("--image needs a value"),
            "--target-image" => target = args.next(),
            "-h" | "--help" => {
                println!(
                    "usage: ferrite-installer [--dry-run] [--windowed] [--image REF] [--target-image REF] [--screenshot DIR]"
                );
                return;
            }
            other => {
                eprintln!("ferrite-installer: unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let config = Config {
        target_image: target.unwrap_or_else(|| source.clone()),
        source_image: source,
        dry_run,
        version: os_version(),
    };

    if let Some(disk) = headless {
        headless_install(config, disk, test);
        return;
    }

    if let Some(dir) = screenshot {
        screenshots(config, &dir);
        return;
    }

    let app = Installer::new(config);
    let options = ferrite_ui::WindowOptions {
        title: "Install Ferrite".into(),
        app_id: "org.ferrite.Installer".into(),
        size: (1100, 720),
        fullscreen: !windowed,
    };
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-installer: {e}");
        std::process::exit(1);
    }
}

fn os_version() -> String {
    std::fs::read_to_string("/usr/lib/os-release")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("FERRITE_VERSION=")
                    .map(|v| v.trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Render each page with sample data, for design review.
fn screenshots(config: Config, dir: &std::path::Path) {
    std::fs::create_dir_all(dir).expect("create screenshot dir");
    let sample_disks = vec![
        disks::Disk {
            path: "/dev/nvme0n1".into(),
            size: 512_110_190_592,
            model: "Samsung SSD 980 PRO 500GB".into(),
            transport: "nvme".into(),
            removable: false,
        },
        disks::Disk {
            path: "/dev/sda".into(),
            size: 64_023_257_088,
            model: "SanDisk Ultra".into(),
            transport: "usb".into(),
            removable: true,
        },
    ];
    let windows = layout::Found {
        systems: vec!["Windows".into()],
        shrink: Some(layout::Shrink {
            part: layout::Part {
                node: "/dev/nvme0n1p3".into(),
                start: 0,
                size: 500_000_000_000,
                kind: String::new(),
                fstype: "ntfs".into(),
                label: String::new(),
            },
            room: 310_000_000_000,
        }),
        ..Default::default()
    };
    let wifi = |ssid: &str, signal, secure, in_use| ferrite_sys::net::Wifi {
        ssid: ssid.into(),
        signal,
        secure,
        in_use,
    };
    let shots: [(&str, Page); 11] = [
        ("1-welcome", Page::Welcome),
        ("2-network", Page::Network),
        ("2-network-connected", Page::Network),
        ("3-disk", Page::Disk),
        ("3-disk-blank", Page::Disk),
        ("4-account", Page::Account),
        ("5-review", Page::Review),
        ("5-review-erase", Page::Review),
        ("6-installing", Page::Installing),
        ("7-done", Page::Done),
        ("8-failed", Page::Failed),
    ];
    let mut app = Installer::new(config);
    for (name, page) in shots {
        app.page = page;
        app.disks = Ok(sample_disks.clone());
        app.found = vec![
            windows.clone(),
            layout::Found {
                blank: true,
                ..Default::default()
            },
        ];
        app.select(Some(usize::from(name.ends_with("blank"))));
        if name.ends_with("erase") {
            app.choice = Choice::Erase;
        }
        let n = &mut app.network;
        let on = name.ends_with("connected");
        n.looked = true;
        n.wifi = vec![
            wifi("Home", 82, true, on),
            wifi("Neighbours", 41, true, false),
            wifi("Café", 64, false, false),
        ];
        n.picked = (!on).then(|| "Home".into());
        n.devices = vec![ferrite_sys::net::NetDevice {
            device: "wlp3s0".into(),
            kind: "wifi".into(),
            state: if on { "connected" } else { "disconnected" }.into(),
            connection: "Home".into(),
        }];
        if on {
            n.latest = network::Latest::Newer("9.9.9".into(), 2_900_000_000);
        }
        if !matches!(page, Page::Welcome | Page::Network | Page::Disk) {
            app.full_name = "Ada Lovelace".into();
            app.username = "ada".into();
            app.password = "hunter22".into();
            app.confirm = "hunter22".into();
        }
        app.step = 1;
        app.recovery_key = Some("cbde-fghi-jkln-rtuv-vutr-nlkj-ihgf-edbc".into());
        app.log = vec!["Installing image: docker://localhost/ferrite:latest".into()];
        app.error = Some("bootc failed (exit status: 1).\nerror: Installing to disk: Creating rootfs: mkfs.btrfs: device busy".into());
        let path = dir.join(format!("{name}.png"));
        ferrite_ui::render_png(&mut app, 1280, 800, &path).expect("render");
        println!("{}", path.display());
    }
}

#[derive(Default)]
struct Test {
    alongside: bool,
    passphrase: Option<String>,
    online: bool,
}

/// What the Disk page would show.
fn look() {
    for d in disks::list().unwrap_or_default() {
        let blank = disks::check_blank(&d.path, disks::sequence(&d.path)).is_ok();
        println!("{}: {:#?}", d.path, layout::look(&d.path, d.size, blank));
    }
}

fn headless_install(config: Config, disk: String, test: Test) {
    let place = if test.alongside {
        let size = disks::list()
            .unwrap_or_default()
            .iter()
            .find(|d| d.path == disk)
            .map_or(0, |d| d.size);
        let found = layout::look(&disk, size, false);
        match (found.free, found.shrink) {
            (Some(r), _) => layout::Place::Free(r),
            (_, Some(s)) => {
                let take = s.room / 2 / layout::MIB * layout::MIB;
                layout::Place::Shrink(s, take.max(layout::MIN_ROOM.next_multiple_of(layout::MIB)))
            }
            _ => {
                eprintln!("== FAILED: {}", found.reason.unwrap_or_default());
                std::process::exit(1);
            }
        }
    } else {
        layout::Place::Erase
    };
    println!("== {place:?}");
    let plan = install::Plan {
        sequence: disks::sequence(&disk),
        place,
        passphrase: test.passphrase,
        online: test.online,
        disk,
        source_image: config.source_image,
        target_image: config.target_image,
        username: "ferrite".into(),
        full_name: "Ferrite Test".into(),
        password: "ferrite".into(),
        hostname: "ferrite-test".into(),
        dry_run: config.dry_run,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || install::run(plan, tx));
    for p in rx {
        match p {
            install::Progress::Step(i) => println!("== {}", install::STEPS[i]),
            install::Progress::Log(l) => println!("   {l}"),
            install::Progress::Done(key) => {
                println!("== done");
                if let Some(k) = key {
                    println!("recovery key: {k}");
                }
            }
            install::Progress::Failed(e) => {
                eprintln!("== FAILED: {e}");
                std::process::exit(1);
            }
        }
    }
}
