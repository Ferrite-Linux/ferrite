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
mod encrypted;
mod install;

use std::path::PathBuf;

use app::{Config, Installer, Page};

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
        headless_install(config, disk);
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
    let shots: [(&str, Page); 7] = [
        ("1-welcome", Page::Welcome),
        ("2-disk", Page::Disk),
        ("3-account", Page::Account),
        ("4-review", Page::Review),
        ("5-installing", Page::Installing),
        ("6-done", Page::Done),
        ("7-failed", Page::Failed),
    ];
    let mut app = Installer::new(config);
    for (name, page) in shots {
        app.page = page;
        app.disks = Ok(sample_disks.clone());
        app.clean = vec![true, false];
        // The disk page with the one that is refused, for its warning.
        app.selected = Some(usize::from(page == Page::Disk));
        if page != Page::Welcome && page != Page::Disk {
            app.full_name = "Ada Lovelace".into();
            app.username = "ada".into();
            app.password = "hunter22".into();
            app.confirm = "hunter22".into();
        }
        app.step = 1;
        app.log = vec!["Installing image: docker://localhost/ferrite:latest".into()];
        app.error = Some("bootc failed (exit status: 1).\nerror: Installing to disk: Creating rootfs: mkfs.btrfs: device busy".into());
        let path = dir.join(format!("{name}.png"));
        ferrite_ui::render_png(&mut app, 1280, 800, &path).expect("render");
        println!("{}", path.display());
    }
}

fn headless_install(config: Config, disk: String) {
    let plan = install::Plan {
        sequence: disks::sequence(&disk),
        blank: false,
        retry: false,
        encrypted: false,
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
            install::Progress::Done => println!("== done"),
            install::Progress::Failed(e) => {
                eprintln!("== FAILED: {e}");
                std::process::exit(1);
            }
        }
    }
}
