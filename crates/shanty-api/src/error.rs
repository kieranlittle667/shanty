use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// What went wrong. No variant carries a URL, so any of them can be logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The server address couldn't be used.
    BadAddress(&'static str),
    /// Plain `http` to another computer, without the user's say-so.
    InsecureAddress,
    /// The connection failed.
    Network(String),
    /// The server's TLS certificate wasn't accepted.
    Certificate,
    /// The server answered with an unexpected HTTP status.
    Http(u16),
    /// The server tried to redirect the request, to this host if it said.
    Redirected(Option<String>),
    /// A Subsonic error response.
    Api { code: i64, message: String },
    /// Wrong or expired credentials.
    Unauthorized,
    /// The signed-in account may not do this.
    Forbidden,
    /// The server doesn't have this endpoint or has it turned off.
    NotSupported,
    /// The server is limiting how often it may be asked.
    Busy,
    /// A response bigger than this client accepts.
    TooLarge,
    /// A response this client couldn't read.
    BadResponse(String),
    /// A local file problem.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadAddress(why) => write!(f, "That server address can't be used: {why}."),
            Self::InsecureAddress => f.write_str(
                "That address uses plain http, which would send your sign-in unencrypted. \
                 Use https, or tick Allow unencrypted connection if you trust the network.",
            ),
            Self::Network(why) => write!(f, "Couldn't reach the server: {why}."),
            Self::Certificate => f.write_str("The server's security certificate wasn't accepted."),
            Self::Http(status) => write!(f, "The server answered with HTTP status {status}."),
            Self::Redirected(Some(host)) => {
                write!(f, "The server redirected to {host}. Check the address in the server settings.")
            }
            Self::Redirected(None) => {
                f.write_str("The server sent a redirect. Check the address in the server settings.")
            }
            Self::Api { code, message } => write!(f, "{message} (error {code})"),
            Self::Unauthorized => f.write_str("Sign-in failed. Check the username and password."),
            Self::Forbidden => f.write_str("Your account isn't allowed to do that."),
            Self::NotSupported => f.write_str("This server doesn't support that."),
            Self::Busy => f.write_str("The server is busy. Try again shortly."),
            Self::TooLarge => f.write_str("The server's answer was too large."),
            Self::BadResponse(why) => write!(f, "Couldn't understand the server's answer: {why}."),
            Self::Io(why) => write!(f, "File error: {why}."),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind().to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        // serde_json's message can quote the input, so only the position is kept.
        Self::BadResponse(format!("invalid data at line {}, column {}", error.line(), error.column()))
    }
}
