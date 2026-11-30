//! Downloading one pinned file over HTTPS.
//!
//! The download path is deliberately small: HTTPS only, a fixed host
//! allowlist, redirects followed by hand so every hop is checked against the
//! same rules, no environment proxy, a deadline and a hard size limit. The
//! bytes are only handed to the extractor after their SHA-256 matches the value
//! pinned in the manifest.
//!
//! Tests may point the same code at a loopback HTTP server through
//! [`HttpPolicy::loopback_for_tests`], which is a library API only. The CLI has
//! no flag or environment variable that weakens these rules.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// Hosts a pinned tool download may come from. GitHub redirects release
/// downloads to its asset hosts, so those are listed too.
pub const ALLOWED_HOSTS: [&str; 4] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

const MAX_REDIRECTS: usize = 5;

/// Transport rules. The secure value is the only one the CLI can construct.
#[derive(Debug, Clone)]
pub struct HttpPolicy {
    allow_loopback_http: bool,
    timeout: Duration,
}

impl Default for HttpPolicy {
    fn default() -> Self {
        Self::secure()
    }
}

impl HttpPolicy {
    /// HTTPS only, allowlisted hosts, two minutes overall.
    pub fn secure() -> Self {
        Self {
            allow_loopback_http: false,
            timeout: Duration::from_secs(120),
        }
    }

    /// Library-only policy for tests: plain HTTP is accepted for loopback
    /// hosts, everything else keeps the production rules.
    #[doc(hidden)]
    pub fn loopback_for_tests() -> Self {
        Self {
            allow_loopback_http: true,
            timeout: Duration::from_secs(30),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// One pinned file: where it comes from, how large it is and what it must hash
/// to.
#[derive(Debug, Clone)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Downloads `download` into `destination` and verifies its size and hash.
/// Nothing is left behind on any failure.
pub fn fetch(download: &Download, destination: &Path, policy: &HttpPolicy) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
    }
    let bytes = download_bytes(download, policy)?;
    let mut file =
        fs::File::create(destination).map_err(|error| Error::io(destination.display(), error))?;
    let written = file
        .write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| Error::io(destination.display(), error));
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    let actual = sha256_file(destination)?;
    if actual != download.sha256.to_ascii_lowercase() {
        let _ = fs::remove_file(destination);
        return Err(Error::Environment(format!(
            "{} does not match its pinned SHA-256: expected {}, got {}. The download was discarded",
            download.url, download.sha256, actual
        )));
    }
    Ok(())
}

fn download_bytes(download: &Download, policy: &HttpPolicy) -> Result<Vec<u8>> {
    // ureq reads proxy variables by default; a pinned download must not depend
    // on the caller's proxy configuration, so the proxy is disabled explicitly.
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .https_only(false)
        .max_redirects(0)
        .http_status_as_error(false)
        .max_redirects_will_error(false)
        .timeout_global(Some(policy.timeout))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let deadline = Instant::now() + policy.timeout;
    let mut current = download.url.clone();
    for _ in 0..=MAX_REDIRECTS {
        check_url(&current, policy)?;
        if Instant::now() >= deadline {
            return Err(Error::Environment(format!(
                "downloading {} took longer than {} seconds",
                download.url,
                policy.timeout.as_secs()
            )));
        }
        let mut response = agent
            .get(&current)
            .call()
            .map_err(|error| Error::Environment(format!("cannot download {current}: {error}")))?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
                .ok_or_else(|| {
                    Error::Environment(format!(
                        "{current} answered {status} without a Location header"
                    ))
                })?;
            current = resolve(&current, &location)?;
            continue;
        }
        if status != 200 {
            return Err(Error::Environment(format!(
                "{current} answered HTTP {status}; the pinned download expects 200"
            )));
        }
        if let Some(length) = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
        {
            if length > download.size {
                return Err(Error::Environment(format!(
                    "{current} announces {length} bytes but the manifest allows {}; refusing the download",
                    download.size
                )));
            }
        }
        let limit = download.size.saturating_add(1);
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|error| Error::Environment(format!("cannot read {current}: {error}")))?;
        if bytes.len() as u64 != download.size {
            return Err(Error::Environment(format!(
                "{current} produced {} bytes but the manifest expects {}; refusing the download",
                bytes.len(),
                download.size
            )));
        }
        return Ok(bytes);
    }
    Err(Error::Environment(format!(
        "{} redirected more than {MAX_REDIRECTS} times",
        download.url
    )))
}

fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path).map_err(|error| Error::io(path.display(), error))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Rejects a URL that would escape the HTTPS-only, allowlisted transport.
fn check_url(url: &str, policy: &HttpPolicy) -> Result<()> {
    let Some(parts) = split(url) else {
        return Err(Error::Environment(format!(
            "{url} is not an absolute http(s) URL"
        )));
    };
    let loopback = is_loopback(&parts.host);
    match parts.scheme.as_str() {
        "https" => {}
        "http" if loopback && policy.allow_loopback_http => {}
        "http" => {
            return Err(Error::Environment(format!(
                "{url} uses plain HTTP; downloads are HTTPS only"
            )));
        }
        other => {
            return Err(Error::Environment(format!(
                "{url} uses the unsupported scheme `{other}`"
            )));
        }
    }
    if !loopback && !ALLOWED_HOSTS.contains(&parts.host.as_str()) {
        return Err(Error::Environment(format!(
            "{url} points at `{}`, which is not on the download allowlist ({})",
            parts.host,
            ALLOWED_HOSTS.join(", ")
        )));
    }
    Ok(())
}

#[derive(Debug)]
struct UrlParts {
    scheme: String,
    authority: String,
    host: String,
    path: String,
}

fn split(url: &str) -> Option<UrlParts> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty() || rest.is_empty() {
        return None;
    }
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return None;
    }
    let host = if let Some(end) = authority.strip_prefix('[') {
        let (host, _) = end.split_once(']')?;
        host.to_ascii_lowercase()
    } else {
        authority
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    if host.is_empty() {
        return None;
    }
    Some(UrlParts {
        scheme: scheme.to_ascii_lowercase(),
        authority: authority.to_owned(),
        host,
        path: path.to_owned(),
    })
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn resolve(base: &str, location: &str) -> Result<String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_owned());
    }
    let parts =
        split(base).ok_or_else(|| Error::Environment(format!("{base} is not an absolute URL")))?;
    if location.starts_with("//") {
        return Err(Error::Environment(format!(
            "{base} redirected to the protocol-relative URL {location}"
        )));
    }
    if location.starts_with('/') {
        return Ok(format!(
            "{}://{}{}",
            parts.scheme, parts.authority, location
        ));
    }
    let directory = match parts.path.rfind('/') {
        Some(index) => &parts.path[..=index],
        None => "/",
    };
    Ok(format!(
        "{}://{}{}{}",
        parts.scheme, parts.authority, directory, location
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_and_https_are_enforced_before_any_request() {
        let policy = HttpPolicy::secure();
        assert!(check_url("https://github.com/a/b", &policy).is_ok());
        assert!(check_url("http://github.com/a/b", &policy).is_err());
        assert!(check_url("https://example.com/a", &policy).is_err());
        assert!(check_url("file:///etc/passwd", &policy).is_err());
        let tests = HttpPolicy::loopback_for_tests();
        assert!(check_url("http://127.0.0.1:8080/a", &tests).is_ok());
        assert!(check_url("http://localhost:8080/a", &tests).is_ok());
        assert!(check_url("http://example.com/a", &tests).is_err());
    }

    #[test]
    fn redirects_resolve_against_the_request() {
        assert_eq!(
            resolve("https://github.com/a/b.tar.gz", "/c/d").unwrap(),
            "https://github.com/c/d"
        );
        assert_eq!(
            resolve("https://github.com/a/b.tar.gz", "e/f").unwrap(),
            "https://github.com/a/e/f"
        );
        assert!(resolve("https://github.com/a", "//evil.test/x").is_err());
    }
}
