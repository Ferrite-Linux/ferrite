//! Printers through CUPS' command-line tools. New printers are set up
//! driverless (IPP Everywhere), which nearly every printer since 2013 speaks.

use crate::run;

#[derive(Clone, Debug, PartialEq)]
pub struct Printer {
    pub name: String,
    pub description: String,
    pub location: String,
    pub enabled: bool,
    pub idle: bool,
    pub default: bool,
    pub jobs: usize,
}

pub fn printers() -> Result<Vec<Printer>, String> {
    let text = match run(&["lpstat", "-l", "-p"]) {
        Ok(t) => t,
        Err(e) if e.contains("No destinations") => return Ok(Vec::new()),
        Err(e) => {
            return Err(if e.contains("isn't available") {
                "Printing isn't installed.".into()
            } else {
                e
            });
        }
    };
    let default = run(&["lpstat", "-d"])
        .ok()
        .and_then(|d| d.split(": ").nth(1).map(|s| s.trim().to_string()))
        .unwrap_or_default();
    let jobs = run(&["lpstat", "-o"]).unwrap_or_default();
    let mut out: Vec<Printer> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("printer ") {
            let name = rest.split_whitespace().next().unwrap_or("").to_string();
            out.push(Printer {
                description: name.clone(),
                location: String::new(),
                enabled: !rest.contains("disabled"),
                idle: rest.contains("is idle"),
                default: name == default,
                jobs: jobs
                    .lines()
                    .filter(|j| j.starts_with(&format!("{name}-")))
                    .count(),
                name,
            });
        } else if let Some(p) = out.last_mut() {
            let l = line.trim();
            if let Some(d) = l.strip_prefix("Description: ") {
                p.description = d.to_string();
            } else if let Some(d) = l.strip_prefix("Location: ") {
                p.location = d.to_string();
            }
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub uri: String,
    pub name: String,
}

/// Printers on the network (and USB) that aren't set up yet.
pub fn discover() -> Result<Vec<Found>, String> {
    let text = run(&["lpinfo", "--include-schemes", "dnssd,usb,ipp,ipps", "-v"])?;
    let have: Vec<String> = run(&["lpstat", "-v"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split(": ").nth(1).map(str::to_string))
        .collect();
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((_, uri)) = line.split_once(' ') else {
            continue;
        };
        let uri = uri.trim().to_string();
        if !(uri.contains("://") && uri.len() > 12) || have.contains(&uri) {
            continue;
        }
        out.push(Found {
            name: pretty(&uri),
            uri,
        });
    }
    out.dedup_by(|a, b| a.name == b.name);
    Ok(out)
}

/// "dnssd://HP%20LaserJet%20M110w%20(5C8A2B)._ipp._tcp.local/?uuid=…" → "HP LaserJet M110w (5C8A2B)".
fn pretty(uri: &str) -> String {
    let rest = uri.split_once("://").map(|(_, r)| r).unwrap_or(uri);
    let first = rest.split(['/', '?']).next().unwrap_or(rest);
    let name = first.split("._").next().unwrap_or(first);
    let mut out = String::new();
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&name[i + 1..i + 3], 16)
        {
            out.push(v as char);
            i += 3;
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

/// A CUPS queue name from a printer's name.
fn queue_name(name: &str) -> String {
    let q: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    q.trim_matches('_').chars().take(60).collect()
}

pub fn add(found: &Found) -> Result<String, String> {
    let q = queue_name(&found.name);
    run(&[
        "lpadmin",
        "-p",
        &q,
        "-E",
        "-v",
        &found.uri,
        "-m",
        "everywhere",
        "-D",
        &found.name,
    ])
    .map_err(|e| {
        if e.contains("Forbidden") || e.contains("not authorized") {
            "You're not allowed to add printers.".into()
        } else {
            e
        }
    })?;
    Ok(q)
}

pub fn remove(name: &str) -> Result<(), String> {
    run(&["lpadmin", "-x", name]).map(|_| ())
}

pub fn set_default(name: &str) -> Result<(), String> {
    run(&["lpoptions", "-d", name]).map(|_| ())
}

pub fn test_page(name: &str) -> Result<(), String> {
    let page = [
        "/usr/share/cups/data/testprint",
        "/usr/share/cups/data/default-testpage.pdf",
    ]
    .into_iter()
    .find(|p| std::path::Path::new(p).exists())
    .ok_or("CUPS' test page isn't installed.")?;
    run(&["lp", "-d", name, "-t", "Test page", page]).map(|_| ())
}

pub fn cancel_all(name: &str) -> Result<(), String> {
    run(&["cancel", "-a", name]).map(|_| ())
}

/// Print a file on the default printer (or `printer`). Returns the job's id line.
pub fn print_file(
    path: &std::path::Path,
    printer: Option<&str>,
    copies: u32,
) -> Result<String, String> {
    let copies = copies.max(1).to_string();
    let p = path.to_string_lossy();
    let mut args = vec!["lp", "-n", &copies];
    if let Some(d) = printer {
        args.extend(["-d", d]);
    }
    args.push(&p);
    run(&args).map(|s| s.trim().to_string()).map_err(|e| {
        if e.contains("No default destination") {
            "There's no printer set up yet.".into()
        } else {
            e
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn printer_names() {
        assert_eq!(
            super::pretty("dnssd://HP%20LaserJet%20M110w%20(5C8A2B)._ipp._tcp.local/?uuid=1"),
            "HP LaserJet M110w (5C8A2B)"
        );
        assert_eq!(
            super::queue_name("HP LaserJet M110w (5C8A2B)"),
            "HP_LaserJet_M110w__5C8A2B"
        );
    }
}
