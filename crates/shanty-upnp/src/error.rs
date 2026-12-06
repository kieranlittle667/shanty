use std::fmt;

#[derive(Debug)]
pub enum Error {
    /// The player couldn't be reached or didn't answer in time.
    Network(String),
    /// The player understood and refused, with its error code and text.
    Rejected(u32, String),
    /// An answer that doesn't make sense.
    Invalid(String),
    /// An address outside the local network.
    NotLocal,
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(why) => write!(f, "couldn't reach the player: {why}"),
            Self::Rejected(code, why) if why.is_empty() => write!(f, "the player refused (error {code})"),
            Self::Rejected(code, why) => write!(f, "the player refused: {why} (error {code})"),
            Self::Invalid(why) => write!(f, "the player sent something unexpected: {why}"),
            Self::NotLocal => f.write_str("that address isn't on your local network"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Network(error.kind().to_string())
    }
}
