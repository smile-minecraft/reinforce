//! Downloading one pinned file over HTTPS.
//!
//! The download path is deliberately small: HTTPS only, a fixed host
//! allowlist, redirects followed by hand so every hop is checked against the
//! same rules, no environment proxy, a deadline and a hard size limit. The
//! bytes are only handed to the extractor after their SHA-256 matches the value
//! pinned in the manifest.
//!
//! URLs are parsed with the `url` crate, so userinfo (`https://github.com@evil`)
//! and non-default ports are rejected instead of being read as a host name.
//! Tests may point the same code at a loopback HTTP server through
//! [`HttpPolicy::loopback_for_tests`], which is a library API only. The CLI has
//! no flag or environment variable that weakens these rules.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use url::Url;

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

/// Which hosts a download may reach. The tool list is the narrow one; model
/// downloads additionally accept Hugging Face, ModelScope and Datalab's artifact
/// host, with their CDN hosts (the pinned SHA-256 is what actually decides
/// whether the bytes are accepted). ModelScope is on the list because RapidOCR
/// publishes its ONNX checkpoints only there, and `models.datalab.to` because
/// Marker fetches its rendering font from there; both are the upstream hosts the
/// libraries themselves use. Font downloads accept raw.githubusercontent.com,
/// which serves one pinned file without a release archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hosts {
    Tools,
    Models,
    Assets,
}

/// Transport rules. The secure value is the only one the CLI can construct.
#[derive(Debug, Clone)]
pub struct HttpPolicy {
    allow_loopback_http: bool,
    timeout: Duration,
    hosts: Hosts,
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
            hosts: Hosts::Tools,
        }
    }

    /// Font downloads: the tool hosts plus the raw content host of the
    /// repository that publishes the font, for a single pinned file.
    pub fn for_assets() -> Self {
        Self {
            allow_loopback_http: false,
            timeout: Duration::from_secs(600),
            hosts: Hosts::Assets,
        }
    }

    /// Model downloads: Hugging Face, ModelScope and Datalab hosts, pinned
    /// hashes and a deadline that covers a multi-gigabyte file on a slow
    /// connection.
    pub fn for_models() -> Self {
        Self {
            allow_loopback_http: false,
            timeout: Duration::from_secs(60 * 60),
            hosts: Hosts::Models,
        }
    }

    /// Library-only policy for tests: plain HTTP is accepted for loopback
    /// hosts, everything else keeps the production rules.
    #[doc(hidden)]
    pub fn loopback_for_tests() -> Self {
        Self {
            allow_loopback_http: true,
            timeout: Duration::from_secs(30),
            hosts: Hosts::Tools,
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

/// Streams the same pinned download to disk while hashing it, so a model file
/// of a gigabyte never has to fit in memory. The size and hash rules are those
/// of [`fetch`].
pub fn fetch_file(download: &Download, destination: &Path, policy: &HttpPolicy) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| Error::io(parent.display(), error))?;
    }
    let written = (|| -> Result<()> {
        let (body, url) = open_body(download, policy)?;
        let limit = download.size.saturating_add(1);
        let mut reader = body.into_with_config().limit(limit).reader();
        let mut file = fs::File::create(destination)
            .map_err(|error| Error::io(destination.display(), error))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let read = std::io::Read::read(&mut reader, &mut buffer)
                .map_err(|error| Error::Environment(format!("cannot read {url}: {error}")))?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > download.size {
                return Err(Error::Environment(format!(
                    "{url} produced more than the {} bytes the manifest allows; refusing the download",
                    download.size
                )));
            }
            hasher.update(&buffer[..read]);
            file.write_all(&buffer[..read])
                .map_err(|error| Error::io(destination.display(), error))?;
        }
        file.sync_all()
            .map_err(|error| Error::io(destination.display(), error))?;
        if total != download.size {
            return Err(Error::Environment(format!(
                "{url} produced {total} bytes but the manifest expects {}; refusing the download",
                download.size
            )));
        }
        let actual = hex(&hasher.finalize());
        if actual != download.sha256.to_ascii_lowercase() {
            return Err(Error::Environment(format!(
                "{url} does not match its pinned SHA-256: expected {}, got {actual}. The download was discarded",
                download.sha256
            )));
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(destination);
    }
    written
}

fn download_bytes(download: &Download, policy: &HttpPolicy) -> Result<Vec<u8>> {
    let (body, url) = open_body(download, policy)?;
    let limit = download.size.saturating_add(1);
    let mut reader = body.into_with_config().limit(limit).reader();
    let mut bytes = Vec::with_capacity(download.size.min(16 * 1024 * 1024) as usize);
    std::io::Read::read_to_end(&mut reader, &mut bytes)
        .map_err(|error| Error::Environment(format!("cannot read {url}: {error}")))?;
    if bytes.len() as u64 != download.size {
        return Err(Error::Environment(format!(
            "{url} produced {} bytes but the manifest expects {}; refusing the download",
            bytes.len(),
            download.size
        )));
    }
    Ok(bytes)
}

