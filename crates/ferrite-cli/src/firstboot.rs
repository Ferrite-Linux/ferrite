//! First boot after the graphical installer: create the user it staged in
//! /etc/ferrite/firstboot.json, then delete that file.

use std::path::Path;
use std::process::Command;

use serde::Deserialize;

const STAGED: &str = "/etc/ferrite/firstboot.json";

#[derive(Deserialize)]
struct FirstBoot {
    username: String,
    full_name: String,
    /// crypt(3) hash, e.g. $6$...
    password_hash: String,
    #[serde(default)]
    groups: Vec<String>,
}

pub fn run() -> Result<(), String> {
    if !Path::new(STAGED).exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(STAGED).map_err(|e| format!("{STAGED}: {e}"))?;
    let fb: FirstBoot = serde_json::from_str(&text).map_err(|e| format!("{STAGED}: {e}"))?;

    let exists = Command::new("id")
        .arg(&fb.username)
        .output()
        .is_ok_and(|o| o.status.success());
    if !exists {
        let mut cmd = Command::new("useradd");
        cmd.args([
            "--create-home",
            "--comment",
            &fb.full_name,
            "--password",
            &fb.password_hash,
        ]);
        if !fb.groups.is_empty() {
            cmd.args(["--groups", &fb.groups.join(",")]);
        }
        cmd.arg(&fb.username);
        let status = cmd.status().map_err(|e| format!("useradd: {e}"))?;
        if !status.success() {
            return Err(format!("useradd failed: {status}"));
        }
    }
    std::fs::remove_file(STAGED).map_err(|e| format!("removing {STAGED}: {e}"))?;
    println!("created user {}", fb.username);
    Ok(())
}
