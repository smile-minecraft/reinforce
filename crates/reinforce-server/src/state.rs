use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, header};
use reinforce_core::auth::{
    create_user, delete_setting, get_setting, owner_exists, set_setting, user_by_id,
};
use reinforce_core::{Database, QuizSession, Timestamp, UserId};
use serde_json::Value;
use tokio::task::spawn_blocking;
use uuid::Uuid;

use crate::auth::{hash_token, random_token};
use crate::config::{AuthMode, ServeArgs};
use crate::error::{ApiError, ApiResult};

const OWNER_SETTING: &str = "owner_user_id";
const SETUP_TOKEN_SETTING: &str = "owner_setup_token_hash";
pub const SESSION_IDLE_SECONDS: u64 = 30 * 60;

/// Dynamic client registration is unauthenticated by design, so it is the one
/// endpoint that needs a ceiling on how often a single address may call it.
const REGISTRATION_LIMIT: u32 = 10;
const REGISTRATION_WINDOW: Duration = Duration::from_secs(60);

/// Failed logins allowed per account before it is answered with 429.
pub const LOGIN_ACCOUNT_LIMIT: u32 = 5;
/// Failed logins allowed per source address before it is answered with 429.
pub const LOGIN_IP_LIMIT: u32 = 20;
const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);

/// Ceiling for tracked keys before expired windows are swept, so a client that
/// rotates keys cannot grow the map without bound.
const MAX_TRACKED_KEYS: usize = 10_000;

/// Fixed-window rate limiter keyed by caller address.
///
/// Every window is one counter with the instant it opened, so the map holds at
/// most one entry per address seen in the current window and old entries are
/// dropped as they are revisited.
#[derive(Debug)]
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    windows: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            windows: Mutex::new(HashMap::new()),
        }
    }

    pub fn registration() -> Self {
        Self::new(REGISTRATION_LIMIT, REGISTRATION_WINDOW)
    }

    pub fn login_account() -> Self {
        Self::new(LOGIN_ACCOUNT_LIMIT, LOGIN_WINDOW)
    }

    pub fn login_ip() -> Self {
        Self::new(LOGIN_IP_LIMIT, LOGIN_WINDOW)
    }

    /// Keeps the map bounded when keys are attacker-chosen: expired windows are
    /// dropped first, and at the ceiling the oldest live window makes room.
    fn sweep(&self, windows: &mut HashMap<String, (Instant, u32)>, now: Instant) {
        if windows.len() < MAX_TRACKED_KEYS {
            return;
        }
        windows.retain(|_, (started, _)| now.duration_since(*started) < self.window);
        if windows.len() >= MAX_TRACKED_KEYS
            && let Some(oldest) = windows
                .iter()
                .min_by_key(|(_, (started, _))| *started)
                .map(|(key, _)| key.clone())
        {
            windows.remove(&oldest);
        }
    }

    /// Counts one attempt against `key` and reports whether it stays within the
    /// current window. A poisoned lock refuses the attempt instead of granting
    /// an unbounded number of registrations.
    pub fn check(&self, key: &str) -> bool {
        self.record(key).is_ok()
    }

    /// Counts one attempt against `key`, returning how long the caller must
    /// wait when the window budget is already spent. A poisoned lock refuses
    /// the attempt for one full window.
    pub fn record(&self, key: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let Ok(mut windows) = self.windows.lock() else {
            return Err(self.window);
        };
        self.sweep(&mut windows, now);
        let entry = windows.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        if entry.1 <= self.limit {
            Ok(())
        } else {
            Err(self.retry_after(entry, now))
        }
    }

    /// Reports whether `key` may still attempt without counting anything.
    pub fn peek(&self, key: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let Ok(windows) = self.windows.lock() else {
            return Err(self.window);
        };
        let Some(entry) = windows.get(key) else {
            return Ok(());
        };
        if now.duration_since(entry.0) >= self.window || entry.1 < self.limit {
            Ok(())
        } else {
            Err(self.retry_after(entry, now))
        }
    }

    fn retry_after(&self, entry: &(Instant, u32), now: Instant) -> Duration {
        self.window
            .saturating_sub(now.duration_since(entry.0))
            .max(Duration::from_secs(1))
    }

    /// Forgets the window for `key`, so the next attempt starts fresh.
    pub fn reset(&self, key: &str) {
        if let Ok(mut windows) = self.windows.lock() {
            windows.remove(key);
        }
    }
}