/// Follows redirects (checking every hop) and returns the body of a `200`.
fn open_body(download: &Download, policy: &HttpPolicy) -> Result<(ureq::Body, String)> {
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
    let mut current = check_url(&download.url, policy)?;
    for _ in 0..=MAX_REDIRECTS {
        if Instant::now() >= deadline {
            return Err(Error::Environment(format!(
                "downloading {} took longer than {} seconds",
                download.url,
                policy.timeout.as_secs()
            )));
        }
        let response = agent
            .get(current.as_str())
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
            current = current.join(&location).map_err(|error| {
                Error::Environment(format!(
                    "{current} redirected to `{location}`, which is not a URL: {error}"
                ))
            })?;
            check_url(current.as_str(), policy)?;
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
        return Ok((response.into_body(), current.to_string()));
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
fn check_url(raw: &str, policy: &HttpPolicy) -> Result<Url> {
    let url = Url::parse(raw)
        .map_err(|error| Error::Environment(format!("{raw} is not an absolute URL: {error}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Environment(format!(
            "{raw} contains credentials, which downloads never accept"
        )));
    }
    let host = url
        .host_str()
        .ok_or_else(|| Error::Environment(format!("{raw} has no host")))?
        .to_ascii_lowercase();
    let loopback = is_loopback(&host);
    match url.scheme() {
        "https" => {}
        "http" if loopback && policy.allow_loopback_http => {}
        "http" => {
            return Err(Error::Environment(format!(
                "{raw} uses plain HTTP; downloads are HTTPS only"
            )));
        }
        other => {
            return Err(Error::Environment(format!(
                "{raw} uses the unsupported scheme `{other}`"
            )));
        }
    }
    if let Some(port) = url.port() {
        // `Url::port` is None for the scheme's default port, so a value here is
        // always a non-default port.
        if !(loopback && policy.allow_loopback_http) {
            return Err(Error::Environment(format!(
                "{raw} uses the non-default port {port}; downloads use the standard port"
            )));
        }
    }
    if loopback {
        if !policy.allow_loopback_http {
            return Err(Error::Environment(format!(
                "{raw} points at a loopback host, which only tests may download from"
            )));
        }
    } else if !allowed_host(&host, policy.hosts) {
        let list = match policy.hosts {
            Hosts::Tools => ALLOWED_HOSTS.join(", "),
            Hosts::Models => format!(
                "{} and huggingface.co, *.huggingface.co, hf.co, *.hf.co, modelscope.cn, *.modelscope.cn, models.datalab.to",
                ALLOWED_HOSTS.join(", ")
            ),
            Hosts::Assets => format!("{} and raw.githubusercontent.com", ALLOWED_HOSTS.join(", ")),
        };
        return Err(Error::Environment(format!(
            "{raw} points at `{host}`, which is not on the download allowlist ({list})"
        )));
    }
    Ok(url)
}

/// Hugging Face serves files from the main site and from regional CDN hosts
/// under `hf.co`; the pinned SHA-256, not the host name, is what proves the
/// bytes.
fn allowed_host(host: &str, hosts: Hosts) -> bool {
    if ALLOWED_HOSTS.contains(&host) {
        return true;
    }
    match hosts {
        Hosts::Tools => false,
        Hosts::Assets => host == "raw.githubusercontent.com",
        Hosts::Models => {
            host == "huggingface.co"
                || host.ends_with(".huggingface.co")
                || host == "hf.co"
                || host.ends_with(".hf.co")
                || host == "modelscope.cn"
                || host.ends_with(".modelscope.cn")
                || host == "models.datalab.to"
        }
    }
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_https_userinfo_ports_and_loopback_are_enforced() {
        let policy = HttpPolicy::secure();
        assert!(check_url("https://github.com/a/b", &policy).is_ok());
        assert!(check_url("http://github.com/a/b", &policy).is_err());
        assert!(check_url("https://example.com/a", &policy).is_err());
        assert!(check_url("file:///etc/passwd", &policy).is_err());
        // The host is `evil.example`, not `github.com`.
        assert!(check_url("https://github.com:x@evil.example/a", &policy).is_err());
        assert!(check_url("https://github.com:8443/a", &policy).is_err());
        assert!(check_url("https://127.0.0.1/a", &policy).is_err());
        // Model downloads reach both registries, and nothing else new.
        let models = HttpPolicy::for_models();
        for good in [
            "https://huggingface.co/docling-project/docling-models/resolve/abc/config.json",
            "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/a.onnx",
            "https://modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/a.onnx",
            "https://models.datalab.to/artifacts/GoNotoCurrent-Regular.ttf",
        ] {
            assert!(check_url(good, &models).is_ok(), "{good}");
        }
        for bad in [
            "https://modelscope.cn.evil.example/a",
            "https://evilmodelscope.cn/a",
            "https://models.datalab.to.evil.example/a",
            "https://example.com/a",
        ] {
            assert!(check_url(bad, &models).is_err(), "{bad}");
        }
        assert!(
            check_url(
                "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/a.onnx",
                &policy
            )
            .is_err(),
            "tool downloads must not reach a model registry"
        );
        let tests = HttpPolicy::loopback_for_tests();
        assert!(check_url("http://127.0.0.1:8080/a", &tests).is_ok());
        assert!(check_url("http://localhost:8080/a", &tests).is_ok());
        assert!(check_url("http://example.com/a", &tests).is_err());
        // A loopback test server may use a dynamic port, but never credentials.
        assert!(check_url("http://user@127.0.0.1:8080/a", &tests).is_err());
    }

    #[test]
    fn redirects_are_joined_and_rechecked() {
        let base = Url::parse("https://github.com/a/b.tar.gz").expect("base");
        assert_eq!(
            base.join("/c/d").expect("absolute").as_str(),
            "https://github.com/c/d"
        );
        assert_eq!(
            base.join("e/f").expect("relative").as_str(),
            "https://github.com/a/e/f"
        );
        let policy = HttpPolicy::secure();
        assert!(
            check_url(
                base.join("//evil.example/x")
                    .expect("scheme-relative")
                    .as_str(),
                &policy
            )
            .is_err()
        );
    }
}
