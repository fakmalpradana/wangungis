use std::fmt;

/// Why a licence token was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    Malformed,
    UnknownKey,
    BadSignature,
    WrongDevice,
    Expired,
    Version,
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "licence token is malformed",
            Self::UnknownKey => "licence token uses an unknown key",
            Self::BadSignature => "licence token signature is invalid",
            Self::WrongDevice => "licence token belongs to another device",
            Self::Expired => "licence token has expired",
            Self::Version => "licence token version is not supported",
        })
    }
}

impl std::error::Error for VerifyError {}

#[derive(Debug)]
pub enum Error {
    /// Transport failure (DNS, connect, TLS, HTTP timeout, unreadable body).
    Network,
    /// The server answered with an error code (`{"error": "<code>"}`).
    Server(String),
    /// The user refused access at the identity provider.
    Denied,
    /// No browser callback arrived in time.
    Timeout,
    /// The callback `state` did not match the one we sent.
    StateMismatch,
    Verify(VerifyError),
    /// Local file or keychain failure.
    Io(String),
    /// Build or runtime configuration is invalid.
    Config(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network => f.write_str("network error"),
            Self::Server(code) => write!(f, "server error: {code}"),
            Self::Denied => f.write_str("login was denied"),
            Self::Timeout => f.write_str("login timed out"),
            Self::StateMismatch => f.write_str("login state mismatch"),
            Self::Verify(e) => write!(f, "{e}"),
            Self::Io(msg) => write!(f, "local storage error: {msg}"),
            Self::Config(msg) => write!(f, "invalid account configuration: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<VerifyError> for Error {
    fn from(e: VerifyError) -> Self {
        Self::Verify(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}
