//! libdbspec reads the bundle of [database-specs](https://github.com/aurora/database-specs) (`db-specs.json`)
//! and answers questions about database engines from it. It holds no database facts of its own
//! (ADR-0001): a new engine or version is a change to database-specs only.
//!
//! The Rust API is this crate; the C ABI is [`ffi`] with the header `include/dbspec.h`.

mod detect;
pub mod error;
pub mod ffi;
mod highlight;
mod lexer;
mod lexical;
mod operation;
mod profile;
mod query;
mod specs;
mod template;
mod version;

pub use detect::{Detected, DetectionQuery};
pub use error::{DbspecStatus, Error, Result};
pub use highlight::{ClassifiedToken, TokenClass};
pub use lexer::{Token, TokenKind, Unit, UnitKind, unit_at};
pub use operation::{Method, OperationImpl, OperationParameter, ResultColumnRef};
pub use profile::{CapabilityStatus, KeywordStatus, Keywords, Profile, Support};
pub use query::{
    Cell, Placeholder, PlaceholderStyle, QueryParameter, QueryVariant, RenderedQuery, ResultColumn,
    ValueType,
};
pub use specs::{SUPPORTED_FORMAT_VERSIONS, Specs};
pub use template::Kind as ParameterKind;
pub use version::Version;