#[derive(Clone)]
pub struct Store {
    database: Arc<Mutex<Database>>,
}

impl Store {
    pub fn new(database: Database) -> Self {
        Self {
            database: Arc::new(Mutex::new(database)),
        }
    }

    /// Runs synchronous core code on a blocking thread. All database work in
    /// the server goes through this single seam so a pool can replace it later.
    pub async fn call<F, T>(&self, operation: F) -> ApiResult<T>
    where
        F: FnOnce(&mut Database) -> ApiResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let database = Arc::clone(&self.database);
        spawn_blocking(move || {
            let mut guard = database
                .lock()
                .map_err(|_| ApiError::internal("database lock is poisoned"))?;
            operation(&mut guard)
        })
        .await
        .map_err(|error| ApiError::internal(format!("blocking task failed: {error}")))?
    }
}

#[derive(Debug)]
pub struct SessionSlot {
    pub user_id: UserId,
    pub session: QuizSession,
    pub touched: Instant,
    pub persisted: bool,
    pub finish_result: Option<Value>,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub blobs: PathBuf,
    pub fonts: PathBuf,
    pub auth_mode: AuthMode,
    /// The `--host` value, accepted as a `Host` header in single-auth mode.
    pub bind_host: String,
    pub owner_id: UserId,
    /// Configured public base URL, or `None` to follow the request headers.
    pub public_url: Option<String>,
    /// Whether RFC 7591 dynamic client registration is open.
    pub oauth_dcr: bool,
    pub oauth_register_limit: Arc<RateLimiter>,
    /// Whether `X-Forwarded-*` headers come from a reverse proxy we operate.
    /// Off by default: without it those headers are client-controlled.
    pub trust_proxy: bool,
    pub login_account_limit: Arc<RateLimiter>,
    pub login_ip_limit: Arc<RateLimiter>,
    pub sessions: Arc<Mutex<HashMap<String, SessionSlot>>>,
}

