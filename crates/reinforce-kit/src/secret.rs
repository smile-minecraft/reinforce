//! Bearer tokens for `push`.
//!
//! A token is read from `REINFORCE_TOKEN` first and from the operating system's
//! credential store second. It is never accepted as a command-line argument,
//! never written to a workspace file, never included in a report and never
//! formatted by `Debug`: [`Token`] prints `[redacted]` and only [`Token::expose`]
//! hands out the value, for the one place that sets the request header.
//!
//! The credential store is wrapped in [`SecretStore`] so tests run against an
//! in-memory map instead of the real keychain. On a platform with no native
//! backend the store returns a clear error and nothing is written anywhere.

use std::collections::BTreeMap;

use crate::error::{Error, Result};

/// Environment variable consulted before the credential store.
pub const TOKEN_ENV: &str = "REINFORCE_TOKEN";
/// Names the server explicitly, like `--server`, so the environment token may
/// be used without repeating the flag on every command.
pub const SERVER_ENV: &str = "REINFORCE_SERVER";

/// Service name every keychain entry is stored under.
pub const KEYRING_SERVICE: &str = "reinforce-kit";

/// A bearer token that cannot leak through `Debug` or an error message.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// Validates the token shape: printable ASCII only, no whitespace, at most
    /// 512 bytes. The value itself never appears in the error.
    pub fn parse(value: &str) -> Result<Self> {
        let trimmed = value.trim_end_matches(['\n', '\r']);
        if trimmed.is_empty() {
            return Err(Error::Environment("the token is empty".to_owned()));
        }
        if trimmed.len() > 512 {
            return Err(Error::Environment(
                "the token is longer than 512 bytes; refusing to use it".to_owned(),
            ));
        }
        if !trimmed
            .chars()
            .all(|character| character.is_ascii_graphic())
        {
            return Err(Error::Environment(
                "the token contains whitespace or non-ASCII characters; check the value you provided"
                    .to_owned(),
            ));
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// The value to put in an `Authorization` header. Only the HTTP client calls
    /// this.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Token([redacted])")
    }
}

/// Places a token can be stored between runs.
pub trait SecretStore {
    /// Stored token for `account`, if any.
    fn get(&self, account: &str) -> Result<Option<String>>;
    /// Replaces the stored token.
    fn set(&self, account: &str, value: &str) -> Result<()>;
    /// Removes the stored token; removing a missing entry succeeds.
    fn delete(&self, account: &str) -> Result<()>;
}

/// The platform credential store.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringStore;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        let entry = keyring_entry(account)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(Error::Environment(format!(
                "cannot read the stored token from the system keychain: {}",
                describe(&error)
            ))),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<()> {
        let entry = keyring_entry(account)?;
        entry.set_password(value).map_err(|error| {
            Error::Environment(format!(
                "cannot store the token in the system keychain: {}",
                describe(&error)
            ))
        })
    }

    fn delete(&self, account: &str) -> Result<()> {
        let entry = keyring_entry(account)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(Error::Environment(format!(
                "cannot delete the stored token from the system keychain: {}",
                describe(&error)
            ))),
        }
    }
}

