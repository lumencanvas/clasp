//! What can go wrong reading or writing a message.

/// An error from decoding or encoding a message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The message ends inside something it said was there.
    #[error("the message ends inside {0}")]
    Truncated(&'static str),
    /// A length or count the message gives cannot be right.
    #[error("{0}")]
    Invalid(String),
    /// The message uses something this crate does not read.
    #[error("{0}")]
    Unsupported(String),
    /// A value cannot be written as asked.
    #[error("{0}")]
    Encode(String),
}

impl Error {
    pub(crate) fn invalid(what: impl Into<String>) -> Error {
        Error::Invalid(what.into())
    }

    pub(crate) fn unsupported(what: impl Into<String>) -> Error {
        Error::Unsupported(what.into())
    }

    pub(crate) fn encode(what: impl Into<String>) -> Error {
        Error::Encode(what.into())
    }
}

/// A result of this crate.
pub type Result<T> = std::result::Result<T, Error>;
