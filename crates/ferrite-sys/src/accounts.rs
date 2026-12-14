//! User accounts (through AccountsService, which asks polkit) and the
//! parental restrictions kept in /etc/ferrite/restrictions.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zbus::blocking::Connection;
use zbus::zvariant::OwnedObjectPath;

use crate::bus_err;

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub uid: u32,
    pub name: String,
    pub real_name: String,
    pub admin: bool,
    pub restricted: bool,
    pub current: bool,
}

impl User {
    pub fn display_name(&self) -> &str {
        if self.real_name.is_empty() {
            &self.name
        } else {
            &self.real_name
        }
    }
}

fn wheel() -> Vec<String> {
    std::fs::read_to_string("/etc/group")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("wheel:"))
        .and_then(|l| l.rsplit(':').next())
        .map(|m| {
            m.split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn current_uid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(u32::MAX)
}

/// People's accounts (uid 1000 and up, with a login shell).
pub fn users() -> Vec<User> {
    let admins = wheel();
    let me = current_uid();
    let mut out: Vec<User> = std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            let uid: u32 = f[2].parse().ok()?;
            if !(1000..60000).contains(&uid) || f[6].ends_with("nologin") || f[6].ends_with("false")
            {
                return None;
            }
            Some(User {
                uid,
                name: f[0].to_string(),
                real_name: f[4].split(',').next().unwrap_or("").to_string(),
                admin: admins.iter().any(|a| a == f[0]),
                restricted: restrictions(f[0]).is_some(),
                current: uid == me,
            })
        })
        .collect();
    out.sort_by_key(|u| (!u.current, u.uid));
    out
}

const ACCOUNTS: &str = "org.freedesktop.Accounts";

fn user_path(conn: &Connection, uid: u32) -> Result<OwnedObjectPath, String> {
    let r = conn
        .call_method(
            Some(ACCOUNTS),
            "/org/freedesktop/Accounts",
            Some(ACCOUNTS),
            "FindUserById",
            &(uid as i64,),
        )
        .map_err(bus_err)?;
    r.body().deserialize().map_err(|e| e.to_string())
}

pub fn valid_name(name: &str) -> bool {
    let mut c = name.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase() || f == '_')
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Make a new account and set its password.
pub fn create(name: &str, real_name: &str, admin: bool, password: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err("Use lowercase letters, digits, - and _, starting with a letter.".into());
    }
    if users().iter().any(|u| u.name == name)
        || std::fs::read_to_string("/etc/passwd")
            .unwrap_or_default()
            .lines()
            .any(|l| l.starts_with(&format!("{name}:")))
    {
        return Err(format!("There's already an account called {name}."));
    }
    let conn = Connection::system().map_err(bus_err)?;
    let r = conn
        .call_method(
            Some(ACCOUNTS),
            "/org/freedesktop/Accounts",
            Some(ACCOUNTS),
            "CreateUser",
            &(name, real_name, admin as i32),
        )
        .map_err(bus_err)?;
    let path: OwnedObjectPath = r.body().deserialize().map_err(|e| e.to_string())?;
    set_password_at(&conn, &path, password)
}

fn set_password_at(
    conn: &Connection,
    path: &OwnedObjectPath,
    password: &str,
) -> Result<(), String> {
    let hashed = hash_password(password)?;
    conn.call_method(
        Some(ACCOUNTS),
        path.as_str(),
        Some("org.freedesktop.Accounts.User"),
        "SetPassword",
        &(hashed.as_str(), ""),
    )
    .map_err(bus_err)?;
    Ok(())
}

pub fn set_password(uid: u32, password: &str) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let path = user_path(&conn, uid)?;
    set_password_at(&conn, &path, password)
}

pub fn set_admin(uid: u32, admin: bool) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let path = user_path(&conn, uid)?;
    conn.call_method(
        Some(ACCOUNTS),
        path.as_str(),
        Some("org.freedesktop.Accounts.User"),
        "SetAccountType",
        &(admin as i32,),
    )
    .map_err(bus_err)?;
    Ok(())
}

pub fn set_real_name(uid: u32, real_name: &str) -> Result<(), String> {
    let conn = Connection::system().map_err(bus_err)?;
    let path = user_path(&conn, uid)?;
    conn.call_method(
        Some(ACCOUNTS),
        path.as_str(),
        Some("org.freedesktop.Accounts.User"),
        "SetRealName",
        &(real_name,),
    )
    .map_err(bus_err)?;
    Ok(())
}

/// Delete an account; with `remove_files`, its home folder too.
pub fn delete(uid: u32, remove_files: bool) -> Result<(), String> {
    if uid == current_uid() {
        return Err("You can't delete the account you're using.".into());
    }
    let conn = Connection::system().map_err(bus_err)?;
    conn.call_method(
        Some(ACCOUNTS),
        "/org/freedesktop/Accounts",
        Some(ACCOUNTS),
        "DeleteUser",
        &(uid as i64, remove_files),
    )
    .map_err(bus_err)?;
    Ok(())
}

