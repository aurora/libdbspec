//! libdbspec reads the bundle of [database-specs](https://github.com/aurora/database-specs) (`db-specs.json`)
//! and answers questions about database engines from it. It holds no database facts of its own
//! (ADR-0001): a new engine or version is a change to database-specs only.
//!
//! The Rust API is this crate; the C ABI is [`ffi`] with the header `include/dbspec.h`.

mod detect;
pub mod error;
pub mod ffi;
mod lexer;
mod lexical;
mod profile;
mod specs;
mod version;

pub use detect::{Detected, DetectionQuery};
pub use error::{DbspecStatus, Error, Result};
pub use lexer::{Token, TokenKind, Unit, UnitKind};
pub use profile::{CapabilityStatus, KeywordStatus, Keywords, Profile, Support};
pub use specs::{SUPPORTED_FORMAT_VERSIONS, Specs};
pub use version::Version;
