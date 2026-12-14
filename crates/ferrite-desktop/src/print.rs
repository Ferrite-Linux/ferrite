//! Printing a file on the default printer (CUPS `lp`), off the UI thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

/// Send `path` to the default printer. The receiver gets a message to show:
/// Ok("Sent to the printer.") or Err(why not).
pub fn print_file(path: &Path) -> Receiver<Result<String, String>> {
    let (tx, rx) = channel();
    let path: PathBuf = path.to_path_buf();
    std::thread::spawn(move || {
        let r = std::process::Command::new("lp")
            .arg("--")
            .arg(&path)
            .output();
        let msg = match r {
            Err(_) => Err("Printing isn't set up on this computer.".to_string()),
            Ok(o) if o.status.success() => Ok("Sent to the printer.".to_string()),
            Ok(o) => {
                let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
                if e.contains("No default destination") || e.contains("scheduler is not running") {
                    Err("There's no printer set up yet. Add one in Settings → Printers.".into())
                } else {
                    Err(format!("Couldn't print: {}", e.trim_start_matches("lp: ")))
                }
            }
        };
        let _ = tx.send(msg);
    });
    rx
}