impl AppState {
    pub async fn open(config: &ServeArgs) -> ApiResult<Self> {
        if let Some(parent) = config.db.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        tokio::fs::create_dir_all(&config.blobs).await?;
        let database = Database::open(&config.db)?;
        let store = Store::new(database);

        let auth_mode = config.auth;
        let owner_id = store
            .call(move |database| {
                let connection = database.connection_mut();
                let mut owner = match get_setting(connection, OWNER_SETTING)? {
                    Some(value) => match value.parse::<UserId>() {
                        Ok(id) => id,
                        Err(_) => create_owner(connection)?,
                    },
                    None => create_owner(connection)?,
                };
                if user_by_id(connection, &owner)?.is_none() {
                    owner = create_owner(connection)?;
                }
                if auth_mode == AuthMode::Invite {
                    if owner_exists(connection)? {
                        delete_setting(connection, SETUP_TOKEN_SETTING)?;
                    } else {
                        let token = random_token(32);
                        set_setting(connection, SETUP_TOKEN_SETTING, &hash_token(&token))?;
                        println!("One-time owner setup token: {token}");
                    }
                }
                Ok(owner)
            })
            .await?;

        Ok(Self {
            store,
            blobs: config.blobs.clone(),
            fonts: config.fonts.clone(),
            auth_mode,
            bind_host: config.host.clone(),
            owner_id,
            public_url: None,
            oauth_dcr: true,
            oauth_register_limit: Arc::new(RateLimiter::registration()),
            trust_proxy: false,
            login_account_limit: Arc::new(RateLimiter::login_account()),
            login_ip_limit: Arc::new(RateLimiter::login_ip()),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Absolute base URL for links handed to a client: the configured public
    /// URL when there is one, otherwise the scheme a proxy forwarded plus the
    /// `Host` it forwarded to.
    pub fn base_url(&self, headers: &HeaderMap) -> String {
        request_base_url(self.public_url.as_deref(), &self.bind_host, headers)
    }

    pub async fn with_db<F, T>(&self, operation: F) -> ApiResult<T>
    where
        F: FnOnce(&mut Database) -> ApiResult<T> + Send + 'static,
        T: Send + 'static,
    {
        self.store.call(operation).await
    }

    pub fn new_session_id() -> String {
        Uuid::now_v7().to_string()
    }

    pub fn cleanup_sessions(&self) {
        let mut sessions = match self.sessions.lock() {
            Ok(sessions) => sessions,
            Err(_) => return,
        };
        let idle = Duration::from_secs(SESSION_IDLE_SECONDS);
        sessions.retain(|_, slot| slot.touched.elapsed() < idle);
    }

    pub fn blob_path(&self, sha256: &str) -> PathBuf {
        let prefix = sha256.get(..2).unwrap_or("xx");
        Path::new(&self.blobs).join(prefix).join(sha256)
    }
}

fn create_owner(connection: &mut rusqlite::Connection) -> ApiResult<UserId> {
    let id = create_user(connection, "owner", Timestamp::now())?;
    set_setting(connection, OWNER_SETTING, &id.as_str())?;
    Ok(id)
}

/// Resolves the origin an external client should use for this server.
///
/// A configured public URL wins outright: behind a proxy the forwarded headers
/// are attacker-controlled, and the explicit value is the only trustworthy
/// source. Without one the scheme comes from `X-Forwarded-Proto` (first value,
/// as a proxy chain appends) and the authority from `Host`, falling back to
/// plain HTTP on the configured bind address.
pub fn request_base_url(configured: Option<&str>, bind_host: &str, headers: &HeaderMap) -> String {
    if let Some(public) = configured {
        return public.trim_end_matches('/').to_owned();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|host| !host.is_empty());
    let Some(host) = host else {
        return format!("http://{bind_host}");
    };
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(',').next().unwrap_or_default().trim())
        .map(str::to_ascii_lowercase)
        .filter(|scheme| matches!(scheme.as_str(), "http" | "https"))
        .unwrap_or_else(|| "http".to_owned());
    format!("{scheme}://{host}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(host: Option<&str>, forwarded: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(host) = host {
            headers.insert(header::HOST, HeaderValue::from_str(host).expect("host"));
        }
        if let Some(forwarded) = forwarded {
            headers.insert(
                "x-forwarded-proto",
                HeaderValue::from_str(forwarded).expect("proto"),
            );
        }
        headers
    }

    #[test]
    fn configured_public_url_wins_over_forwarded_headers() {
        assert_eq!(
            request_base_url(
                Some("https://reinforce.example.org/"),
                "127.0.0.1",
                &headers(Some("attacker.example"), Some("http"))
            ),
            "https://reinforce.example.org"
        );
    }

    #[test]
    fn base_url_follows_forwarded_proto_and_host() {
        assert_eq!(
            request_base_url(
                None,
                "127.0.0.1",
                &headers(Some("cmu-learn.example"), Some("https"))
            ),
            "https://cmu-learn.example"
        );
        assert_eq!(
            request_base_url(None, "127.0.0.1", &headers(Some("127.0.0.1:2486"), None)),
            "http://127.0.0.1:2486"
        );
        // Only a known scheme is accepted, and a proxy list keeps its first hop.
        assert_eq!(
            request_base_url(None, "127.0.0.1", &headers(Some("host"), Some("gopher"))),
            "http://host"
        );
        assert_eq!(
            request_base_url(
                None,
                "127.0.0.1",
                &headers(Some("host"), Some("https, http"))
            ),
            "https://host"
        );
        // No Host header at all falls back to the bind address.
        assert_eq!(
            request_base_url(None, "0.0.0.0", &HeaderMap::new()),
            "http://0.0.0.0"
        );
    }

    #[test]
    fn registration_limiter_refuses_attempts_past_the_window_budget() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        assert!(limiter.check("203.0.113.7"));
        assert!(limiter.check("203.0.113.7"));
        assert!(!limiter.check("203.0.113.7"));
        // Another address keeps its own budget.
        assert!(limiter.check("203.0.113.8"));
    }

    #[test]
    fn login_limiter_peeks_records_and_resets() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        assert!(limiter.peek("alice").is_ok());
        assert!(limiter.record("alice").is_ok());
        assert!(limiter.peek("alice").is_ok());
        assert!(limiter.record("alice").is_ok());
        // The budget is spent: peeking reports the wait without counting.
        let retry = limiter.peek("alice").expect_err("window is spent");
        assert!(retry.as_secs() >= 1);
        assert!(limiter.record("alice").is_err());
        // A successful login clears the account window.
        limiter.reset("alice");
        assert!(limiter.peek("alice").is_ok());
        assert!(limiter.record("alice").is_ok());
        // Other keys were never affected.
        assert!(limiter.peek("bob").is_ok());
    }
}
