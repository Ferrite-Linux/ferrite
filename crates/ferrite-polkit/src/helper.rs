//! Talking to polkit's setuid helper, which checks the password with PAM.
//!
//! Protocol: the helper gets the user name as its argument and the cookie
//! on its first stdin line; it then relays PAM's conversation as lines
//! (`PAM_PROMPT_ECHO_OFF Password:`, `PAM_ERROR_MSG ...`) and ends with
//! `SUCCESS` or `FAILURE`.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const HELPERS: [&str; 2] = [
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
];

pub fn authenticate(user: &str, cookie: &str, password: &str) -> Result<(), String> {
    let helper = HELPERS
        .iter()
        .find(|p| std::path::Path::new(p).exists())
        .ok_or("polkit's helper is missing.")?;
    let mut child = Command::new(helper)
        .arg(user)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not check the password: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    writeln!(stdin, "{cookie}").map_err(|e| e.to_string())?;
    let mut answered = false;
    let mut said = String::new();
    let mut ok = false;
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let (kind, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        match kind {
            "PAM_PROMPT_ECHO_OFF" | "PAM_PROMPT_ECHO_ON" => {
                // Only the password can be answered; a second question
                // (a code from another device...) gets an empty answer.
                let answer = if answered { "" } else { password };
                answered = true;
                if writeln!(stdin, "{answer}").is_err() {
                    break;
                }
            }
            "PAM_ERROR_MSG" | "PAM_TEXT_INFO" => said = rest.trim().to_string(),
            "SUCCESS" => {
                ok = true;
                break;
            }
            "FAILURE" => break,
            _ => {}
        }
    }
    drop(stdin);
    let _ = child.wait();
    if ok {
        Ok(())
    } else if !said.is_empty() && !said.to_lowercase().contains("authentication failure") {
        Err(said)
    } else {
        Err("That password didn't work. Try again.".into())
    }
}