/// A yescrypt hash for /etc/shadow, made by libxcrypt.
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.is_empty() {
        return Err("The password can't be empty.".into());
    }
    if password.contains('\0') {
        return Err("Bad password".into());
    }
    use std::ffi::c_char;
    type GenSalt = unsafe extern "C" fn(
        *const c_char,
        u64,
        *const c_char,
        i32,
        *mut c_char,
        i32,
    ) -> *mut c_char;
    type CryptRn = unsafe extern "C" fn(*const c_char, *const c_char, *mut u8, i32) -> *mut c_char;
    // SAFETY: libxcrypt's documented API; buffers are sized as it asks
    // (CRYPT_GENSALT_OUTPUT_SIZE = 192, sizeof(struct crypt_data) = 32768).
    unsafe {
        let lib = libloading::Library::new("libcrypt.so.2").map_err(|e| e.to_string())?;
        let gensalt: libloading::Symbol<GenSalt> =
            lib.get(b"crypt_gensalt_rn\0").map_err(|e| e.to_string())?;
        let crypt: libloading::Symbol<CryptRn> =
            lib.get(b"crypt_rn\0").map_err(|e| e.to_string())?;
        let mut salt: Vec<c_char> = vec![0; 192];
        if gensalt(
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            salt.as_mut_ptr(),
            salt.len() as i32,
        )
        .is_null()
        {
            return Err("Couldn't make a password salt".into());
        }
        let pw = std::ffi::CString::new(password).map_err(|e| e.to_string())?;
        let mut data = vec![0u8; 32768];
        let out = crypt(
            pw.as_ptr(),
            salt.as_ptr(),
            data.as_mut_ptr(),
            data.len() as i32,
        );
        if out.is_null() {
            return Err("Couldn't hash the password".into());
        }
        let s = std::ffi::CStr::from_ptr(out).to_string_lossy().to_string();
        if s.starts_with('*') {
            Err("Couldn't hash the password".into())
        } else {
            Ok(s)
        }
    }
}

// ---------- parental restrictions ----------

/// What a restricted account may do. Kept by root in
/// /etc/ferrite/restrictions/USER.toml; the desktop enforces it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Restrictions {
    /// Apps (desktop file ids, like "firefox.desktop") it may open; empty = any.
    pub apps: Vec<String>,
    /// Minutes of use a day; 0 = no limit.
    pub daily_minutes: u32,
    /// May install and remove software in Osmium.
    pub software: bool,
}

pub const RESTRICTIONS_DIR: &str = "/etc/ferrite/restrictions";
pub const USAGE_DIR: &str = "/var/lib/ferrite/usage";

pub fn restrictions(user: &str) -> Option<Restrictions> {
    let text =
        std::fs::read_to_string(PathBuf::from(RESTRICTIONS_DIR).join(format!("{user}.toml")))
            .ok()?;
    toml::from_str(&text).ok()
}

pub fn restrictions_to_toml(r: &Restrictions) -> String {
    toml::to_string(r).unwrap_or_default()
}

/// Minutes `user` has used today, as counted by `ferrite-admin enforce`.
pub fn minutes_used_today(user: &str) -> u32 {
    let map: BTreeMap<String, u32> =
        std::fs::read_to_string(PathBuf::from(USAGE_DIR).join(format!("{user}.toml")))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
    map.get(&today()).copied().unwrap_or(0)
}

/// YYYY-MM-DD in local time, without a date crate: `date` knows the zone.
pub fn today() -> String {
    crate::run(&["date", "+%F"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Change restrictions (None = lift them), via the root helper.
pub fn set_restrictions(user: &str, r: Option<&Restrictions>) -> Result<(), String> {
    let mut cmd = vec!["pkexec".to_string(), "/usr/libexec/ferrite-admin".into()];
    match r {
        Some(r) => {
            cmd.extend([
                "restrict".into(),
                user.into(),
                "--minutes".into(),
                r.daily_minutes.to_string(),
                "--apps".into(),
                r.apps.join(","),
            ]);
            if r.software {
                cmd.push("--software".into());
            }
        }
        None => cmd.extend(["unrestrict".into(), user.into()]),
    }
    let args: Vec<&str> = cmd.iter().map(String::as_str).collect();
    crate::run(&args).map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn hashes_with_yescrypt() {
        // Needs libxcrypt with yescrypt (Fedora has it; some CI hosts don't).
        match super::hash_password("correct horse") {
            Ok(h) => assert!(h.starts_with("$y$"), "{h}"),
            Err(e) => eprintln!("skipped the hash check: {e}"),
        }
        assert!(super::valid_name("ana-2"));
        assert!(!super::valid_name("Ana"));
        assert!(!super::valid_name("1x"));
    }
}
