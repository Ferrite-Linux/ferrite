//! `ferrite` - the first piece of Ferrite's Rust userland.

mod firstboot;
mod image_update;
mod os_release;
mod pkg;

use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "ferrite", version, about = "Manage your Ferrite system")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show Ferrite and Fedora base version information
    Info,
    /// Show the booted, staged and rollback images
    Status,
    /// Download the latest Ferrite image; it is installed at the next restart
    Update {
        /// Install it and restart right away
        #[arg(long)]
        apply: bool,
    },
    /// Restart (or shut down), installing a downloaded update first
    Restart {
        /// Shut down instead of restarting
        #[arg(long)]
        shutdown: bool,
    },
    /// Go back to the previous image on next boot
    Rollback,
    /// Install packages (layered on the image, kept across updates). `dnf install` does this too.
    Install {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Remove packages you installed (or hide ones that came with Ferrite)
    Remove {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// List packages installed on top of Ferrite
    Packages {
        /// Compare the booted system with its previous deployment
        #[arg(long)]
        previous: bool,
    },
    /// Remove every package change: back to the plain Ferrite image
    Reset,
    /// Create the account the installer staged (run once by ferrite-firstboot.service)
    #[command(hide = true)]
    Firstboot,
    /// Bring the theme of GRUB's menu up to date (run by ferrite-boot-menu.service)
    #[command(hide = true)]
    BootMenu,
    /// Download an update without installing it, and tell the desktop
    /// (run by ferrite-update.timer)
    #[command(hide = true)]
    AutoUpdate,
}

fn main() -> ExitCode {
    // Multicall: /usr/local/bin/dnf -> ferrite
    let mut argv = std::env::args();
    let argv0 = argv.next().unwrap_or_default();
    if std::path::Path::new(&argv0)
        .file_name()
        .is_some_and(|n| n == "dnf")
    {
        return pkg::dnf_shim(argv.collect());
    }
    match Cli::parse().command {
        Cmd::Info => info(),
        Cmd::Status => bootc(&["status"]),
        Cmd::Update { apply } => {
            let code = pkg::update(apply);
            pkg::mark_ready();
            code
        }
        Cmd::Restart { shutdown } => pkg::restart(shutdown),
        Cmd::AutoUpdate => pkg::auto_update(),
        Cmd::Install { packages } => pkg::install(
            &packages.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
        ),
        Cmd::Remove { packages } => {
            pkg::remove(&packages.iter().map(String::as_str).collect::<Vec<_>>())
        }
        Cmd::Packages { previous: true } => pkg::previous(),
        Cmd::Packages { previous: false } => pkg::list(),
        Cmd::Reset => pkg::reset(),
        Cmd::Rollback => bootc(&["rollback"]),
        Cmd::BootMenu => match ferrite_sys::bootmenu::install(
            std::path::Path::new("/boot"),
            std::path::Path::new("/usr/share/ferrite/grub"),
            None,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ferrite boot-menu: {e}");
                ExitCode::FAILURE
            }
        },
        Cmd::Firstboot => match firstboot::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ferrite firstboot: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

fn info() -> ExitCode {
    let path = "/usr/lib/os-release";
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("ferrite: cannot read {path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let rel = os_release::parse(&text);
    let get = |k: &str| rel.get(k).map(String::as_str).unwrap_or("unknown");
    println!("{}", get("PRETTY_NAME"));
    println!("  ferrite version : {}", get("FERRITE_VERSION"));
    println!("  fedora base     : {}", get("VERSION_ID"));
    println!("  variant         : {}", get("VARIANT"));
    println!("  arch            : {}", std::env::consts::ARCH);
    ExitCode::SUCCESS
}

/// Run `bootc` (needs root, so goes through sudo when we aren't root),
/// passing its exit status through.
fn bootc(args: &[&str]) -> ExitCode {
    let mut cmd = if is_root() {
        Command::new("bootc")
    } else {
        let mut c = Command::new("sudo");
        c.arg("bootc");
        c
    };
    match cmd.args(args).status() {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => ExitCode::from(s.code().unwrap_or(1) as u8),
        Err(e) => {
            eprintln!("ferrite: failed to run bootc: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The owner of /proc/self is our effective uid.
pub fn is_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}
