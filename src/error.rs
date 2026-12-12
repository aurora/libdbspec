//! Errors of the Rust API and their status codes at the C ABI.

use std::fmt;

/// Status code returned by every fallible C function. `0` is success.
///
/// The numeric values are part of the ABI: new codes may be added, existing ones never change.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecStatus {
    /// Success.
    Ok = 0,
    /// A required pointer was NULL, or a string was not valid UTF-8.
    InvalidArgument = 1,
    /// The bundle file could not be read.
    Io = 2,
    /// The bundle is not valid JSON or does not have the expected structure.
    Parse = 3,
    /// The bundle's `format_version` is not one this library understands.
    UnsupportedFormat = 4,
    /// An id (engine, protocol, ...) does not exist in the bundle.
    NotFound = 5,
    /// The query has no variant for this engine and version (a gap, or the engine lacks the feature).
    NoVariant = 6,
    /// A value does not fit: it cannot be quoted in this dialect, a parameter is missing or has the wrong type,
    /// or a raw row does not fit the variant's transform.
    InvalidValue = 7,
    /// A bug in the library: a Rust panic was caught at the boundary.
    Internal = 99,
}

/// Error of the Rust API.
#[derive(Debug)]
pub enum Error {
    InvalidArgument(String),
    Io(std::io::Error),
    Parse(String),
    UnsupportedFormat { found: Option<u64> },
    NotFound(String),
    NoVariant(String),
    InvalidValue(String),
    Internal(String),
}

impl Error {
    pub fn status(&self) -> DbspecStatus {
        match self {
            Error::InvalidArgument(_) => DbspecStatus::InvalidArgument,
            Error::Io(_) => DbspecStatus::Io,
            Error::Parse(_) => DbspecStatus::Parse,
            Error::UnsupportedFormat { .. } => DbspecStatus::UnsupportedFormat,
            Error::NotFound(_) => DbspecStatus::NotFound,
            Error::NoVariant(_) => DbspecStatus::NoVariant,
            Error::InvalidValue(_) => DbspecStatus::InvalidValue,
            Error::Internal(_) => DbspecStatus::Internal,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            Error::Io(err) => write!(f, "cannot read bundle: {err}"),
            Error::Parse(msg) => write!(f, "invalid bundle: {msg}"),
            Error::UnsupportedFormat { found: Some(v) } => write!(
                f,
                "bundle format_version {v} is not supported (supported: {:?})",
                crate::SUPPORTED_FORMAT_VERSIONS
            ),
            Error::UnsupportedFormat { found: None } => {
                write!(f, "bundle has no numeric format_version")
            }
            Error::NotFound(what) => write!(f, "{what} is not in the bundle"),
            Error::NoVariant(what) => write!(f, "no variant: {what}"),
            Error::InvalidValue(msg) => write!(f, "invalid value: {msg}"),
            Error::Internal(msg) => write!(f, "internal error: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Error::Io(err)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
