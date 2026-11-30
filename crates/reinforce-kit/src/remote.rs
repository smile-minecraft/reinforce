//! The HTTP side of `push`.
//!
//! The rules are the download path's rules, kept in one place so a bearer token
//! cannot travel somewhere unintended:
//!
//! * HTTPS only, except plain HTTP on a loopback host (a local development
//!   server). URLs never carry credentials.
//! * Redirects are never followed; a 3xx is an error.
//! * Environment proxies are disabled, so the token cannot be sent to one.
//! * Every request has a deadline and a hard response-size limit.
//! * Error bodies are truncated and scrubbed of the token before they appear in
//!   a message.
//!
//! [`Token`] only leaves this module through the `Authorization` header.

use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::Body;
use ureq::http::Response;
use url::Url;

use crate::error::{Error, Result};
use crate::secret::Token;

/// Largest JSON response accepted from an entity, proposal or list endpoint.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Largest upload response accepted; it is one resource row.
const MAX_UPLOAD_RESPONSE_BYTES: u64 = 1024 * 1024;
/// Longest error body quoted back to the user.
const MAX_ERROR_BYTES: usize = 500;
/// The server refuses files above 64 MiB; refuse them before building a body.
pub const MAX_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;

/// A validated server origin: scheme, host and optional port only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin(String);

impl Origin {
    /// Parses `raw` and applies the transport rules. `allow_loopback_http` is
    /// true for the CLI (a local server may run without TLS) and false for
    /// library defaults.
    pub fn parse(raw: &str, allow_loopback_http: bool) -> Result<Self> {
        let url = Url::parse(raw.trim())
            .map_err(|error| Error::Usage(format!("`{raw}` is not an absolute URL: {error}")))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Usage(format!(
                "`{raw}` contains credentials; the server URL must not"
            )));
        }
        let host = url
            .host_str()
            .ok_or_else(|| Error::Usage(format!("`{raw}` has no host")))?
            .to_ascii_lowercase();
        let loopback = is_loopback(&host);
        match url.scheme() {
            "https" => {}
            "http" if loopback && allow_loopback_http => {}
            "http" => {
                return Err(Error::Usage(format!(
                    "`{raw}` uses plain HTTP; only https is accepted, except on a loopback host"
                )));
            }
            other => {
                return Err(Error::Usage(format!(
                    "`{raw}` uses the unsupported scheme `{other}`"
                )));
            }
        }
        if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Usage(format!(
                "`{raw}` must be the server origin; drop the path, query and fragment"
            )));
        }
        Ok(Self(url.origin().ascii_serialization()))
    }

    /// Normalized `scheme://host[:port]`, without a trailing slash.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn url(&self, path: &str) -> String {
        debug_assert!(path.starts_with('/'));
        format!("{}{path}", self.0)
    }
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// Outcome of a GET where "does not exist" and "not allowed" are meaningful.
#[derive(Debug)]
pub enum Fetched<T> {
    Found(T),
    /// HTTP 404: the row does not exist, or the policy hides it.
    Missing,
    /// HTTP 403 with a scrubbed, truncated explanation.
    Denied(String),
}

/// A multipart form for `POST /api/resources/upload`, copied from a compiled
/// resource entity.
#[derive(Debug, Clone, Default)]
pub struct UploadFields {
    pub title: String,
    pub kind: String,
    pub page_count: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub license: Option<String>,
    pub attribution_url: Option<String>,
    pub attribution_notice: Option<String>,
    pub sensitivity: Option<String>,
    pub export_policy: Option<String>,
}

/// Blocking HTTP client bound to one origin and one token.
pub struct Client {
    agent: ureq::Agent,
    origin: Origin,
    token: Token,
}

