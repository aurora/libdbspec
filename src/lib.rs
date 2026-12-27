//! libdbspec reads the bundle of [database-specs](https://github.com/aurora/database-specs) (`db-specs.json`)
//! and answers questions about database engines from it. It holds no database facts of its own
//! (ADR-0001): a new engine or version is a change to database-specs only.
//!
//! The Rust API is this crate; the C ABI is [`ffi`] with the header `include/dbspec.h`.

mod catalog;
mod completion;
mod detect;
pub mod error;
pub mod ffi;
mod forms;
mod highlight;
mod lexer;
mod lexical;
mod operation;
mod profile;
mod query;
mod server_error;
mod specs;
mod statement;
mod template;
mod version;

pub use catalog::{
    FunctionInfo, FunctionParens, Signature, SignatureParameter, TypeInfo, TypeSpelling,
};
pub use completion::{
    Call, CallParameter, CallSignature, Completion, Cte, Qualifier, Relation, RelationKind, Slot,
};
pub use detect::{Detected, DetectionQuery};
pub use error::{DbspecStatus, Error, Result};
pub use forms::ParamSlot;
pub use highlight::{ClassifiedToken, TokenClass};
pub use lexer::{SplitOptions, Token, TokenKind, Unit, UnitKind, unit_at};
pub use operation::{Method, OperationImpl, OperationParameter, ResultColumnRef};
pub use profile::{CapabilityStatus, KeywordStatus, Keywords, Profile, Support};
pub use query::{
    Cell, Placeholder, PlaceholderStyle, QueryParameter, QueryVariant, RenderedQuery, ResultColumn,
    ValueType,
};
pub use server_error::{ErrorInfo, ErrorLocation, Retry, ServerError};
pub use specs::{SUPPORTED_FORMAT_VERSIONS, Specs};
pub use statement::{
    ClassifiedStatement, StatementChanges, StatementInfo, StatementRows, StatementTransaction,
    StatementWrites,
};
pub use template::Kind as ParameterKind;
pub use version::Version;
