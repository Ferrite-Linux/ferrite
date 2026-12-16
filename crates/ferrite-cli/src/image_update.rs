//! Has `rpm-ostree upgrade --download-only` fetched a newer Ferrite image?
//!
//! For container images rpm-ostree doesn't say: its `cached-update` is only
//! filled in for plain ostree remotes. The download is in the ostree repo as
//! the image stored for the booted origin, so compare that image's manifest
//! digest with the ones deployed. `rpm-ostree upgrade --cache-only` then
//! installs it without the network.
//!
//! Shared by the `ferrite` command and Osmium (included by path).

use std::process::Command;

/// Avoid racing the background refresh for rpm-ostreed's single transaction.
/// Only the refresher takes an exclusive lock. This does not serialize users
/// or change rpm-ostree's own locking. Older images have no timer.
pub fn package_cache_guard(waiting: impl FnOnce()) -> Option<std::fs::File> {
    let file = std::fs::File::open("/usr/lib/systemd/system/ferrite-package-cache.service").ok()?;
    if let Err(e) = file.try_lock_shared() {
        if !matches!(e, std::fs::TryLockError::WouldBlock) {
            return None;
        }
        waiting();
        let start = std::time::Instant::now();
        while file.try_lock_shared().is_err() {
            if start.elapsed().as_secs() >= 60 {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    Some(file)
}

const REPO: &str = "--repo=/ostree/repo";
const IMAGES: &str = "ostree/container/image";

/// A downloaded image no deployment uses yet: its version, or "new".
pub fn downloaded(status: &serde_json::Value) -> Option<String> {
    let deps = status["deployments"].as_array()?;
    let booted = deps.iter().find(|d| d["booted"].as_bool() == Some(true))?;
    let want = transport_ref(booted["container-image-reference"].as_str()?)?;
    let refs = ostree(&["refs", REPO, IMAGES])?;
    let name = refs.lines().map(str::trim).find(|r| unescape(r) == want)?;
    let commit = format!("{IMAGES}/{name}");
    let digest = ostree(&[
        "show",
        REPO,
        "--print-metadata-key=ostree.manifest-digest",
        &commit,
    ])?;
    if !not_deployed(deps, digest.trim().trim_matches('\'')) {
        return None;
    }
    let config = ostree(&[
        "show",
        REPO,
        "--print-metadata-key=ostree.container.image-config",
        &commit,
    ])
    .unwrap_or_default();
    Some(version_label(&config).unwrap_or_else(|| "new".into()))
}

/// Ferrite's images, which CI signs (cosign; key in /etc/pki/containers).
const FERRITE_IMAGES: &str = "ghcr.io/ferrite-linux/";

/// Systems installed before images were signed track their image
/// unverified. Once the system has the key and the policy that names it,
/// the next update moves it to the signed origin: from then on an image
/// without Ferrite's signature isn't installed. The origin to move to.
pub fn signed_origin(status: &serde_json::Value) -> Option<String> {
    let deps = status["deployments"].as_array()?;
    let booted = deps.iter().find(|d| d["booted"].as_bool() == Some(true))?;
    let policy = std::fs::read_to_string("/etc/containers/policy.json").ok()?;
    if !std::path::Path::new("/etc/pki/containers/ferrite.pub").exists() {
        return None;
    }
    signed_ref(booted["container-image-reference"].as_str()?, &policy)
}

fn signed_ref(imgref: &str, policy: &str) -> Option<String> {
    let name = imgref.strip_prefix("ostree-unverified-registry:")?;
    let scope = FERRITE_IMAGES.trim_end_matches('/');
    (name.starts_with(FERRITE_IMAGES) && policy.contains(&format!("\"{scope}\"")))
        .then(|| format!("ostree-image-signed:docker://{name}"))
}

fn ostree(args: &[&str]) -> Option<String> {
    Command::new("ostree")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn not_deployed(deps: &[serde_json::Value], digest: &str) -> bool {
    !digest.is_empty()
        && !deps
            .iter()
            .any(|d| d["container-image-reference-digest"].as_str() == Some(digest))
}

/// `ostree-unverified-registry:ghcr.io/x:latest` → `docker://ghcr.io/x:latest`,
/// the name ostree-ext stores the image under.
fn transport_ref(imgref: &str) -> Option<String> {
    if let Some(i) = imgref.find("docker://") {
        return Some(imgref[i..].to_string());
    }
    let (head, rest) = imgref.split_once(':')?;
    let name = match head {
        "ostree-remote-registry" => rest.split_once(':')?.1,
        h if h.ends_with("-registry") => rest,
        _ => return None,
    };
    Some(format!("docker://{name}"))
}

/// Undo ostree-ext's ref escaping (`_3A_` is `:`).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_'
            && i + 3 < b.len()
            && b[i + 3] == b'_'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v as char);
            i += 4;
            continue;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// The image's `org.opencontainers.image.version` label. `ostree show`
/// prints the config JSON as a quoted string, with its quotes escaped.
fn version_label(config: &str) -> Option<String> {
    let config = config.replace("\\\"", "\"");
    let key = "\"org.opencontainers.image.version\":\"";
    let start = config.find(key)? + key.len();
    let v = &config[start..start + config[start..].find('"')?];
    (!v.is_empty()).then(|| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing() {
        let policy = r#"{"transports":{"docker":{"ghcr.io/ferrite-linux":[]}}}"#;
        assert_eq!(
            signed_ref(
                "ostree-unverified-registry:ghcr.io/ferrite-linux/ferrite:latest",
                policy
            )
            .as_deref(),
            Some("ostree-image-signed:docker://ghcr.io/ferrite-linux/ferrite:latest")
        );
        // Already signed, someone else's image, or no policy for it.
        let signed = "ostree-image-signed:docker://ghcr.io/ferrite-linux/ferrite:latest";
        assert_eq!(signed_ref(signed, policy), None);
        assert_eq!(
            signed_ref("ostree-unverified-registry:quay.io/x/y:latest", policy),
            None
        );
        assert_eq!(
            signed_ref(
                "ostree-unverified-registry:ghcr.io/ferrite-linux/ferrite:latest",
                "{}"
            ),
            None
        );
    }

    #[test]
    fn names() {
        assert_eq!(
            unescape("docker_3A__2F__2F_ghcr_2E_io/ferrite-linux/ferrite_3A_latest"),
            "docker://ghcr.io/ferrite-linux/ferrite:latest"
        );
        assert_eq!(
            transport_ref("ostree-unverified-registry:ghcr.io/ferrite-linux/ferrite:latest")
                .as_deref(),
            Some("docker://ghcr.io/ferrite-linux/ferrite:latest")
        );
        assert_eq!(
            transport_ref("ostree-remote-registry:ferrite:ghcr.io/ferrite-linux/ferrite:latest")
                .as_deref(),
            Some("docker://ghcr.io/ferrite-linux/ferrite:latest")
        );
        assert_eq!(
            transport_ref("ostree-image-signed:docker://ghcr.io/a/b:latest").as_deref(),
            Some("docker://ghcr.io/a/b:latest")
        );
        assert_eq!(transport_ref("ostree-unverified-image:oci:/tmp/x"), None);
    }

    #[test]
    fn deployed_or_not() {
        let deps: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"booted":true,"container-image-reference-digest":"sha256:old"}]"#,
        )
        .unwrap();
        assert!(not_deployed(&deps, "sha256:new"));
        assert!(!not_deployed(&deps, "sha256:old"));
        assert!(!not_deployed(&deps, ""));
    }

    #[test]
    fn version() {
        let c = r#"'{"config":{"Labels":{"org.opencontainers.image.version":"0.3.3","x":"y"}}}'"#;
        assert_eq!(version_label(c).as_deref(), Some("0.3.3"));
        let c = r#"'{\"config\":{\"Labels\":{\"org.opencontainers.image.version\":\"0.3.4\"}}}'"#;
        assert_eq!(version_label(c).as_deref(), Some("0.3.4"));
        assert_eq!(version_label("'{}'"), None);
    }
}