impl Client {
    pub fn new(origin: Origin, token: Token, timeout: Duration) -> Self {
        // Proxy variables are read by ureq by default; a bearer token must not
        // be handed to whatever proxy the environment points at.
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .https_only(false)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_redirects_will_error(false)
            .timeout_global(Some(timeout))
            .timeout_connect(Some(Duration::from_secs(15)))
            .user_agent(concat!("reinforce-kit/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            origin,
            token,
        }
    }

    pub fn origin(&self) -> &str {
        self.origin.as_str()
    }

    /// The header value; the only place the token leaves [`Token`].
    fn bearer(&self) -> String {
        format!("Bearer {}", self.token.expose())
    }

    /// GET expecting JSON. Missing and denied answers are values, not errors.
    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Fetched<T>> {
        let response = self.call(
            self.agent
                .get(self.origin.url(path))
                .header("authorization", self.bearer())
                .call(),
        )?;
        let status = response.status().as_u16();
        match status {
            200..=299 => {
                let bytes = self.read_body(response, path, MAX_JSON_BYTES)?;
                let value = serde_json::from_slice(&bytes).map_err(|error| {
                    Error::Environment(format!(
                        "{} answered with JSON this build cannot read: {error}",
                        self.origin.url(path)
                    ))
                })?;
                Ok(Fetched::Found(value))
            }
            404 => Ok(Fetched::Missing),
            403 => Ok(Fetched::Denied(self.read_error(response))),
            401 => Err(Error::Environment(format!(
                "the server rejected the token (HTTP 401){}",
                self.read_error(response)
            ))),
            other => Err(Error::Environment(format!(
                "{} answered HTTP {other}{}",
                self.origin.url(path),
                self.read_error(response)
            ))),
        }
    }

    /// GET expecting a list; used for proposal listings.
    pub fn get_list<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>> {
        match self.get(path)? {
            Fetched::Found(items) => Ok(items),
            Fetched::Missing => Err(Error::Environment(format!(
                "{} does not exist on this server",
                self.origin.url(path)
            ))),
            Fetched::Denied(message) => Err(Error::Environment(format!(
                "the token may not list proposals on this server{message}"
            ))),
        }
    }

    /// POST JSON and return the decoded response.
    pub fn post_json<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        let payload = serde_json::to_vec(body)
            .map_err(|error| Error::Environment(format!("cannot encode the request: {error}")))?;
        self.post_bytes(path, "application/json", &payload, MAX_JSON_BYTES)
    }

    fn post_bytes<T: DeserializeOwned>(
        &self,
        path: &str,
        content_type: &str,
        body: &[u8],
        limit: u64,
    ) -> Result<T> {
        let request = self
            .agent
            .post(self.origin.url(path))
            .header("authorization", self.bearer())
            .header("content-type", content_type);
        let response = self.call(request.send(body))?;
        let status = response.status().as_u16();
        if !(200..=299).contains(&status) {
            let message = self.read_error(response);
            let detail = match status {
                401 => "the server rejected the token (HTTP 401)",
                403 => "the token may not perform this request (HTTP 403)",
                404 => "the endpoint does not exist on this server (HTTP 404)",
                413 => "the request body is too large (HTTP 413)",
                422 => {
                    "the server rejected the request contents (HTTP 422); the details name the field. A referenced image must be uploaded before the proposal that uses it"
                }
                _ => "the request failed",
            };
            return Err(Error::Environment(format!(
                "{detail} at {}: {}{message}",
                self.origin.url(path),
                status
            )));
        }
        let bytes = self.read_body(response, path, limit)?;
        serde_json::from_slice(&bytes).map_err(|error| {
            Error::Environment(format!(
                "{} answered with JSON this build cannot read: {error}",
                self.origin.url(path)
            ))
        })
    }

    /// Uploads one blob with its metadata. Returns the stored resource row.
    pub fn upload(&self, bytes: &[u8], fields: &UploadFields) -> Result<Value> {
        if bytes.is_empty() {
            return Err(Error::Environment(
                "refusing to upload an empty file".to_owned(),
            ));
        }
        if bytes.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(Error::Environment(format!(
                "{} is larger than the 64 MiB upload limit",
                fields.title
            )));
        }
        let boundary = boundary_for(bytes);
        let body = multipart_body(&boundary, fields, bytes);
        self.post_bytes(
            "/api/resources/upload",
            &format!("multipart/form-data; boundary={boundary}"),
            &body,
            MAX_UPLOAD_RESPONSE_BYTES,
        )
    }

    fn call(
        &self,
        sent: std::result::Result<Response<Body>, ureq::Error>,
    ) -> Result<Response<Body>> {
        let response = sent.map_err(|error| {
            Error::Environment(format!(
                "cannot reach the server at {}: {}",
                self.origin.as_str(),
                scrub(&error.to_string(), &self.token)
            ))
        })?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("(no Location header)");
            let location = truncate(&scrub(location, &self.token), 200);
            return Err(Error::Environment(format!(
                "{} answered HTTP {status} and redirected to {location}; redirects are never followed because the token must not travel to another origin",
                self.origin.as_str()
            )));
        }
        Ok(response)
    }

    fn read_body(&self, mut response: Response<Body>, path: &str, limit: u64) -> Result<Vec<u8>> {
        response
            .body_mut()
            .with_config()
            .limit(limit + 1)
            .read_to_vec()
            .map_err(|error| {
                Error::Environment(format!(
                    "cannot read the response from {}: {error}",
                    self.origin.url(path)
                ))
            })
            .and_then(|bytes| {
                if bytes.len() as u64 > limit {
                    Err(Error::Environment(format!(
                        "{} answered more than {limit} bytes; refusing to read further",
                        self.origin.url(path)
                    )))
                } else {
                    Ok(bytes)
                }
            })
    }

    /// A body that cannot be read is not worth failing over: the status code
    /// already explains the failure.
    fn read_error(&self, mut response: Response<Body>) -> String {
        let bytes = response
            .body_mut()
            .with_config()
            .limit(8 * 1024)
            .read_to_vec()
            .unwrap_or_default();
        let text = scrub(&String::from_utf8_lossy(&bytes), &self.token);
        if text.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", truncate(&text, MAX_ERROR_BYTES))
        }
    }
}

