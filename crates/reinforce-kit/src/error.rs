//! Errors that end a command before or outside validation.

/// Command-level failure. Validation failures are reported as data instead, so
/// every diagnostic can carry a file and a field.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    Environment(String),
    #[error("{path}: {message}")]
    Io { path: String, message: String },
    /// The server holds content that diverges from both the local copy and the
    /// recorded baseline. Nothing is overwritten.
    #[error("{0}")]
    Conflict(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Process exit code: 0 success, 1 check or validation failure, 2 usage
    /// error, 3 environment, IO or network error, 4 remote conflict.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => 2,
            Self::Environment(_) | Self::Io { .. } => 3,
            Self::Conflict(_) => 4,
        }
    }

    pub fn io(path: impl std::fmt::Display, error: impl std::fmt::Display) -> Self {
        Self::Io {
            path: path.to_string(),
            message: error.to_string(),
        }
    }
}