/// Platforms without a native backend report that instead of silently keeping
/// the token somewhere else.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl SecretStore for KeyringStore {
    fn get(&self, _account: &str) -> Result<Option<String>> {
        Err(no_backend())
    }

    fn set(&self, _account: &str, _value: &str) -> Result<()> {
        Err(no_backend())
    }

    fn delete(&self, _account: &str) -> Result<()> {
        Err(no_backend())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn no_backend() -> Error {
    Error::Environment(format!(
        "this platform has no native credential store; set {TOKEN_ENV} for each command instead"
    ))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn keyring_entry(account: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, account).map_err(|error| {
        Error::Environment(format!(
            "cannot reach the system keychain: {}",
            describe(&error)
        ))
    })
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn describe(error: &keyring::Error) -> String {
    // The keyring errors describe the platform call; they never carry the
    // secret, and the secret is not passed to them for storage errors either.
    error.to_string()
}

/// Resolves the token for one server: environment first, keychain second.
///
/// The environment token is only used when the caller explicitly named the
/// server (`--server` or `REINFORCE_SERVER`). A server remembered in `.kit`
/// belongs to the workspace, which may be untrusted, so it may only use the
/// credential stored for exactly that origin.
pub fn resolve(store: &dyn SecretStore, account: &str, allow_environment: bool) -> Result<Token> {
    let environment = if allow_environment {
        std::env::var_os(TOKEN_ENV)
    } else {
        None
    };
    resolve_with(store, account, environment, allow_environment)
}

/// The testable half of [`resolve`]: the environment value is injected instead
/// of read, so a developer's own `REINFORCE_TOKEN` cannot change the result.
fn resolve_with(
    store: &dyn SecretStore,
    account: &str,
    environment: Option<std::ffi::OsString>,
    allow_environment: bool,
) -> Result<Token> {
    if allow_environment && let Some(value) = environment {
        let value = value
            .into_string()
            .map_err(|_| Error::Environment(format!("{TOKEN_ENV} is not valid UTF-8")))?;
        return Token::parse(&value);
    }
    match store.get(account)? {
        Some(value) => Token::parse(&value),
        None if allow_environment => Err(Error::Environment(format!(
            "no token for {account}: set {TOKEN_ENV} or run `reinforce-kit login --server {account}`"
        ))),
        None => Err(Error::Environment(format!(
            "no stored token for {account}; a server remembered in .kit only uses a token from the system keychain. Pass --server or set {SERVER_ENV} to this origin, or run `reinforce-kit login --server {account}`"
        ))),
    }
}

/// Reads a token from standard input only. A terminal is refused: hiding typed
/// input portably would need a second terminal library, and echoing a secret is
/// worse than asking for a pipe.
pub fn read_from_stdin() -> Result<Token> {
    use std::io::{IsTerminal, Read};

    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(Error::Usage(
            "refusing to read the token with the terminal echoing it; pipe it instead, e.g. `printf %s \"$REINFORCE_TOKEN\" | reinforce-kit login --server URL`"
                .to_owned(),
        ));
    }
    let mut text = String::new();
    stdin.lock().read_to_string(&mut text).map_err(|error| {
        Error::Environment(format!("cannot read the token from stdin: {error}"))
    })?;
    Token::parse(&text)
}

/// In-memory store used by tests; the real keychain is never touched.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    values: std::cell::RefCell<BTreeMap<String, String>>,
}

impl MemoryStore {
    pub fn with(account: &str, value: &str) -> Self {
        let store = Self::default();
        store
            .values
            .borrow_mut()
            .insert(account.to_owned(), value.to_owned());
        store
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.values.borrow().get(account).cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<()> {
        self.values
            .borrow_mut()
            .insert(account.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<()> {
        self.values.borrow_mut().remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_the_token() {
        let token = Token::parse("0123456789abcdef0123456789abcdef").expect("token");
        let rendered = format!("{token:?}");
        assert_eq!(rendered, "Token([redacted])");
        assert!(!rendered.contains("0123456789"));
        assert!(!format!("{token:?} {token:?}").contains("abcdef"));
    }

    #[test]
    fn tokens_with_whitespace_or_control_characters_are_rejected() {
        assert!(Token::parse("abc def").is_err());
        assert!(
            Token::parse("abc\ndef").is_err(),
            "only trailing newlines are trimmed"
        );
        assert!(Token::parse("abc\tdef").is_err());
        assert!(Token::parse("tökén").is_err());
        assert!(Token::parse("").is_err());
        assert!(Token::parse(&"a".repeat(513)).is_err());
    }

    #[test]
    fn a_trailing_newline_is_trimmed_but_kept_out_of_errors() {
        let token = Token::parse("0123456789abcdef\n").expect("token");
        assert_eq!(token.expose(), "0123456789abcdef");
    }

    #[test]
    fn the_environment_wins_and_the_store_is_the_fallback() {
        let store = MemoryStore::with("https://example.test", "stored-token");
        let from_store =
            resolve_with(&store, "https://example.test", None, true).expect("store token");
        assert_eq!(from_store.expose(), "stored-token");
        let from_env = resolve_with(
            &store,
            "https://example.test",
            Some(std::ffi::OsString::from("env-token")),
            true,
        )
        .expect("environment token");
        assert_eq!(from_env.expose(), "env-token");
        // Without an explicit server the environment token is ignored.
        let remembered = resolve_with(
            &store,
            "https://example.test",
            Some(std::ffi::OsString::from("env-token")),
            false,
        )
        .expect("stored token");
        assert_eq!(remembered.expose(), "stored-token");
        assert!(resolve_with(&store, "https://other.test", None, true).is_err());
        assert!(
            resolve_with(&store, "https://other.test", None, false)
                .expect_err("no stored token")
                .to_string()
                .contains("REINFORCE_SERVER")
        );
        assert!(store.get("missing").expect("get").is_none());
        store.set("missing", "other").expect("set");
        assert_eq!(store.get("missing").expect("get"), Some("other".to_owned()));
        store.delete("missing").expect("delete");
        assert_eq!(store.get("missing").expect("get"), None);
    }
}