/// Collapses a message to one line, drops control characters and replaces any
/// occurrence of the token with `[redacted]`.
fn scrub(text: &str, token: &Token) -> String {
    let without_token = text.replace(token.expose(), "[redacted]");
    let mut output = String::with_capacity(without_token.len());
    let mut space = false;
    for character in without_token.chars() {
        if character.is_control() || character.is_whitespace() {
            if !space {
                output.push(' ');
                space = true;
            }
        } else {
            output.push(character);
            space = false;
        }
    }
    output.trim().to_owned()
}

fn truncate(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// A boundary derived from the content with a counter, checked against the
/// bytes so it can never appear inside them.
fn boundary_for(bytes: &[u8]) -> String {
    let mut counter = 0_u32;
    loop {
        let digest = Sha256::digest(bytes);
        let tag: String = digest
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let candidate = format!("reinforce-kit-upload-{tag}-{counter}");
        if !contains(bytes, candidate.as_bytes()) {
            return candidate;
        }
        counter += 1;
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn multipart_body(boundary: &str, fields: &UploadFields, bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 512);
    let width = fields.width.map(|value| value.to_string());
    let height = fields.height.map(|value| value.to_string());
    let text_fields: [(&str, Option<&str>); 9] = [
        ("title", Some(fields.title.as_str())),
        ("kind", Some(fields.kind.as_str())),
        ("license", fields.license.as_deref()),
        ("attribution_url", fields.attribution_url.as_deref()),
        ("attribution_notice", fields.attribution_notice.as_deref()),
        ("sensitivity", fields.sensitivity.as_deref()),
        ("export_policy", fields.export_policy.as_deref()),
        ("width", width.as_deref()),
        ("height", height.as_deref()),
    ];
    for (name, value) in text_fields {
        let Some(value) = value else { continue };
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    if let Some(page_count) = fields.page_count {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"page_count\"\r\n\r\n{page_count}\r\n"
            )
            .as_bytes(),
        );
    }
    // The file field goes last so the server finishes streaming text before it
    // starts writing the temporary blob.
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_strict_about_transport_and_shape() {
        assert_eq!(
            Origin::parse("https://example.test", false)
                .expect("https")
                .as_str(),
            "https://example.test"
        );
        assert_eq!(
            Origin::parse("https://example.test:8443/", true)
                .expect("port")
                .as_str(),
            "https://example.test:8443"
        );
        assert_eq!(
            Origin::parse("http://127.0.0.1:8080/", true)
                .expect("loopback")
                .as_str(),
            "http://127.0.0.1:8080"
        );
        for rejected in [
            "http://example.test",
            "https://user:pw@example.test",
            "https://user@example.test",
            "ftp://example.test",
            "https://example.test/api",
            "https://example.test?x=1",
            "file:///etc/passwd",
        ] {
            let result = Origin::parse(rejected, true);
            assert!(result.is_err(), "{rejected} must be rejected");
        }
        assert!(Origin::parse("http://127.0.0.1:8080", false).is_err());
    }

    #[test]
    fn a_boundary_never_appears_inside_the_uploaded_bytes() {
        let body = b"prefix reinforce-kit-upload-0 suffix";
        let boundary = boundary_for(body);
        assert!(!contains(body, boundary.as_bytes()));
        assert!(boundary.starts_with("reinforce-kit-upload-"));
    }

    #[test]
    fn multipart_bodies_carry_only_the_fields_with_values() {
        let fields = UploadFields {
            title: "figure.svg".to_owned(),
            kind: "image".to_owned(),
            width: Some(640),
            ..UploadFields::default()
        };
        let body = multipart_body("boundary", &fields, b"<svg/>");
        let text = String::from_utf8(body).expect("utf8 multipart");
        assert!(text.contains("name=\"title\""));
        assert!(text.contains("figure.svg"));
        assert!(text.contains("name=\"width\"\r\n\r\n640"));
        assert!(!text.contains("name=\"page_count\""));
        assert!(!text.contains("name=\"license\""));
        assert!(text.ends_with("--boundary--\r\n"));
        assert!(text.contains("\r\n\r\n<svg/>\r\n"));
    }

    #[test]
    fn error_text_is_scrubbed_and_truncated() {
        let token = Token::parse("abcdef0123456789").expect("token");
        let scrubbed = scrub("bad\ntoken abcdef0123456789 leaked", &token);
        assert_eq!(scrubbed, "bad token [redacted] leaked");
        let long = "x".repeat(2000);
        assert!(truncate(&long, 10).ends_with('…'));
        assert_eq!(truncate("short", 10), "short");
    }
}
