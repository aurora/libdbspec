//! The C ABI. `include/dbspec.h` is generated from this module by cbindgen (`cbindgen.toml`).
//!
//! Rules (ADR-0001, decision 6):
//! - Strings are UTF-8 and NUL-terminated. Strings the library hands over (`char **out`) are freed with
//!   `dbspec_string_free`, never with the caller's allocator.
//! - Every fallible function returns a `DbspecStatus`; the message of a failure is available with
//!   `dbspec_last_error` on the same thread.
//! - No panic crosses the boundary: it is caught and reported as `DBSPEC_STATUS_INTERNAL`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

use crate::catalog::{Catalog, FunctionInfo, FunctionParens};
use crate::completion::{Call, Completion, RelationKind, Slot};
use crate::detect::DetectionQuery;
use crate::error::{DbspecStatus, Error, Result};
use crate::forms::ParamSlot;
use crate::highlight::{ClassifiedToken, TokenClass};
use crate::lexer::{SplitOptions, Token, TokenKind, Unit, UnitKind, unit_at};
use crate::operation::{Method, OperationImpl};
use crate::profile::{KeywordStatus, Profile, Support};
use crate::query::{Cell, PlaceholderStyle, QueryVariant};
use crate::server_error::{Retry, ServerError};
use crate::specs::Specs;
use crate::statement::{ClassifiedStatement, StatementRows, StatementTransaction, StatementWrites};
use crate::version::Version;

/// Major version of the C ABI. Changes only when the ABI breaks; `0` while the ABI is not stable yet.
pub const DBSPEC_ABI_VERSION_MAJOR: u32 = 0;
/// Minor version of the C ABI. Grows when functions are added within one major version.
pub const DBSPEC_ABI_VERSION_MINOR: u32 = 11;

/// Flag of `dbspec_profile_split_with`: no terminator inside an open executable comment ends a unit, so
/// `/*!50003 CREATE PROCEDURE ... END */` is one unit, which the server accepts. Without it the comment is cut at every
/// terminator, as the vendors' command-line clients do. Since ABI 0.11.
pub const DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS: u32 = 1;

/// A loaded bundle. Immutable; one handle may be used from several threads at the same time.
pub struct DbspecSpecs {
    inner: Arc<Specs>,
    /// NUL-terminated copies of the strings the library lends out (engine ids, detection queries); they
    /// live as long as the handle.
    c_strings: HashMap<String, CString>,
}

impl DbspecSpecs {
    fn new(inner: Specs) -> Result<Self> {
        let mut c_strings = HashMap::new();
        let engines = inner.engines.iter();
        let strings =
            engines.flat_map(|(id, e)| std::iter::once(id).chain(e.version_query.as_ref()));
        for s in strings {
            let c = CString::new(s.as_str())
                .map_err(|_| Error::Parse(format!("string contains NUL: {s:?}")))?;
            c_strings.insert(s.clone(), c);
        }
        Ok(DbspecSpecs {
            inner: Arc::new(inner),
            c_strings,
        })
    }

    /// The handle-owned C string for a string of the bundle.
    fn lend(&self, s: &str) -> Result<*const c_char> {
        self.c_strings
            .get(s)
            .map(|c| c.as_ptr())
            .ok_or_else(|| Error::Internal(format!("no C string for {s:?}")))
    }
}

/// One server: an engine and a version (`dbspec_profile_new`). Immutable; it keeps the bundle it was
/// created from alive, so it stays valid after `dbspec_specs_free`. Use one per connection.
pub struct DbspecProfile {
    specs: Arc<Specs>,
    engine: String,
    version: Version,
    settings: Vec<(String, String)>,
    /// The version's type and function lists for highlighting, computed once per handle (and the handles derived
    /// from it).
    catalog: Arc<OnceLock<Catalog>>,
}

impl DbspecProfile {
    fn profile(&self) -> Result<Profile<'_>> {
        let profile = self
            .specs
            .profile(&self.engine, self.version)?
            .with_catalog(Arc::clone(&self.catalog));
        Ok(self
            .settings
            .iter()
            .fold(profile, |p, (name, value)| p.with_setting(name, value)))
    }
}

/// Support of a capability (`dbspec_profile_capability`). `UNKNOWN` means not researched, never unsupported.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecSupport {
    Unknown = 0,
    Supported = 1,
    Partial = 2,
    Unsupported = 3,
}

impl From<Support> for DbspecSupport {
    fn from(value: Support) -> Self {
        match value {
            Support::Supported => DbspecSupport::Supported,
            Support::Partial => DbspecSupport::Partial,
            Support::Unsupported => DbspecSupport::Unsupported,
            Support::Unknown => DbspecSupport::Unknown,
        }
    }
}

/// What a word is for a server (`dbspec_profile_keyword`).
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecKeyword {
    /// No keyword list applies to this server's version.
    Unknown = 0,
    /// Fails as an unquoted name.
    Reserved = 1,
    /// A keyword that may be used as a name.
    Nonreserved = 2,
    /// Not a keyword (the list is complete).
    NotKeyword = 3,
    /// Not reserved; whether it is a keyword is unknown (the list has no complete nonreserved part).
    NotReserved = 4,
}

impl From<KeywordStatus> for DbspecKeyword {
    fn from(value: KeywordStatus) -> Self {
        match value {
            KeywordStatus::Reserved => DbspecKeyword::Reserved,
            KeywordStatus::Nonreserved => DbspecKeyword::Nonreserved,
            KeywordStatus::NotKeyword => DbspecKeyword::NotKeyword,
            KeywordStatus::NotReserved => DbspecKeyword::NotReserved,
            KeywordStatus::Unknown => DbspecKeyword::Unknown,
        }
    }
}

/// A detected server (`dbspec_detect`).
#[repr(C)]
pub struct DbspecDetected {
    /// Engine id (`mysql`, `mariadb`, ...), or NULL if no engine of the protocol matched. Owned by the
    /// `DbspecSpecs` handle: valid until it is freed; do not free it.
    pub engine: *const c_char,
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

thread_local! {
    static LAST_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) };
}

fn set_last_error(message: String) {
    let message = CString::new(message.replace('\0', " ")).unwrap_or_default();
    LAST_ERROR.with(|cell| *cell.borrow_mut() = Some(message));
}

/// Runs the body of an exported function: clears the thread's last error, catches panics and turns
/// errors into a status code plus a message for `dbspec_last_error`.
fn guard(body: impl FnOnce() -> Result<()>) -> DbspecStatus {
    LAST_ERROR.with(|cell| *cell.borrow_mut() = None);
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(())) => DbspecStatus::Ok,
        Ok(Err(err)) => {
            set_last_error(err.to_string());
            err.status()
        }
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            set_last_error(Error::Internal(message).to_string());
            DbspecStatus::Internal
        }
    }
}

/// Reads a NUL-terminated UTF-8 string argument.
///
/// # Safety
/// `ptr` must be NULL or point to a NUL-terminated string that lives for `'a`.
unsafe fn str_arg<'a>(ptr: *const c_char, name: &str) -> Result<&'a str> {
    if ptr.is_null() {
        return Err(Error::InvalidArgument(format!("{name} is NULL")));
    }
    // SAFETY: non-NULL and NUL-terminated per the caller's contract.
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| Error::InvalidArgument(format!("{name} is not valid UTF-8")))
}

/// Checks an output pointer and returns it as a reference.
///
/// # Safety
/// `ptr` must be NULL or valid for writes.
unsafe fn out_arg<'a, T>(ptr: *mut T, name: &str) -> Result<&'a mut T> {
    // SAFETY: valid for writes per the caller's contract when non-NULL.
    unsafe { ptr.as_mut() }.ok_or_else(|| Error::InvalidArgument(format!("{name} is NULL")))
}

/// # Safety
/// `ptr` must be NULL or a handle from `dbspec_specs_load_*` that has not been freed.
unsafe fn handle_arg<'a>(ptr: *const DbspecSpecs) -> Result<&'a DbspecSpecs> {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { ptr.as_ref() }.ok_or_else(|| Error::InvalidArgument("specs is NULL".to_owned()))
}

/// # Safety
/// As `handle_arg`.
unsafe fn specs_arg<'a>(ptr: *const DbspecSpecs) -> Result<&'a Specs> {
    // SAFETY: forwarded caller contract.
    unsafe { handle_arg(ptr) }.map(|handle| &*handle.inner)
}

/// # Safety
/// `ptr` must be NULL or a handle from `dbspec_profile_new` that has not been freed.
unsafe fn profile_arg<'a>(ptr: *const DbspecProfile) -> Result<&'a DbspecProfile> {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { ptr.as_ref() }.ok_or_else(|| Error::InvalidArgument("profile is NULL".to_owned()))
}

fn into_c_string(value: String) -> Result<*mut c_char> {
    CString::new(value)
        .map(CString::into_raw)
        .map_err(|_| Error::Internal("string contains NUL".to_owned()))
}

/// The ABI version: `major << 16 | minor` (see `DBSPEC_ABI_VERSION_MAJOR` / `_MINOR`).
///
/// A caller built against major M and minor N may use the library when the major is M and the minor is at
/// least N.
#[unsafe(no_mangle)]
pub extern "C" fn dbspec_abi_version() -> u32 {
    (DBSPEC_ABI_VERSION_MAJOR << 16) | DBSPEC_ABI_VERSION_MINOR
}

/// The library's version (`0.1.0`). Static string; do not free.
#[unsafe(no_mangle)]
pub extern "C" fn dbspec_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

/// The message of the last failed call on this thread, or NULL if the last call succeeded.
///
/// The string belongs to the library and stays valid until the next call into the library on this thread;
/// copy it if you need it longer. Do not free it.
#[unsafe(no_mangle)]
pub extern "C" fn dbspec_last_error() -> *const c_char {
    LAST_ERROR.with(|cell| {
        cell.borrow()
            .as_ref()
            .map_or(std::ptr::null(), |message| message.as_ptr())
    })
}

/// Frees a string returned by the library through a `char **out` parameter. NULL is ignored.
///
/// # Safety
/// `string` must be NULL or a string from this library that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_string_free(string: *mut c_char) {
    if !string.is_null() {
        // SAFETY: allocated by `CString::into_raw` in this library, per the caller's contract.
        drop(unsafe { CString::from_raw(string) });
    }
}

/// Loads a bundle (`db-specs.json`) from a file. `path` is UTF-8.
///
/// On success `*out` receives a handle to free with `dbspec_specs_free`; on failure it is set to NULL.
///
/// # Safety
/// `path` must be NULL or a NUL-terminated string; `out` must be NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_specs_load_file(
    path: *const c_char,
    out: *mut *mut DbspecSpecs,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let path = unsafe { str_arg(path, "path") }?;
        let specs = Specs::from_path(path)?;
        *out = Box::into_raw(Box::new(DbspecSpecs::new(specs)?));
        Ok(())
    })
}

/// Loads a bundle from `len` bytes of JSON at `data`. The library keeps no reference to `data`.
///
/// On success `*out` receives a handle to free with `dbspec_specs_free`; on failure it is set to NULL.
///
/// # Safety
/// `data` must be valid for reads of `len` bytes (it may be NULL only if `len` is 0); `out` must be NULL or
/// valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_specs_load_bytes(
    data: *const u8,
    len: usize,
    out: *mut *mut DbspecSpecs,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        let bytes: &[u8] = if len == 0 {
            &[]
        } else if data.is_null() {
            return Err(Error::InvalidArgument("data is NULL".to_owned()));
        } else {
            // SAFETY: valid for `len` bytes per the caller's contract.
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        let specs = Specs::from_bytes(bytes)?;
        *out = Box::into_raw(Box::new(DbspecSpecs::new(specs)?));
        Ok(())
    })
}

/// Frees a bundle handle. NULL is ignored. Profiles created from it stay valid.
///
/// # Safety
/// `specs` must be NULL or a handle from `dbspec_specs_load_*` that has not been freed, and no other thread
/// may be using it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_specs_free(specs: *mut DbspecSpecs) {
    if !specs.is_null() {
        // SAFETY: allocated by `Box::into_raw` in `dbspec_specs_load_*`, per the caller's contract.
        drop(unsafe { Box::from_raw(specs) });
    }
}

/// The bundle's `format_version`, written to `*out`.
///
/// # Safety
/// `specs` must be NULL or a live handle; `out` must be NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_specs_format_version(
    specs: *const DbspecSpecs,
    out: *mut u32,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let specs = unsafe { specs_arg(specs) }?;
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = u32::try_from(specs.format_version())
            .map_err(|_| Error::Internal("format_version out of range".to_owned()))?;
        Ok(())
    })
}

/// The ids of all engines in the bundle as a JSON array of strings, sorted (`["manticore","mariadb",...]`).
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `specs` must be NULL or a live handle; `out` must be NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_specs_engine_ids_json(
    specs: *const DbspecSpecs,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let specs = unsafe { specs_arg(specs) }?;
        let json = serde_json::to_string(&specs.engine_ids())
            .map_err(|e| Error::Internal(e.to_string()))?;
        *out = into_c_string(json)?;
        Ok(())
    })
}

/// The number of queries detection on `protocol` needs (`dbspec_detection_query`), written to `*out`.
///
/// Fails with `DBSPEC_STATUS_NOT_FOUND` for an unknown protocol id (`mysql`, `postgresql`, `tds`, ...).
///
/// # Safety
/// `specs` must be NULL or a live handle; `protocol` NULL or a NUL-terminated string; `out` NULL or valid
/// for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_detection_query_count(
    specs: *const DbspecSpecs,
    protocol: *const c_char,
    out: *mut usize,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: forwarded caller contract.
        let specs = unsafe { specs_arg(specs) }?;
        // SAFETY: forwarded caller contract.
        let protocol = unsafe { str_arg(protocol, "protocol") }?;
        *out = specs.detection_queries(protocol)?.len();
        Ok(())
    })
}

/// Query number `index` (from 0) that detection on `protocol` needs, written to `*out`.
///
/// `*out` is the SQL to run (answer: the first column of the first row as text), or NULL for the handshake
/// (answer: the version text the server sent when the connection was opened, e.g. `mysql_get_server_info`).
/// The string is owned by the `DbspecSpecs` handle: valid until it is freed; do not free it.
///
/// # Safety
/// `specs` must be NULL or a live handle; `protocol` NULL or a NUL-terminated string; `out` NULL or valid
/// for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_detection_query(
    specs: *const DbspecSpecs,
    protocol: *const c_char,
    index: usize,
    out: *mut *const c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null();
        // SAFETY: forwarded caller contract.
        let handle = unsafe { handle_arg(specs) }?;
        // SAFETY: forwarded caller contract.
        let protocol = unsafe { str_arg(protocol, "protocol") }?;
        let queries = handle.inner.detection_queries(protocol)?;
        let query = queries.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!("index {index} >= query count {}", queries.len()))
        })?;
        if let Some(sql) = query.sql() {
            *out = handle.lend(sql)?;
        }
        Ok(())
    })
}

/// Detects engine and version on `protocol` from the answers to its queries.
///
/// `answers[i]` is the answer to query `i` of `dbspec_detection_query`, or NULL if that query failed;
/// `count` must equal `dbspec_detection_query_count`. Answers that are not valid UTF-8 are read lossily.
/// On success `*out` holds the engine and version; `out->engine` is NULL if no engine matched.
///
/// # Safety
/// `specs` must be NULL or a live handle; `protocol` NULL or a NUL-terminated string; `answers` valid for
/// reads of `count` pointers, each NULL or a NUL-terminated string (`answers` may be NULL if `count` is 0);
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_detect(
    specs: *const DbspecSpecs,
    protocol: *const c_char,
    answers: *const *const c_char,
    count: usize,
    out: *mut DbspecDetected,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = DbspecDetected {
            engine: std::ptr::null(),
            major: 0,
            minor: 0,
            patch: 0,
        };
        // SAFETY: forwarded caller contract.
        let handle = unsafe { handle_arg(specs) }?;
        // SAFETY: forwarded caller contract.
        let protocol = unsafe { str_arg(protocol, "protocol") }?;
        let queries = handle.inner.detection_queries(protocol)?;
        if count != queries.len() {
            return Err(Error::InvalidArgument(format!(
                "count is {count}, protocol {protocol:?} has {} detection queries",
                queries.len()
            )));
        }
        let answers: &[*const c_char] = if count == 0 {
            &[]
        } else if answers.is_null() {
            return Err(Error::InvalidArgument("answers is NULL".to_owned()));
        } else {
            // SAFETY: valid for `count` pointers per the caller's contract.
            unsafe { std::slice::from_raw_parts(answers, count) }
        };
        let answer_of = |query: DetectionQuery<'_>| -> Option<String> {
            let index = queries.iter().position(|q| *q == query)?;
            let ptr = answers[index];
            // SAFETY: NULL or NUL-terminated per the caller's contract.
            (!ptr.is_null()).then(|| {
                unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned()
            })
        };
        if let Some(found) = handle.inner.detect(protocol, answer_of)? {
            *out = DbspecDetected {
                engine: handle.lend(found.engine)?,
                major: found.version.major,
                minor: found.version.minor,
                patch: found.version.patch,
            };
        }
        Ok(())
    })
}

/// Creates the profile of a server: an engine id of the bundle and its version (e.g. from `dbspec_detect`).
///
/// On success `*out` receives a handle to free with `dbspec_profile_free`; on failure it is set to NULL.
/// Fails with `DBSPEC_STATUS_NOT_FOUND` for an engine that is not in the bundle.
///
/// # Safety
/// `specs` must be NULL or a live handle; `engine` NULL or a NUL-terminated string; `out` NULL or valid
/// for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_new(
    specs: *const DbspecSpecs,
    engine: *const c_char,
    major: u32,
    minor: u32,
    patch: u32,
    out: *mut *mut DbspecProfile,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let handle = unsafe { handle_arg(specs) }?;
        // SAFETY: forwarded caller contract.
        let engine = unsafe { str_arg(engine, "engine") }?;
        let version = Version::new(major, minor, patch);
        handle.inner.profile(engine, version)?;
        *out = Box::into_raw(Box::new(DbspecProfile {
            specs: Arc::clone(&handle.inner),
            engine: engine.to_owned(),
            version,
            settings: Vec::new(),
            catalog: Arc::new(OnceLock::new()),
        }));
        Ok(())
    })
}

/// Frees a profile handle. NULL is ignored.
///
/// # Safety
/// `profile` must be NULL or a handle from `dbspec_profile_new` that has not been freed, and no other
/// thread may be using it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_free(profile: *mut DbspecProfile) {
    if !profile.is_null() {
        // SAFETY: allocated by `Box::into_raw` in `dbspec_profile_new`, per the caller's contract.
        drop(unsafe { Box::from_raw(profile) });
    }
}

/// Support of a capability (`dml.returning`, ...) on this server, written to `*out`.
///
/// Fails with `DBSPEC_STATUS_NOT_FOUND` for a capability id that is not in the bundle; `*out` is then
/// `DBSPEC_SUPPORT_UNKNOWN`.
///
/// # Safety
/// `profile` must be NULL or a live handle; `capability` NULL or a NUL-terminated string; `out` NULL or
/// valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_capability(
    profile: *const DbspecProfile,
    capability: *const c_char,
    out: *mut DbspecSupport,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = DbspecSupport::Unknown;
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let capability = unsafe { str_arg(capability, "capability") }?;
        *out = profile.profile()?.capability(capability)?.status.into();
        Ok(())
    })
}

/// What `word` is on this server (compared in upper case), written to `*out`.
///
/// # Safety
/// `profile` must be NULL or a live handle; `word` NULL or a NUL-terminated string; `out` NULL or valid for
/// writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_keyword(
    profile: *const DbspecProfile,
    word: *const c_char,
    out: *mut DbspecKeyword,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = DbspecKeyword::Unknown;
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let word = unsafe { str_arg(word, "word") }?;
        *out = profile.profile()?.keyword(word).into();
        Ok(())
    })
}

/// The whole profile as JSON: `{"engine", "name", "version", "capabilities": {id: {"title", "status",
/// "notes"}}, "keywords": {"version", "exact", "method", "complete", "notes", "reserved", "nonreserved"}}`;
/// `keywords` is null when no keyword list applies.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_json(
    profile: *const DbspecProfile,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        *out = into_c_string(profile.profile()?.to_json())?;
        Ok(())
    })
}

/// What a token is (`dbspec_token_list_get`).
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecTokenKind {
    Whitespace = 0,
    /// Line, block and hint comments, and executable comments the server's version does not run.
    Comment = 1,
    /// The opening of an executable comment whose content is SQL (`/*!80013`).
    ExecutableOpen = 2,
    ExecutableClose = 3,
    String = 4,
    /// A quoted identifier.
    Identifier = 5,
    /// An unquoted identifier or keyword (`dbspec_profile_keyword` tells which).
    Word = 6,
    Number = 7,
    Parameter = 8,
    Variable = 9,
    Operator = 10,
    Punctuation = 11,
    Terminator = 12,
    /// A client-side command that changes the terminator (`DELIMITER $$`); never sent to the server.
    DelimiterCommand = 13,
    /// A client-side batch separator line (`GO`), with the line break before it; never sent to the server.
    BatchSeparator = 14,
    /// A command of the vendor's command-line client (`\\G`, `source f.sql`, `.tables`); `sub` is its effect
    /// (`ends-statement`, `discards-statement`, `other`). Never sent to the server. Since ABI 0.7.
    ClientCommand = 15,
}

impl From<TokenKind> for DbspecTokenKind {
    fn from(kind: TokenKind) -> Self {
        match kind {
            TokenKind::Whitespace => DbspecTokenKind::Whitespace,
            TokenKind::Comment => DbspecTokenKind::Comment,
            TokenKind::ExecutableOpen => DbspecTokenKind::ExecutableOpen,
            TokenKind::ExecutableClose => DbspecTokenKind::ExecutableClose,
            TokenKind::String => DbspecTokenKind::String,
            TokenKind::Identifier => DbspecTokenKind::Identifier,
            TokenKind::Word => DbspecTokenKind::Word,
            TokenKind::Number => DbspecTokenKind::Number,
            TokenKind::Parameter => DbspecTokenKind::Parameter,
            TokenKind::Variable => DbspecTokenKind::Variable,
            TokenKind::Operator => DbspecTokenKind::Operator,
            TokenKind::Punctuation => DbspecTokenKind::Punctuation,
            TokenKind::Terminator => DbspecTokenKind::Terminator,
            TokenKind::DelimiterCommand => DbspecTokenKind::DelimiterCommand,
            TokenKind::BatchSeparator => DbspecTokenKind::BatchSeparator,
            TokenKind::ClientCommand => DbspecTokenKind::ClientCommand,
        }
    }
}

/// A token: bytes `start..end` of the input. Strings are owned by the token list.
#[repr(C)]
pub struct DbspecToken {
    pub kind: DbspecTokenKind,
    pub start: usize,
    pub end: usize,
    /// String / identifier / comment / number / parameter / variable kind (`national`, `line`, `hex`, ...), or
    /// NULL.
    pub sub: *const c_char,
    /// A quote or comment that reaches the end of the input without its close.
    pub unterminated: bool,
    /// `EXECUTABLE_OPEN` with a version gate: `major.minor.patch` are set.
    pub has_version: bool,
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    /// `DELIMITER_COMMAND`: the new terminator; otherwise NULL.
    pub terminator: *const c_char,
    /// `BATCH_SEPARATOR` with a repeat count: `count` is set.
    pub has_count: bool,
    pub count: u64,
}

/// The tokens of an input (`dbspec_profile_tokens`). Immutable.
pub struct DbspecTokenList {
    tokens: Vec<DbspecToken>,
    /// Owns the strings the tokens point to.
    _strings: Vec<CString>,
}

// SAFETY: the raw pointers point into `_strings`, which the list owns and never changes.
unsafe impl Send for DbspecTokenList {}
// SAFETY: as above; the list is immutable.
unsafe impl Sync for DbspecTokenList {}

impl DbspecTokenList {
    fn new(tokens: &[Token<'_>]) -> Result<Self> {
        let mut strings = Vec::new();
        let mut keep = |s: &str| -> Result<*const c_char> {
            let c = CString::new(s)
                .map_err(|_| Error::InvalidArgument("string contains NUL".to_owned()))?;
            let ptr = c.as_ptr();
            strings.push(c);
            Ok(ptr)
        };
        let mut out = Vec::with_capacity(tokens.len());
        for t in tokens {
            let version = t.version;
            out.push(DbspecToken {
                kind: t.kind.into(),
                start: t.start,
                end: t.end,
                sub: t
                    .sub
                    .map(&mut keep)
                    .transpose()?
                    .unwrap_or(std::ptr::null()),
                unterminated: t.unterminated,
                has_version: version.is_some(),
                major: version.map_or(0, |v| v.major),
                minor: version.map_or(0, |v| v.minor),
                patch: version.map_or(0, |v| v.patch),
                terminator: t
                    .terminator
                    .as_deref()
                    .map(&mut keep)
                    .transpose()?
                    .unwrap_or(std::ptr::null()),
                has_count: t.count.is_some(),
                count: t.count.unwrap_or(0),
            });
        }
        Ok(DbspecTokenList {
            tokens: out,
            _strings: strings,
        })
    }
}

/// What a unit of a split script is (`dbspec_unit_list_get`).
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecUnitKind {
    Statement = 0,
    /// A batch (dialects with a batch separator, such as T-SQL `GO`).
    Batch = 1,
    /// A command of the vendor's command-line client; never sent to the server. Since ABI 0.7.
    ClientCommand = 2,
}

/// A unit a client sends: bytes `start..end` of the input, from its first to its last token that is not
/// whitespace (without the terminator).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecUnit {
    pub kind: DbspecUnitKind,
    pub start: usize,
    pub end: usize,
    /// Batches: the separator gave a repeat count (`GO 3`); send the batch `repeat` times.
    pub has_repeat: bool,
    pub repeat: u64,
}

impl From<&Unit> for DbspecUnit {
    fn from(u: &Unit) -> Self {
        DbspecUnit {
            kind: match u.kind {
                UnitKind::Statement => DbspecUnitKind::Statement,
                UnitKind::Batch => DbspecUnitKind::Batch,
                UnitKind::ClientCommand => DbspecUnitKind::ClientCommand,
            },
            start: u.start,
            end: u.end,
            has_repeat: u.repeat.is_some(),
            repeat: u.repeat.unwrap_or(0),
        }
    }
}

/// The units of a split script (`dbspec_profile_split`). Immutable.
pub struct DbspecUnitList {
    units: Vec<DbspecUnit>,
    infos: Vec<UnitInfo>,
    /// The units' offsets, for `dbspec_unit_list_find`.
    ranges: Vec<Unit>,
}

struct UnitInfo {
    complete: bool,
    changes_setting: Vec<CString>,
    terminator: CString,
}

impl DbspecUnitList {
    fn new(units: Vec<Unit>) -> Result<Self> {
        let infos = units
            .iter()
            .map(|u| {
                Ok(UnitInfo {
                    complete: u.complete,
                    changes_setting: u
                        .changes_setting
                        .iter()
                        .map(|s| c_string(s))
                        .collect::<Result<_>>()?,
                    terminator: c_string(&u.terminator)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(DbspecUnitList {
            units: units.iter().map(DbspecUnit::from).collect(),
            infos,
            ranges: units,
        })
    }

    fn info(&self, index: usize) -> Result<&UnitInfo> {
        self.infos.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!("index {index} >= unit count {}", self.infos.len()))
        })
    }
}

// SAFETY: the list owns the C strings it hands out and never changes.
unsafe impl Send for DbspecUnitList {}
// SAFETY: as above; the list is immutable.
unsafe impl Sync for DbspecUnitList {}

/// Reads `len` bytes of UTF-8 input.
///
/// # Safety
/// `data` must be valid for reads of `len` bytes (it may be NULL only if `len` is 0).
unsafe fn input_arg<'a>(data: *const c_char, len: usize) -> Result<&'a str> {
    let bytes: &[u8] = if len == 0 {
        &[]
    } else if data.is_null() {
        return Err(Error::InvalidArgument("sql is NULL".to_owned()));
    } else {
        // SAFETY: valid for `len` bytes per the caller's contract.
        unsafe { std::slice::from_raw_parts(data.cast(), len) }
    };
    std::str::from_utf8(bytes)
        .map_err(|e| Error::InvalidArgument(format!("sql is not valid UTF-8: {e}")))
}

/// A new profile: `profile` with a session setting's current value (`sql_mode` from `SELECT @@sql_mode`, a
/// comma-separated list; `standard_conforming_strings`; `QUOTED_IDENTIFIER`). Profiles are immutable; create a
/// new one when the session changes a setting.
///
/// On success `*out` receives a handle to free with `dbspec_profile_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `name` and `value` NULL or NUL-terminated strings; `out` NULL or
/// valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_with_setting(
    profile: *const DbspecProfile,
    name: *const c_char,
    value: *const c_char,
    out: *mut *mut DbspecProfile,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let name = unsafe { str_arg(name, "name") }?;
        // SAFETY: forwarded caller contract.
        let value = unsafe { str_arg(value, "value") }?;
        let mut settings: Vec<(String, String)> = profile
            .settings
            .iter()
            .filter(|(n, _)| n != name)
            .cloned()
            .collect();
        settings.push((name.to_owned(), value.to_owned()));
        *out = Box::into_raw(Box::new(DbspecProfile {
            specs: Arc::clone(&profile.specs),
            engine: profile.engine.clone(),
            version: profile.version,
            settings,
            catalog: Arc::clone(&profile.catalog),
        }));
        Ok(())
    })
}

/// The tokens of `len` bytes of UTF-8 SQL at `sql` (database-specs README, "Lexing and splitting").
///
/// On success `*out` receives a list to free with `dbspec_token_list_free`; on failure it is set to NULL.
/// Input that is not valid UTF-8 fails with `DBSPEC_STATUS_INVALID_ARGUMENT`.
///
/// # Safety
/// `profile` must be NULL or a live handle; `sql` valid for reads of `len` bytes (NULL only if `len` is 0);
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_tokens(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut DbspecTokenList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        let profile = profile.profile()?;
        let tokens = profile.tokens(sql)?;
        *out = Box::into_raw(Box::new(DbspecTokenList::new(&tokens)?));
        Ok(())
    })
}

/// The number of tokens in a list; 0 for NULL.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_token_list_len(list: *const DbspecTokenList) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.tokens.len())
}

/// Token number `index` (from 0), copied to `*out`. Its strings stay valid until the list is freed.
///
/// # Safety
/// `list` must be NULL or a live list; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_token_list_get(
    list: *const DbspecTokenList,
    index: usize,
    out: *mut DbspecToken,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        let token = list.tokens.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "index {index} >= token count {}",
                list.tokens.len()
            ))
        })?;
        *out = DbspecToken { ..*token };
        Ok(())
    })
}

/// Frees a token list. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a list from `dbspec_profile_tokens` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_token_list_free(list: *mut DbspecTokenList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// The units a client sends for a script of `len` bytes of UTF-8 SQL: statements, or batches where the
/// dialect has a batch separator. Delimiter commands and batch separators are consumed, never sent.
///
/// On success `*out` receives a list to free with `dbspec_unit_list_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `sql` valid for reads of `len` bytes (NULL only if `len` is 0);
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_split(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut DbspecUnitList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        let units = profile.profile()?.split(sql)?;
        *out = Box::into_raw(Box::new(DbspecUnitList::new(units)?));
        Ok(())
    })
}

/// The number of units in a list; 0 for NULL.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_unit_list_len(list: *const DbspecUnitList) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.units.len())
}

/// Unit number `index` (from 0), copied to `*out`.
///
/// # Safety
/// `list` must be NULL or a live list; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_unit_list_get(
    list: *const DbspecUnitList,
    index: usize,
    out: *mut DbspecUnit,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        *out = *list.units.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!("index {index} >= unit count {}", list.units.len()))
        })?;
        Ok(())
    })
}

/// Frees a unit list. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a list from `dbspec_profile_split` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_unit_list_free(list: *mut DbspecUnitList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// The tokens as JSON, like `dbspecs show tokens --json` (its `tokens` array): `[{"kind", "start", "end",
/// "text", "sub"?, "version"?, "terminator"?, "count"?, "unterminated"?}]`, offsets in bytes.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_tokens`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_tokens_json(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        *out = into_c_string(profile.profile()?.tokens_json(sql)?)?;
        Ok(())
    })
}

/// The units as JSON, like `dbspecs show split --json` (its `units` array): `[{"kind", "start", "end", "text",
/// "repeat"?, "complete"?: false, "changes_setting"?: [setting]}]`, offsets in bytes.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_split`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_split_json(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        *out = into_c_string(profile.profile()?.split_json(sql)?)?;
        Ok(())
    })
}

/// The terminator argument of the `_from` functions: NULL or empty for the dialect's.
///
/// # Safety
/// `ptr` must be NULL or a NUL-terminated string.
unsafe fn terminator_arg<'a>(ptr: *const c_char) -> Result<Option<&'a str>> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: forwarded caller contract.
    Ok(Some(unsafe { str_arg(ptr, "terminator") }?))
}

/// `dbspec_profile_split` with the terminator in effect at the start of `sql`: a unit's terminator
/// (`dbspec_unit_list_info`), to split again from that unit's start (ADR-0005). NULL or "" is the dialect's.
/// Since ABI 0.8.
///
/// # Safety
/// As `dbspec_profile_split`; `terminator` NULL or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_split_from(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    terminator: *const c_char,
    out: *mut *mut DbspecUnitList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        // SAFETY: forwarded caller contract.
        let terminator = unsafe { terminator_arg(terminator) }?;
        let units = profile.profile()?.split_from(sql, terminator)?;
        *out = Box::into_raw(Box::new(DbspecUnitList::new(units)?));
        Ok(())
    })
}

/// `dbspec_profile_split_from` with options: `flags` is 0 or `DBSPEC_SPLIT_*` values combined with `|`; an unknown
/// flag is `DBSPEC_STATUS_INVALID_ARGUMENT`. Since ABI 0.11.
///
/// # Safety
/// As `dbspec_profile_split_from`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_split_with(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    terminator: *const c_char,
    flags: u32,
    out: *mut *mut DbspecUnitList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        // SAFETY: forwarded caller contract.
        let terminator = unsafe { terminator_arg(terminator) }?;
        let unknown = flags & !DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS;
        if unknown != 0 {
            return Err(Error::InvalidArgument(format!(
                "unknown split flags {unknown:#x}"
            )));
        }
        let options = SplitOptions {
            terminator,
            whole_executable_comments: flags & DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS != 0,
        };
        let units = profile.profile()?.split_with(sql, options)?;
        *out = Box::into_raw(Box::new(DbspecUnitList::new(units)?));
        Ok(())
    })
}

/// What `DbspecUnit` does not hold (`dbspec_unit_list_info`). Since ABI 0.8.
#[repr(C)]
pub struct DbspecUnitInfo {
    /// False only for the last unit, when the script ends inside a block or an unterminated quote or comment.
    pub complete: bool,
    /// How many settings the unit changes for the session (`dbspec_unit_list_changed_setting`): run it, read the
    /// new value and use `dbspec_profile_with_setting` for the units after it.
    pub changes_setting_count: usize,
    /// The terminator in effect at the unit's start, for `dbspec_profile_split_from` /
    /// `dbspec_profile_highlight`. Valid until the list is freed.
    pub terminator: *const c_char,
}

/// More about unit number `index`, written to `*out`.
///
/// # Safety
/// `list` must be NULL or a live list; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_unit_list_info(
    list: *const DbspecUnitList,
    index: usize,
    out: *mut DbspecUnitInfo,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        let info = list.info(index)?;
        *out = DbspecUnitInfo {
            complete: info.complete,
            changes_setting_count: info.changes_setting.len(),
            terminator: info.terminator.as_ptr(),
        };
        Ok(())
    })
}

/// The name of setting number `k` that unit `index` changes (`sql_mode`), in `*out`; valid until the list is freed.
///
/// # Safety
/// `list` must be NULL or a live list; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_unit_list_changed_setting(
    list: *const DbspecUnitList,
    index: usize,
    k: usize,
    out: *mut *const c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null();
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        let info = list.info(index)?;
        *out = info
            .changes_setting
            .get(k)
            .ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "setting {k} >= count {}",
                    info.changes_setting.len()
                ))
            })?
            .as_ptr();
        Ok(())
    })
}

/// The index of the last unit that starts at or before byte `offset`: the statement under the cursor. Fails with
/// `DBSPEC_STATUS_NOT_FOUND` when the offset is before the first unit (or the list is empty); `*index` is then 0.
///
/// # Safety
/// `list` must be NULL or a live list; `index` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_unit_list_find(
    list: *const DbspecUnitList,
    offset: usize,
    index: *mut usize,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let index = unsafe { out_arg(index, "index") }?;
        *index = 0;
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        *index = unit_at(&list.ranges, offset)
            .ok_or_else(|| Error::NotFound(format!("a unit at or before offset {offset}")))?;
        Ok(())
    })
}

/// The class of a token for highlighting (database-specs README, "Highlighting"; `dbspec_token_class_name` gives
/// its name there). Since ABI 0.8.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecTokenClass {
    KeywordReserved = 0,
    KeywordNonreserved = 1,
    /// A data type at a type position.
    Type = 2,
    /// A function call.
    Function = 3,
    Identifier = 4,
    IdentifierQuoted = 5,
    String = 6,
    Number = 7,
    CommentLine = 8,
    CommentBlock = 9,
    CommentHint = 10,
    /// An executable comment's markers (its content is SQL), or the whole comment where its version does not apply.
    CommentExecutable = 11,
    Operator = 12,
    Punctuation = 13,
    Parameter = 14,
    Variable = 15,
    /// A client command, `DELIMITER`, a batch separator.
    ClientCommand = 16,
    /// A string, quoted identifier or comment left open at the end of the input.
    Unterminated = 17,
    Unknown = 18,
}

impl From<TokenClass> for DbspecTokenClass {
    fn from(c: TokenClass) -> Self {
        use DbspecTokenClass as D;
        match c {
            TokenClass::KeywordReserved => D::KeywordReserved,
            TokenClass::KeywordNonreserved => D::KeywordNonreserved,
            TokenClass::Type => D::Type,
            TokenClass::Function => D::Function,
            TokenClass::Identifier => D::Identifier,
            TokenClass::IdentifierQuoted => D::IdentifierQuoted,
            TokenClass::String => D::String,
            TokenClass::Number => D::Number,
            TokenClass::CommentLine => D::CommentLine,
            TokenClass::CommentBlock => D::CommentBlock,
            TokenClass::CommentHint => D::CommentHint,
            TokenClass::CommentExecutable => D::CommentExecutable,
            TokenClass::Operator => D::Operator,
            TokenClass::Punctuation => D::Punctuation,
            TokenClass::Parameter => D::Parameter,
            TokenClass::Variable => D::Variable,
            TokenClass::ClientCommand => D::ClientCommand,
            TokenClass::Unterminated => D::Unterminated,
            TokenClass::Unknown => D::Unknown,
        }
    }
}

const TOKEN_CLASS_NAMES: [&CStr; 19] = [
    c"keyword.reserved",
    c"keyword.nonreserved",
    c"type",
    c"function",
    c"identifier",
    c"identifier.quoted",
    c"string",
    c"number",
    c"comment.line",
    c"comment.block",
    c"comment.hint",
    c"comment.executable",
    c"operator",
    c"punctuation",
    c"parameter",
    c"variable",
    c"client-command",
    c"unterminated",
    c"unknown",
];

/// database-specs' name of a token class (`keyword.reserved`); NULL for a value that is no class. The string is
/// static. Since ABI 0.8.
#[unsafe(no_mangle)]
pub extern "C" fn dbspec_token_class_name(token_class: i32) -> *const c_char {
    usize::try_from(token_class)
        .ok()
        .and_then(|k| TOKEN_CLASS_NAMES.get(k))
        .map_or(std::ptr::null(), |s| s.as_ptr())
}

/// A classified token: bytes `start..end` of the input (a batch separator without the whitespace around it).
/// Since ABI 0.8.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecClassifiedToken {
    pub token_class: DbspecTokenClass,
    /// The lexer's kind of the token.
    pub kind: DbspecTokenKind,
    pub start: usize,
    pub end: usize,
}

impl From<&ClassifiedToken> for DbspecClassifiedToken {
    fn from(c: &ClassifiedToken) -> Self {
        DbspecClassifiedToken {
            token_class: c.class.into(),
            kind: c.kind.into(),
            start: c.start,
            end: c.end,
        }
    }
}

/// The classified tokens of an input (`dbspec_profile_highlight`). Immutable.
pub struct DbspecHighlightList {
    tokens: Vec<DbspecClassifiedToken>,
}

/// Every token but whitespace of `len` bytes of UTF-8 SQL at `sql`, with its class for highlighting, the
/// dialect's context rules applied (database-specs README, "Highlighting"). `terminator`: the one in effect at the
/// start of `sql` (a unit's, `dbspec_unit_list_info`), NULL or "" for the dialect's; an editor classifies again from
/// the start of the unit a change is in (ADR-0005). Since ABI 0.8.
///
/// On success `*out` receives a list to free with `dbspec_highlight_list_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_tokens`; `terminator` NULL or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_highlight(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    terminator: *const c_char,
    out: *mut *mut DbspecHighlightList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        // SAFETY: forwarded caller contract.
        let terminator = unsafe { terminator_arg(terminator) }?;
        let tokens = profile.profile()?.highlight_from(sql, terminator)?;
        *out = Box::into_raw(Box::new(DbspecHighlightList {
            tokens: tokens.iter().map(DbspecClassifiedToken::from).collect(),
        }));
        Ok(())
    })
}

/// The number of tokens in a list; 0 for NULL.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_highlight_list_len(list: *const DbspecHighlightList) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.tokens.len())
}

/// Token number `index` (from 0), copied to `*out`.
///
/// # Safety
/// `list` must be NULL or a live list; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_highlight_list_get(
    list: *const DbspecHighlightList,
    index: usize,
    out: *mut DbspecClassifiedToken,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        *out = *list.tokens.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "index {index} >= token count {}",
                list.tokens.len()
            ))
        })?;
        Ok(())
    })
}

/// Frees a highlight list. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a list from `dbspec_profile_highlight` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_highlight_list_free(list: *mut DbspecHighlightList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// The classified tokens as JSON, like `dbspecs show highlight --json` (its `tokens`): `[{"class", "start",
/// "end", "text"}]`, offsets in bytes. Since ABI 0.8.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_tokens`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_highlight_json(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        *out = into_c_string(profile.profile()?.highlight_json(sql)?)?;
        Ok(())
    })
}

/// `name` as a quoted identifier of this server's dialect and session settings (database-specs README,
/// "Queries and templates"). Fails with `INVALID_VALUE` where the dialect cannot write it.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `name` NULL or a NUL-terminated string; `out` NULL or valid for
/// writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_quote_identifier(
    profile: *const DbspecProfile,
    name: *const c_char,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let name = unsafe { str_arg(name, "name") }?;
        *out = into_c_string(profile.profile()?.quote_identifier(name)?)?;
        Ok(())
    })
}

/// `value` as a string literal of this server's dialect, with the escapes of its session settings
/// (`NO_BACKSLASH_ESCAPES`, `standard_conforming_strings`). Fails with `INVALID_VALUE` where the dialect cannot
/// write it.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_quote_identifier`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_quote_string(
    profile: *const DbspecProfile,
    value: *const c_char,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let value = unsafe { str_arg(value, "value") }?;
        *out = into_c_string(profile.profile()?.quote_string(value)?)?;
        Ok(())
    })
}

// --- queries (database-specs README, "Queries and templates") ---

/// A query for one server: the contract and its variant (`dbspec_profile_query`). Immutable; keeps the bundle
/// alive.
pub struct DbspecQuery {
    profile: DbspecProfile,
    id: String,
}

impl DbspecQuery {
    fn with<T>(&self, body: impl FnOnce(&QueryVariant<'_>) -> Result<T>) -> Result<T> {
        let profile = self.profile.profile()?;
        body(&profile.query(&self.id)?)
    }
}

/// A query or operation parameter, as text (read per the parameter's type or kind: integers in decimal;
/// booleans `1`/`0` for queries, `true`/`false` for operations).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecParam {
    pub name: *const c_char,
    pub value: *const c_char,
}

/// How a driver writes placeholders (`dbspec_query_bind`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecPlaceholderKind {
    /// The text alone (`?`); values in order of occurrence, a name used twice twice.
    Positional = 0,
    /// The text and a number (`$1`); names numbered in order of first occurrence.
    Numbered = 1,
    /// The text and the name (`:name`, `@name`).
    Named = 2,
}

/// The SQL in a driver's placeholder style and the parameter names in the order the driver takes the values.
pub struct DbspecBoundQuery {
    sql: CString,
    names: Vec<CString>,
}

/// Kind of a transformed cell.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecCellKind {
    Null = 0,
    Text = 1,
    Integer = 2,
    Boolean = 3,
}

/// A cell of transformed rows. `text` is set for `TEXT` (valid until the rows are freed), `integer` for
/// `INTEGER`, `boolean` for `BOOLEAN`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecCell {
    pub kind: DbspecCellKind,
    pub text: *const c_char,
    pub integer: i64,
    pub boolean: bool,
}

/// Transformed rows: the contract's columns, then the variant's extra columns.
pub struct DbspecRows {
    columns: Vec<CString>,
    /// Row-major.
    cells: Vec<DbspecCell>,
    _strings: Vec<CString>,
}

// SAFETY: the raw pointers point into `_strings`, owned by the same value and never mutated.
unsafe impl Send for DbspecRows {}
// SAFETY: as above.
unsafe impl Sync for DbspecRows {}

unsafe fn query_arg<'a>(ptr: *const DbspecQuery) -> Result<&'a DbspecQuery> {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { ptr.as_ref() }.ok_or_else(|| Error::InvalidArgument("query is NULL".to_owned()))
}

/// The parameters as (name, value) pairs.
unsafe fn params_arg<'a>(
    params: *const DbspecParam,
    count: usize,
) -> Result<Vec<(&'a str, &'a str)>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if params.is_null() {
        return Err(Error::InvalidArgument("params is NULL".to_owned()));
    }
    // SAFETY: `count` readable elements per the caller's contract.
    let params = unsafe { std::slice::from_raw_parts(params, count) };
    params
        .iter()
        .map(|p| {
            // SAFETY: NUL-terminated strings per the caller's contract.
            Ok((unsafe { str_arg(p.name, "param name") }?, unsafe {
                str_arg(p.value, "param value")
            }?))
        })
        .collect()
}

fn c_string(value: &str) -> Result<CString> {
    CString::new(value).map_err(|_| Error::InvalidValue(format!("string contains NUL: {value:?}")))
}

/// The query `id` for this server. Fails with `NOT_FOUND` for an id that is not in the bundle and `NO_VARIANT`
/// when no variant applies (a gap, or the engine lacks the feature).
///
/// On success `*out` receives a handle to free with `dbspec_query_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `id` NULL or a NUL-terminated string; `out` NULL or valid for
/// writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_query(
    profile: *const DbspecProfile,
    id: *const c_char,
    out: *mut *mut DbspecQuery,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let id = unsafe { str_arg(id, "id") }?;
        profile.profile()?.query(id)?;
        *out = Box::into_raw(Box::new(DbspecQuery {
            profile: DbspecProfile {
                specs: Arc::clone(&profile.specs),
                engine: profile.engine.clone(),
                version: profile.version,
                settings: profile.settings.clone(),
                catalog: Arc::clone(&profile.catalog),
            },
            id: id.to_owned(),
        }));
        Ok(())
    })
}

/// Frees a query handle. NULL is ignored.
///
/// # Safety
/// `query` must be NULL or a handle from `dbspec_profile_query` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_query_free(query: *mut DbspecQuery) {
    if !query.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(query) });
    }
}

/// The query as JSON: `{"id", "title", "parameters": [{"name", "type"}], "columns": [{"name", "type",
/// "nullable", "enum"?}], "extra_columns": [name], "inline_parameters": [name], "transform": bool, "sql"}`
/// (`sql` as in the bundle, with `{{name}}` and `:name`).
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `query` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_query_info_json(
    query: *const DbspecQuery,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let query = unsafe { query_arg(query) }?;
        *out = into_c_string(query.with(|q| Ok(q.info_json()))?)?;
        Ok(())
    })
}

/// The SQL with the inline parameters quoted and substituted and the placeholders in the driver's style
/// (`kind` with `text`: `POSITIONAL` + `"?"`, `NUMBERED` + `"$"`, `NAMED` + `":"`). Only the inline parameters
/// are needed; `INVALID_VALUE` when one is missing or cannot be quoted in this dialect.
///
/// On success `*out` receives a handle to free with `dbspec_bound_query_free`; on failure it is set to NULL.
///
/// # Safety
/// `query` must be NULL or a live handle; `params` NULL (with `count` 0) or `count` readable parameters;
/// `text` NULL or a NUL-terminated string; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_query_bind(
    query: *const DbspecQuery,
    params: *const DbspecParam,
    count: usize,
    kind: DbspecPlaceholderKind,
    text: *const c_char,
    out: *mut *mut DbspecBoundQuery,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let query = unsafe { query_arg(query) }?;
        // SAFETY: forwarded caller contract.
        let params = unsafe { params_arg(params, count) }?;
        // SAFETY: forwarded caller contract.
        let text = unsafe { str_arg(text, "text") }?.to_owned();
        let style = match kind {
            DbspecPlaceholderKind::Positional => PlaceholderStyle::Positional(text),
            DbspecPlaceholderKind::Numbered => PlaceholderStyle::Numbered(text),
            DbspecPlaceholderKind::Named => PlaceholderStyle::Named(text),
        };
        let (sql, names) = query.with(|q| Ok(q.render(&params)?.bind(&style)))?;
        *out = Box::into_raw(Box::new(DbspecBoundQuery {
            sql: c_string(&sql)?,
            names: names.iter().map(|n| c_string(n)).collect::<Result<_>>()?,
        }));
        Ok(())
    })
}

/// The bound SQL; valid until the handle is freed. NULL for a NULL handle.
///
/// # Safety
/// `bound` must be NULL or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_bound_query_sql(bound: *const DbspecBoundQuery) -> *const c_char {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { bound.as_ref() }.map_or(std::ptr::null(), |b| b.sql.as_ptr())
}

/// How many values the driver takes (0 for a NULL handle).
///
/// # Safety
/// `bound` must be NULL or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_bound_query_param_count(bound: *const DbspecBoundQuery) -> usize {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { bound.as_ref() }.map_or(0, |b| b.names.len())
}

/// The parameter name of value number `index` (from 0); valid until the handle is freed. NULL for a NULL
/// handle or an index out of range.
///
/// # Safety
/// `bound` must be NULL or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_bound_query_param_name(
    bound: *const DbspecBoundQuery,
    index: usize,
) -> *const c_char {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { bound.as_ref() }
        .and_then(|b| b.names.get(index))
        .map_or(std::ptr::null(), |n| n.as_ptr())
}

/// Frees a bound query. NULL is ignored.
///
/// # Safety
/// `bound` must be NULL or a handle from `dbspec_query_bind` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_bound_query_free(bound: *mut DbspecBoundQuery) {
    if !bound.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(bound) });
    }
}

/// The SQL with inline parameters and its placeholders as JSON, like `rendered` in `dbspecs show query ...
/// --param --json`: `{"sql", "placeholders": [{"name", "start", "end"}]}`, offsets in bytes.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_query_bind`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_query_render_json(
    query: *const DbspecQuery,
    params: *const DbspecParam,
    count: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let query = unsafe { query_arg(query) }?;
        // SAFETY: forwarded caller contract.
        let params = unsafe { params_arg(params, count) }?;
        *out = into_c_string(query.with(|q| Ok(q.render(&params)?.to_json()))?)?;
        Ok(())
    })
}

/// Runs the variant's transform on raw rows: `columns` names the `column_count` raw columns, `cells` holds
/// `row_count * column_count` values row by row (text as the client read it, NULL for SQL NULL). Fails with
/// `INVALID_ARGUMENT` for a variant without a transform (its SQL returns the contract's columns) and
/// `INVALID_VALUE` for a row that does not fit.
///
/// On success `*out` receives rows to free with `dbspec_rows_free`; on failure it is set to NULL.
///
/// # Safety
/// `query` must be NULL or a live handle; `params` as in `dbspec_query_bind`; `columns` `column_count`
/// NUL-terminated strings; `cells` `row_count * column_count` pointers, each NULL or a NUL-terminated string;
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_query_transform(
    query: *const DbspecQuery,
    params: *const DbspecParam,
    param_count: usize,
    columns: *const *const c_char,
    column_count: usize,
    cells: *const *const c_char,
    row_count: usize,
    out: *mut *mut DbspecRows,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let query = unsafe { query_arg(query) }?;
        // SAFETY: forwarded caller contract.
        let params = unsafe { params_arg(params, param_count) }?;
        let total = row_count.checked_mul(column_count).ok_or_else(|| {
            Error::InvalidArgument("row_count * column_count overflows".to_owned())
        })?;
        let slice =
            |ptr: *const *const c_char, len: usize, name: &str| -> Result<&[*const c_char]> {
                if len == 0 {
                    Ok(&[])
                } else if ptr.is_null() {
                    Err(Error::InvalidArgument(format!("{name} is NULL")))
                } else {
                    // SAFETY: `len` readable pointers per the caller's contract.
                    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
                }
            };
        let names = slice(columns, column_count, "columns")?
            .iter()
            // SAFETY: NUL-terminated strings per the caller's contract.
            .map(|&p| unsafe { str_arg(p, "column name") })
            .collect::<Result<Vec<_>>>()?;
        let values = slice(cells, total, "cells")?
            .iter()
            .map(|&p| {
                if p.is_null() {
                    Ok(None)
                } else {
                    // SAFETY: NUL-terminated string per the caller's contract.
                    unsafe { str_arg(p, "cell") }.map(Some)
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let rows: Vec<Vec<Option<&str>>> = if column_count == 0 {
            vec![Vec::new(); row_count]
        } else {
            values.chunks(column_count).map(<[_]>::to_vec).collect()
        };
        let (result_columns, result) = query.with(|q| {
            let names_out: Vec<String> = q
                .columns()
                .iter()
                .map(|c| c.name.clone())
                .chain(q.extra_columns().into_iter().map(str::to_owned))
                .collect();
            Ok((names_out, q.transform(&params, &names, &rows)?))
        })?;
        let mut strings = Vec::new();
        let mut cells_out = Vec::with_capacity(result.len() * result_columns.len());
        for cell in result.iter().flatten() {
            let mut c = DbspecCell {
                kind: DbspecCellKind::Null,
                text: std::ptr::null(),
                integer: 0,
                boolean: false,
            };
            match cell {
                Cell::Null => {}
                Cell::Text(t) => {
                    let s = c_string(t)?;
                    c.kind = DbspecCellKind::Text;
                    c.text = s.as_ptr();
                    strings.push(s);
                }
                Cell::Integer(i) => {
                    c.kind = DbspecCellKind::Integer;
                    c.integer = *i;
                }
                Cell::Boolean(b) => {
                    c.kind = DbspecCellKind::Boolean;
                    c.boolean = *b;
                }
            }
            cells_out.push(c);
        }
        *out = Box::into_raw(Box::new(DbspecRows {
            columns: result_columns
                .iter()
                .map(|n| c_string(n))
                .collect::<Result<_>>()?,
            cells: cells_out,
            _strings: strings,
        }));
        Ok(())
    })
}

/// Number of columns of transformed rows (0 for NULL).
///
/// # Safety
/// `rows` must be NULL or live rows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_rows_column_count(rows: *const DbspecRows) -> usize {
    // SAFETY: live rows per the caller's contract when non-NULL.
    unsafe { rows.as_ref() }.map_or(0, |r| r.columns.len())
}

/// Name of column `index` (from 0); valid until the rows are freed. NULL for NULL or out of range.
///
/// # Safety
/// `rows` must be NULL or live rows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_rows_column_name(
    rows: *const DbspecRows,
    index: usize,
) -> *const c_char {
    // SAFETY: live rows per the caller's contract when non-NULL.
    unsafe { rows.as_ref() }
        .and_then(|r| r.columns.get(index))
        .map_or(std::ptr::null(), |n| n.as_ptr())
}

/// Number of rows (0 for NULL).
///
/// # Safety
/// `rows` must be NULL or live rows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_rows_len(rows: *const DbspecRows) -> usize {
    // SAFETY: live rows per the caller's contract when non-NULL.
    unsafe { rows.as_ref() }.map_or(0, |r| {
        if r.columns.is_empty() {
            0
        } else {
            r.cells.len() / r.columns.len()
        }
    })
}

/// The cell at `row`, `column` (from 0), copied to `*out`; its text stays valid until the rows are freed.
///
/// # Safety
/// `rows` must be NULL or live rows; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_rows_get(
    rows: *const DbspecRows,
    row: usize,
    column: usize,
    out: *mut DbspecCell,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: live rows per the caller's contract when non-NULL.
        let rows = unsafe { rows.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("rows is NULL".to_owned()))?;
        let width = rows.columns.len();
        if column >= width
            || row
                .checked_mul(width)
                .is_none_or(|i| i + column >= rows.cells.len())
        {
            return Err(Error::InvalidArgument(format!(
                "cell ({row}, {column}) is outside {} rows x {width} columns",
                rows.cells.len().checked_div(width).unwrap_or(0)
            )));
        }
        *out = rows.cells[row * width + column];
        Ok(())
    })
}

/// Frees transformed rows. NULL is ignored.
///
/// # Safety
/// `rows` must be NULL or rows from `dbspec_query_transform` that have not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_rows_free(rows: *mut DbspecRows) {
    if !rows.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(rows) });
    }
}

/// `dbspec_query_transform` with JSON, like `rows` in `dbspecs show query ... --rows --json`: raw rows
/// `[{"column": "text" | null, ...}]` in, `[{"name": value, ...}]` out.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `query` must be NULL or a live handle; `params` as in `dbspec_query_bind`; `raw_rows` NULL or a
/// NUL-terminated string; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_query_transform_json(
    query: *const DbspecQuery,
    params: *const DbspecParam,
    count: usize,
    raw_rows: *const c_char,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let query = unsafe { query_arg(query) }?;
        // SAFETY: forwarded caller contract.
        let params = unsafe { params_arg(params, count) }?;
        // SAFETY: forwarded caller contract.
        let raw_rows = unsafe { str_arg(raw_rows, "raw_rows") }?;
        *out = into_c_string(query.with(|q| q.transform_json(&params, raw_rows))?)?;
        Ok(())
    })
}

// --- operations (database-specs README, "Queries and templates", "Operations") ---

/// An operation for one server: the implementation that applies (`dbspec_profile_operation`). Immutable; keeps
/// the bundle alive.
pub struct DbspecOperation {
    profile: DbspecProfile,
    id: String,
}

impl DbspecOperation {
    fn with<T>(&self, body: impl FnOnce(&OperationImpl<'_>) -> Result<T>) -> Result<T> {
        let profile = self.profile.profile()?;
        body(&profile.operation(&self.id)?)
    }
}

/// How an operation's implementation is carried out.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecOperationMethod {
    /// One rendered statement.
    Template = 0,
    /// Several rendered statements, e.g. a table rebuild.
    Emulated = 1,
    /// A client library call instead of SQL (`protocol_call` in `dbspec_operation_info_json`).
    Protocol = 2,
}

impl From<Method> for DbspecOperationMethod {
    fn from(m: Method) -> Self {
        match m {
            Method::Template => DbspecOperationMethod::Template,
            Method::Emulated => DbspecOperationMethod::Emulated,
            Method::Protocol => DbspecOperationMethod::Protocol,
        }
    }
}

/// Rendered statements, to send in order, each on its own (`dbspec_operation_render`).
pub struct DbspecStatementList {
    statements: Vec<CString>,
}

unsafe fn operation_arg<'a>(ptr: *const DbspecOperation) -> Result<&'a DbspecOperation> {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { ptr.as_ref() }.ok_or_else(|| Error::InvalidArgument("operation is NULL".to_owned()))
}

/// The operation `id` for this server. Fails with `NOT_FOUND` for an id that is not in the bundle and
/// `NO_VARIANT` when no implementation applies or its status is unsupported / unknown.
///
/// On success `*out` receives a handle to free with `dbspec_operation_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `id` NULL or a NUL-terminated string; `out` NULL or valid for
/// writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_operation(
    profile: *const DbspecProfile,
    id: *const c_char,
    out: *mut *mut DbspecOperation,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let id = unsafe { str_arg(id, "id") }?;
        profile.profile()?.operation(id)?;
        *out = Box::into_raw(Box::new(DbspecOperation {
            profile: DbspecProfile {
                specs: Arc::clone(&profile.specs),
                engine: profile.engine.clone(),
                version: profile.version,
                settings: profile.settings.clone(),
                catalog: Arc::clone(&profile.catalog),
            },
            id: id.to_owned(),
        }));
        Ok(())
    })
}

/// Frees an operation handle. NULL is ignored.
///
/// # Safety
/// `operation` must be NULL or a handle from `dbspec_profile_operation` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_operation_free(operation: *mut DbspecOperation) {
    if !operation.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(operation) });
    }
}

/// The implementation's status: `SUPPORTED` or `PARTIAL` (others are not available). `*out` is `UNKNOWN` on
/// failure.
///
/// # Safety
/// `operation` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_operation_status(
    operation: *const DbspecOperation,
    out: *mut DbspecSupport,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = DbspecSupport::Unknown;
        // SAFETY: forwarded caller contract.
        let operation = unsafe { operation_arg(operation) }?;
        *out = operation.with(|o| Ok(o.status()))?.into();
        Ok(())
    })
}

/// How the implementation is carried out. `*out` is `TEMPLATE` on failure.
///
/// # Safety
/// `operation` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_operation_method(
    operation: *const DbspecOperation,
    out: *mut DbspecOperationMethod,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = DbspecOperationMethod::Template;
        // SAFETY: forwarded caller contract.
        let operation = unsafe { operation_arg(operation) }?;
        *out = operation.with(|o| Ok(o.method()))?.into();
        Ok(())
    })
}

/// The operation as JSON: `{"id", "title", "description"?, "parameters": [{"name", "kind"}], "status",
/// "method", "templates": [text], "protocol_call"?, "result_column"? (name or 1-based position),
/// "requires": [name], "transactional"?, "caveats": [text], "notes": [text]}`.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `operation` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_operation_info_json(
    operation: *const DbspecOperation,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let operation = unsafe { operation_arg(operation) }?;
        *out = into_c_string(operation.with(|o| Ok(o.info_json()))?)?;
        Ok(())
    })
}

/// Renders the statements to send in order, each on its own. Parameters are text: a boolean `true` or
/// `false`, an integer `[+-]?[0-9]+`; empty means not set. Fails with `INVALID_VALUE` for an unknown name, a
/// value its kind cannot take or quote, a required or used parameter that is not set, and `INVALID_ARGUMENT`
/// for a protocol call (no SQL).
///
/// On success `*out` receives a list to free with `dbspec_statement_list_free`; on failure it is set to NULL.
///
/// # Safety
/// `operation` must be NULL or a live handle; `params` NULL (with `count` 0) or `count` readable parameters;
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_operation_render(
    operation: *const DbspecOperation,
    params: *const DbspecParam,
    count: usize,
    out: *mut *mut DbspecStatementList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let operation = unsafe { operation_arg(operation) }?;
        // SAFETY: forwarded caller contract.
        let params = unsafe { params_arg(params, count) }?;
        let statements = operation.with(|o| o.render(&params))?;
        *out = Box::into_raw(Box::new(DbspecStatementList {
            statements: statements
                .iter()
                .map(|s| c_string(s))
                .collect::<Result<_>>()?,
        }));
        Ok(())
    })
}

/// Number of statements (0 for a NULL list).
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_statement_list_len(list: *const DbspecStatementList) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.statements.len())
}

/// Statement number `index` (from 0); valid until the list is freed. NULL for a NULL list or an index out of
/// range.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_statement_list_get(
    list: *const DbspecStatementList,
    index: usize,
) -> *const c_char {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }
        .and_then(|l| l.statements.get(index))
        .map_or(std::ptr::null(), |s| s.as_ptr())
}

/// Frees a statement list. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a list from `dbspec_operation_render` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_statement_list_free(list: *mut DbspecStatementList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// `dbspec_operation_render` as JSON, like `rendered` in `dbspecs show operation ... --param --json`:
/// `{"statements": [sql]}`.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_operation_render`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_operation_render_json(
    operation: *const DbspecOperation,
    params: *const DbspecParam,
    count: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let operation = unsafe { operation_arg(operation) }?;
        // SAFETY: forwarded caller contract.
        let params = unsafe { params_arg(params, count) }?;
        *out = into_c_string(operation.with(|o| o.render_json(&params))?)?;
        Ok(())
    })
}

/// An error as the server or the client library reported it. Zero-initialise it and set what there is.
/// Since ABI 0.9.
#[repr(C)]
pub struct DbspecServerError {
    /// The error number as decimal text (`"1064"`), or the SQLSTATE where the engine identifies errors by it
    /// (PostgreSQL: `"42601"`). NULL if unknown.
    pub code: *const c_char,
    /// The message as the server sent it, nothing a driver adds; NULL if there is none. Bytes that are not valid
    /// UTF-8 are read as replacement characters (servers cut messages inside a character).
    pub message: *const c_char,
    /// The protocol's position is set: 1-based, in characters (PostgreSQL's `P` field).
    pub has_position: bool,
    pub position: u32,
    /// The protocol's line is set (SQL Server's ERROR token). Leave it out if the error came from a procedure.
    pub has_line: bool,
    pub line: u32,
    /// The protocol's severity is set (SQL Server's ERROR token).
    pub has_severity: bool,
    pub severity: u32,
}

/// The strings of a `DbspecServerError`, owned: the message may need decoding.
struct ServerErrorArg<'a> {
    code: Option<&'a str>,
    message: Option<std::borrow::Cow<'a, str>>,
    position: Option<u32>,
    line: Option<u32>,
    severity: Option<u32>,
}

impl ServerErrorArg<'_> {
    fn get(&self) -> ServerError<'_> {
        ServerError {
            code: self.code,
            message: self.message.as_deref(),
            position: self.position,
            line: self.line,
            severity: self.severity,
        }
    }
}

/// # Safety
/// `ptr` must be NULL or point to an initialised `DbspecServerError` whose strings are NULL or NUL-terminated.
unsafe fn server_error_arg<'a>(ptr: *const DbspecServerError) -> Result<ServerErrorArg<'a>> {
    // SAFETY: valid per the caller's contract when non-NULL.
    let e = unsafe { ptr.as_ref() }
        .ok_or_else(|| Error::InvalidArgument("error is NULL".to_owned()))?;
    let code = if e.code.is_null() {
        None
    } else {
        // SAFETY: forwarded caller contract.
        Some(unsafe { str_arg(e.code, "error code") }?)
    };
    let message = if e.message.is_null() {
        None
    } else {
        // SAFETY: NUL-terminated per the caller's contract.
        Some(unsafe { CStr::from_ptr(e.message) }.to_string_lossy())
    };
    Ok(ServerErrorArg {
        code,
        message,
        position: e.has_position.then_some(e.position),
        line: e.has_line.then_some(e.line),
        severity: e.has_severity.then_some(e.severity),
    })
}

/// Where in a statement an error is (`dbspec_profile_locate_error`). Since ABI 0.9.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DbspecErrorLocation {
    /// False: the location is unknown, or the error has none; the other fields are then 0.
    pub located: bool,
    /// Bytes `start..end` of the statement; empty after the last token when the statement ended too early.
    pub start: usize,
    pub end: usize,
    /// The range is the only name in the statement that the message names, not a position the server sent; the error
    /// can come from a routine, trigger or view the statement ran. Show it as a weaker hint.
    pub hint: bool,
}

/// Where in `len` bytes of UTF-8 SQL at `sql` the server says `error` is (database-specs README, "Server errors").
/// `sql` is the statement exactly as it was sent: one unit after splitting. An unknown location is no failure:
/// `out->located` is false (also for messages that are not in English). Since ABI 0.9.
///
/// # Safety
/// `profile` must be NULL or a live handle; `sql` valid for reads of `len` bytes (NULL only if `len` is 0); `error`
/// NULL or an initialised `DbspecServerError` whose strings are NULL or NUL-terminated; `out` NULL or valid for
/// writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_locate_error(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    error: *const DbspecServerError,
    out: *mut DbspecErrorLocation,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = DbspecErrorLocation::default();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        // SAFETY: forwarded caller contract.
        let error = unsafe { server_error_arg(error) }?;
        if let Some(location) = profile.profile()?.locate_error(sql, &error.get())?
            && let Some((start, end)) = location.range
        {
            *out = DbspecErrorLocation {
                located: true,
                start,
                end,
                hint: location.hint,
            };
        }
        Ok(())
    })
}

/// The location as JSON, like the `location` of `dbspecs show errors --sql --json`: `{"start", "end", "text", "rule",
/// "hint"?}`, `{"rule"}` for an error without a location, `null` for an unknown one. Since ABI 0.9.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_locate_error`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_locate_error_json(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    error: *const DbspecServerError,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        // SAFETY: forwarded caller contract.
        let error = unsafe { server_error_arg(error) }?;
        *out = into_c_string(profile.profile()?.locate_error_json(sql, &error.get())?)?;
        Ok(())
    })
}

/// What has to be repeated for a retry to succeed. Since ABI 0.9.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecRetry {
    /// Nothing says that a retry helps.
    None = 0,
    /// The statement: only it was rolled back.
    Statement = 1,
    /// The whole transaction: it was rolled back.
    Transaction = 2,
}

/// The class of an error and its entry in the version's code list (`dbspec_error_info_get`). The strings are valid
/// until the info is freed. Since ABI 0.9.
#[repr(C)]
pub struct DbspecErrorDetails {
    /// `deadlock`, `duplicate-key`, `connection-lost`, `syntax`, ... (database-specs README, "Error catalogue and
    /// classes"; the list can grow); `other` if no rule matches. Never NULL.
    pub error_class: *const c_char,
    pub retry: DbspecRetry,
    /// The symbolic name (`ER_DUP_ENTRY`, `unique_violation`), or NULL.
    pub name: *const c_char,
    /// The SQLSTATE the code list gives for the code, or NULL.
    pub sqlstate: *const c_char,
    /// `client` (a code of the client library), `warning`, `success`, or NULL for a server error.
    pub kind: *const c_char,
    /// The code's default severity is known (SQL Server).
    pub has_severity: bool,
    pub severity: u32,
}

/// What an error is (`dbspec_profile_error_info`). Immutable.
pub struct DbspecErrorInfo {
    class: CString,
    retry: DbspecRetry,
    name: Option<CString>,
    sqlstate: Option<CString>,
    kind: Option<CString>,
    severity: Option<u32>,
}

/// What `error` is: its class, whether a retry can succeed, its symbolic name. A code that is not in the lists is no
/// failure: the class is then `other` or what the rules say, without a name. Since ABI 0.9.
///
/// On success `*out` receives an info to free with `dbspec_error_info_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `error` NULL or an initialised `DbspecServerError` whose strings are NULL
/// or NUL-terminated; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_error_info(
    profile: *const DbspecProfile,
    error: *const DbspecServerError,
    out: *mut *mut DbspecErrorInfo,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let error = unsafe { server_error_arg(error) }?;
        let profile = profile.profile()?;
        let info = profile.error_info(&error.get());
        let text = |s: Option<&str>| s.map(c_string).transpose();
        *out = Box::into_raw(Box::new(DbspecErrorInfo {
            class: c_string(info.class)?,
            retry: match info.retry {
                None => DbspecRetry::None,
                Some(Retry::Statement) => DbspecRetry::Statement,
                Some(Retry::Transaction) => DbspecRetry::Transaction,
            },
            name: text(info.name)?,
            sqlstate: text(info.sqlstate)?,
            kind: text(info.kind)?,
            severity: info.severity,
        }));
        Ok(())
    })
}

/// The details of an error info, written to `*out`.
///
/// # Safety
/// `info` must be NULL or a live info; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_error_info_get(
    info: *const DbspecErrorInfo,
    out: *mut DbspecErrorDetails,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live info per the caller's contract when non-NULL.
        let info = unsafe { info.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("info is NULL".to_owned()))?;
        let text = |s: &Option<CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        *out = DbspecErrorDetails {
            error_class: info.class.as_ptr(),
            retry: info.retry,
            name: text(&info.name),
            sqlstate: text(&info.sqlstate),
            kind: text(&info.kind),
            has_severity: info.severity.is_some(),
            severity: info.severity.unwrap_or(0),
        };
        Ok(())
    })
}

/// Frees an error info. NULL is ignored.
///
/// # Safety
/// `info` must be NULL or an info from `dbspec_profile_error_info` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_error_info_free(info: *mut DbspecErrorInfo) {
    if !info.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(info) });
    }
}

/// The error info as JSON, like the `error` of `dbspecs show errors --param code= --json` without its code:
/// `{"class", "retry"?, "rule"?, "name"?, "sqlstate"?, "kind"?, "severity"?}`. Since ABI 0.9.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_error_info`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_error_info_json(
    profile: *const DbspecProfile,
    error: *const DbspecServerError,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let error = unsafe { server_error_arg(error) }?;
        *out = into_c_string(profile.profile()?.error_info_json(&error.get()))?;
        Ok(())
    })
}

/// Whether a statement returns a result set. Since ABI 0.9.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecStatementRows {
    /// The statement is unknown.
    Unknown = 0,
    No = 1,
    Yes = 2,
    /// On its arguments or the routine it calls.
    Depends = 3,
}

/// What a statement writes. Since ABI 0.9.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecStatementWrites {
    /// The statement is unknown.
    Unknown = 0,
    No = 1,
    /// Rows.
    Data = 2,
    /// Objects, privileges, persisted settings.
    Schema = 3,
    Depends = 4,
}

/// How a statement behaves in an open transaction. Since ABI 0.9.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecStatementTransaction {
    /// The statement is unknown.
    Unknown = 0,
    /// It runs, ROLLBACK undoes it.
    Transactional = 1,
    /// It runs, ROLLBACK does not undo it, the transaction stays open.
    NonTransactional = 2,
    /// It commits the open transaction (MySQL DDL), even if it fails.
    ImplicitCommit = 3,
    /// It fails inside a transaction.
    NotAllowed = 4,
    /// It begins, ends or marks a transaction.
    Control = 5,
    Depends = 6,
}

/// A statement of a unit with its class and facts (`dbspec_profile_classify`). The strings are valid until the list
/// is freed. Since ABI 0.9.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecStatementInfo {
    /// Bytes `start..end` of the input.
    pub start: usize,
    pub end: usize,
    /// `dml.select`, `ddl.create-table`, `admin.show`, ... (the list grows with database-specs); NULL for an unknown
    /// statement, whose facts are all UNKNOWN.
    pub statement_class: *const c_char,
    /// Where the main statement starts (after a WITH clause, parentheses); `start` for an unknown statement.
    pub main_start: usize,
    pub rows: DbspecStatementRows,
    pub writes: DbspecStatementWrites,
    pub transaction: DbspecStatementTransaction,
    /// It changes the current schema or database (`USE`).
    pub changes_schema: bool,
    /// It changes session settings (`SET`).
    pub changes_settings: bool,
    /// It changes the state of the transaction (`BEGIN`, `COMMIT`, `SET autocommit`).
    pub changes_transaction: bool,
}

/// The statements of a unit (`dbspec_profile_classify`). Immutable.
pub struct DbspecStatementInfoList {
    statements: Vec<DbspecStatementInfo>,
    /// Owns the strings the statements point to.
    _classes: Vec<CString>,
}

// SAFETY: the raw pointers point into `_classes`, which the list owns and never changes.
unsafe impl Send for DbspecStatementInfoList {}
// SAFETY: as above; the list is immutable.
unsafe impl Sync for DbspecStatementInfoList {}

impl DbspecStatementInfoList {
    fn new(statements: &[ClassifiedStatement<'_>]) -> Result<Self> {
        let mut classes = Vec::new();
        let mut out = Vec::with_capacity(statements.len());
        for s in statements {
            let mut info = DbspecStatementInfo {
                start: s.start,
                end: s.end,
                statement_class: std::ptr::null(),
                main_start: s.start,
                rows: DbspecStatementRows::Unknown,
                writes: DbspecStatementWrites::Unknown,
                transaction: DbspecStatementTransaction::Unknown,
                changes_schema: false,
                changes_settings: false,
                changes_transaction: false,
            };
            if let Some(i) = &s.info {
                use DbspecStatementTransaction as T;
                let class = c_string(i.class)?;
                info.statement_class = class.as_ptr();
                classes.push(class);
                info.main_start = i.main_start;
                info.rows = match i.rows {
                    StatementRows::No => DbspecStatementRows::No,
                    StatementRows::Yes => DbspecStatementRows::Yes,
                    StatementRows::Depends => DbspecStatementRows::Depends,
                };
                info.writes = match i.writes {
                    StatementWrites::No => DbspecStatementWrites::No,
                    StatementWrites::Data => DbspecStatementWrites::Data,
                    StatementWrites::Schema => DbspecStatementWrites::Schema,
                    StatementWrites::Depends => DbspecStatementWrites::Depends,
                };
                info.transaction = match i.transaction {
                    StatementTransaction::Transactional => T::Transactional,
                    StatementTransaction::NonTransactional => T::NonTransactional,
                    StatementTransaction::ImplicitCommit => T::ImplicitCommit,
                    StatementTransaction::NotAllowed => T::NotAllowed,
                    StatementTransaction::Control => T::Control,
                    StatementTransaction::Depends => T::Depends,
                };
                info.changes_schema = i.changes.current_schema;
                info.changes_settings = i.changes.settings;
                info.changes_transaction = i.changes.transaction;
            }
            out.push(info);
        }
        Ok(DbspecStatementInfoList {
            statements: out,
            _classes: classes,
        })
    }
}

/// The statements of one unit as a client sends it (after splitting), each with its class and what a client needs to
/// know before it sends it (database-specs README, "Statement classification"): one, unless the dialect's unit is a
/// batch; none for a unit without words or an engine without rules. Since ABI 0.9.
///
/// On success `*out` receives a list to free with `dbspec_statement_info_list_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `sql` valid for reads of `len` bytes (NULL only if `len` is 0);
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_classify(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut DbspecStatementInfoList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        let profile = profile.profile()?;
        *out = Box::into_raw(Box::new(DbspecStatementInfoList::new(
            &profile.classify(sql)?,
        )?));
        Ok(())
    })
}

/// The number of statements in a list; 0 for NULL.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_statement_info_list_len(
    list: *const DbspecStatementInfoList,
) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.statements.len())
}

/// Statement number `index` (from 0), copied to `*out`.
///
/// # Safety
/// `list` must be NULL or a live list; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_statement_info_list_get(
    list: *const DbspecStatementInfoList,
    index: usize,
    out: *mut DbspecStatementInfo,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live list per the caller's contract when non-NULL.
        let list = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        *out = *list.statements.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "index {index} >= statement count {}",
                list.statements.len()
            ))
        })?;
        Ok(())
    })
}

/// Frees a statement info list. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a list from `dbspec_profile_classify` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_statement_info_list_free(list: *mut DbspecStatementInfoList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// The statements as JSON, like the `statements` of `dbspecs show statement --json`: `[{"start", "end", "statement":
/// {"class", "rule", "start", "rows", "writes", "transaction", "changes"?} or null}]`, offsets in bytes.
/// Since ABI 0.9.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_classify`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_classify_json(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        *out = into_c_string(profile.profile()?.classify_json(sql)?)?;
        Ok(())
    })
}

// --- completion and catalogues (ABI 0.10) ---

/// Slot of a completion: a column.
pub const DBSPEC_SLOT_COLUMN: u32 = 1;
/// Slot of a completion: a function (`dbspec_profile_functions`).
pub const DBSPEC_SLOT_FUNCTION: u32 = 2;
/// Slot of a completion: a keyword (the profile's keyword list; inside a call with its own syntax the parameters' values).
pub const DBSPEC_SLOT_KEYWORD: u32 = 4;
/// Slot of a completion: a data type (`dbspec_profile_types`).
pub const DBSPEC_SLOT_TYPE: u32 = 8;
/// Slot of a completion: a table reference: a schema or a table; also a CTE of the statement.
pub const DBSPEC_SLOT_RELATION: u32 = 16;
/// Slot of a completion: a table of the statement or the schema.
pub const DBSPEC_SLOT_TABLE: u32 = 32;
/// Slot of a completion: a schema.
pub const DBSPEC_SLOT_SCHEMA: u32 = 64;
/// Slot of a completion: the name of something the statement creates: nothing to offer.
pub const DBSPEC_SLOT_NEW_NAME: u32 = 128;
/// Slot of a completion: a new alias: nothing to offer.
pub const DBSPEC_SLOT_NEW_ALIAS: u32 = 256;
/// Slot of a completion: the rules do not know the position.
pub const DBSPEC_SLOT_UNKNOWN: u32 = 512;
/// Kind of a function: scalar.
pub const DBSPEC_FUNCTION_KIND_SCALAR: u32 = 1;
/// Kind of a function: aggregate.
pub const DBSPEC_FUNCTION_KIND_AGGREGATE: u32 = 2;
/// Kind of a function: window.
pub const DBSPEC_FUNCTION_KIND_WINDOW: u32 = 4;
/// Kind of a function: table.
pub const DBSPEC_FUNCTION_KIND_TABLE: u32 = 8;
/// Kind of a function: procedure.
pub const DBSPEC_FUNCTION_KIND_PROCEDURE: u32 = 16;

/// Strings that a handle owns and its entries point to.
#[derive(Default)]
struct Texts(Vec<CString>);

impl Texts {
    fn add(&mut self, text: &str) -> Result<*const c_char> {
        let text = c_string(text)?;
        let ptr = text.as_ptr();
        self.0.push(text);
        Ok(ptr)
    }

    fn option(&mut self, text: Option<&str>) -> Result<*const c_char> {
        text.map_or(Ok(std::ptr::null()), |t| self.add(t))
    }

    fn all<S: AsRef<str>>(&mut self, texts: &[S]) -> Result<Vec<*const c_char>> {
        texts.iter().map(|t| self.add(t.as_ref())).collect()
    }
}

fn at<'a, T>(items: &'a [T], index: usize, what: &str) -> Result<&'a T> {
    items.get(index).ok_or_else(|| {
        Error::InvalidArgument(format!("index {index} >= {what} count {}", items.len()))
    })
}

/// What fits at a cursor (`dbspec_completion_get`). The strings are valid until the completion is freed.
/// Since ABI 0.10.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecCompletionInfo {
    /// `DBSPEC_SLOT_*` bits; 0: nothing to complete (inside a string, comment, number or variable).
    pub slots: u32,
    /// Bytes of the input a choice replaces: the word or quoted name at the cursor, else empty at the cursor.
    pub replace_start: usize,
    pub replace_end: usize,
    /// The name before a `.` at the cursor, without quotes, or NULL.
    pub qualifier: *const c_char,
    /// The qualifier names relation number `qualifier_relation`; else it is a schema or unknown.
    pub has_qualifier_relation: bool,
    pub qualifier_relation: usize,
    /// Relations in scope (`dbspec_completion_relation`).
    pub relation_count: usize,
    /// CTEs of the statement (`dbspec_completion_cte`), candidates for a relation.
    pub cte_count: usize,
    /// The function of the innermost call around the cursor, or NULL (`dbspec_profile_functions_json` has its
    /// signatures).
    pub function: *const c_char,
    /// The argument the cursor is in is known, counted from 0; else a keyword separates the arguments
    /// (`CAST(x AS |`).
    pub has_argument: bool,
    pub argument: usize,
    /// Parameters that may begin or go on at the cursor, for a call with its own syntax
    /// (`dbspec_completion_parameter`).
    pub parameter_count: usize,
    /// Calls around the innermost one (`dbspec_completion_outer_call`).
    pub outer_call_count: usize,
}

/// Since ABI 0.10.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecRelationKind {
    Table = 0,
    Cte = 1,
    /// A subquery in FROM.
    Derived = 2,
    /// A table function.
    Function = 3,
}

/// A relation in scope, or a CTE. Since ABI 0.10.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecRelation {
    /// As written, without quotes, qualified with dots; NULL for a derived table. A CTE's is in lower case.
    pub name: *const c_char,
    /// NULL if there is none.
    pub alias: *const c_char,
    pub kind: DbspecRelationKind,
    /// The statement names the columns (`dbspec_completion_relation_column`, `dbspec_completion_cte_column`); else ask
    /// the schema.
    pub has_columns: bool,
    pub column_count: usize,
}

/// What fits a parameter of a call with its own syntax. Since ABI 0.10.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecParameterSlot {
    Expression = 0,
    Type = 1,
    /// One of the parameter's values.
    Keyword = 2,
    /// A new name.
    Name = 3,
    /// Expressions with commas between them.
    List = 4,
    Unknown = 5,
}

/// Since ABI 0.10.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecParameter {
    pub name: *const c_char,
    pub slot: DbspecParameterSlot,
    /// The words a keyword parameter takes (`dbspec_completion_parameter_value`).
    pub value_count: usize,
}

/// A call around the innermost one. Since ABI 0.10.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecCall {
    pub function: *const c_char,
    pub has_argument: bool,
    pub argument: usize,
}

/// What fits at a cursor (`dbspec_profile_complete`). Immutable.
pub struct DbspecCompletion {
    info: DbspecCompletionInfo,
    relations: Vec<DbspecRelation>,
    relation_columns: Vec<Vec<*const c_char>>,
    ctes: Vec<DbspecRelation>,
    cte_columns: Vec<Vec<*const c_char>>,
    parameters: Vec<DbspecParameter>,
    parameter_values: Vec<Vec<*const c_char>>,
    outer_calls: Vec<DbspecCall>,
    _texts: Texts,
}

// SAFETY: the raw pointers point into `_texts`, which the handle owns and never changes.
unsafe impl Send for DbspecCompletion {}
// SAFETY: as above; the handle is immutable.
unsafe impl Sync for DbspecCompletion {}

impl DbspecCompletion {
    fn new(c: &Completion<'_>) -> Result<Self> {
        let mut texts = Texts::default();
        let slots = c.slots.iter().fold(0, |bits, s| {
            bits | match s {
                Slot::Column => DBSPEC_SLOT_COLUMN,
                Slot::Function => DBSPEC_SLOT_FUNCTION,
                Slot::Keyword => DBSPEC_SLOT_KEYWORD,
                Slot::Type => DBSPEC_SLOT_TYPE,
                Slot::Relation => DBSPEC_SLOT_RELATION,
                Slot::Table => DBSPEC_SLOT_TABLE,
                Slot::Schema => DBSPEC_SLOT_SCHEMA,
                Slot::NewName => DBSPEC_SLOT_NEW_NAME,
                Slot::NewAlias => DBSPEC_SLOT_NEW_ALIAS,
                Slot::Unknown => DBSPEC_SLOT_UNKNOWN,
            }
        });
        let relation = |name, alias, kind, columns: &Option<Vec<String>>| DbspecRelation {
            name,
            alias,
            kind,
            has_columns: columns.is_some(),
            column_count: columns.as_ref().map_or(0, Vec::len),
        };
        let (mut relations, mut relation_columns) = (Vec::new(), Vec::new());
        for r in &c.relations {
            let kind = match r.kind {
                RelationKind::Table => DbspecRelationKind::Table,
                RelationKind::Cte => DbspecRelationKind::Cte,
                RelationKind::Derived => DbspecRelationKind::Derived,
                RelationKind::Function => DbspecRelationKind::Function,
            };
            let name = texts.option(r.name.as_deref())?;
            let alias = texts.option(r.alias.as_deref())?;
            relations.push(relation(name, alias, kind, &r.columns));
            relation_columns.push(texts.all(r.columns.as_deref().unwrap_or(&[]))?);
        }
        let (mut ctes, mut cte_columns) = (Vec::new(), Vec::new());
        for cte in &c.ctes {
            let name = texts.add(&cte.name)?;
            ctes.push(relation(
                name,
                std::ptr::null(),
                DbspecRelationKind::Cte,
                &cte.columns,
            ));
            cte_columns.push(texts.all(cte.columns.as_deref().unwrap_or(&[]))?);
        }
        let mut call = |c: &Call| -> Result<DbspecCall> {
            Ok(DbspecCall {
                function: texts.add(&c.function)?,
                has_argument: c.argument.is_some(),
                argument: c.argument.unwrap_or(0),
            })
        };
        let signature = c.signature.as_ref();
        let inner = signature.map(|s| call(&s.call)).transpose()?;
        let outer_calls: Vec<DbspecCall> = signature
            .iter()
            .flat_map(|s| &s.outer)
            .map(&mut call)
            .collect::<Result<_>>()?;
        let (mut parameters, mut parameter_values) = (Vec::new(), Vec::new());
        for p in signature.iter().flat_map(|s| &s.params) {
            parameters.push(DbspecParameter {
                name: texts.add(p.name)?,
                slot: match p.slot {
                    ParamSlot::Expression => DbspecParameterSlot::Expression,
                    ParamSlot::Type => DbspecParameterSlot::Type,
                    ParamSlot::Keyword => DbspecParameterSlot::Keyword,
                    ParamSlot::Name => DbspecParameterSlot::Name,
                    ParamSlot::List => DbspecParameterSlot::List,
                    ParamSlot::Unknown => DbspecParameterSlot::Unknown,
                },
                value_count: p.values.len(),
            });
            parameter_values.push(texts.all(p.values)?);
        }
        let qualifier = c.qualifier.as_ref();
        let qualifier_relation = qualifier.and_then(|q| q.relation);
        Ok(DbspecCompletion {
            info: DbspecCompletionInfo {
                slots,
                replace_start: c.replace.0,
                replace_end: c.replace.1,
                qualifier: texts.option(qualifier.map(|q| q.text.as_str()))?,
                has_qualifier_relation: qualifier_relation.is_some(),
                qualifier_relation: qualifier_relation.unwrap_or(0),
                relation_count: relations.len(),
                cte_count: ctes.len(),
                function: inner.map_or(std::ptr::null(), |c| c.function),
                has_argument: inner.is_some_and(|c| c.has_argument),
                argument: inner.map_or(0, |c| c.argument),
                parameter_count: parameters.len(),
                outer_call_count: outer_calls.len(),
            },
            relations,
            relation_columns,
            ctes,
            cte_columns,
            parameters,
            parameter_values,
            outer_calls,
            _texts: texts,
        })
    }
}

/// What fits at byte `offset` of `len` bytes of UTF-8 SQL at `sql`, a script or a statement, complete or not
/// (ADR-0004; database-specs README, "Completion"). The library does not know the schema: the caller offers its own
/// tables and columns for the slots and ranks the choices. An offset inside a character is taken as the character's
/// start, one behind the end as the end. Since ABI 0.10.
///
/// On success `*out` receives a completion to free with `dbspec_completion_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `sql` valid for reads of `len` bytes (NULL only if `len` is 0);
/// `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_complete(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    offset: usize,
    out: *mut *mut DbspecCompletion,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        let completion = DbspecCompletion::new(&profile.profile()?.complete(sql, offset)?)?;
        *out = Box::into_raw(Box::new(completion));
        Ok(())
    })
}

/// The answer without its lists, written to `*out`.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_get(
    completion: *const DbspecCompletion,
    out: *mut DbspecCompletionInfo,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let completion = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        *out = completion.info;
        Ok(())
    })
}

/// Relation number `index` in scope, copied to `*out`.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_relation(
    completion: *const DbspecCompletion,
    index: usize,
    out: *mut DbspecRelation,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let handle = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        *out = *at(&handle.relations, index, "relation")?;
        Ok(())
    })
}

/// The name of column number `k` of relation `index`, valid until the completion is freed.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_relation_column(
    completion: *const DbspecCompletion,
    index: usize,
    k: usize,
    out: *mut *const c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null();
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let completion = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        let texts = at(&completion.relation_columns, index, "relation")?;
        *out = *at(texts, k, "text")?;
        Ok(())
    })
}

/// CTE number `index` of the statement, copied to `*out`.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_cte(
    completion: *const DbspecCompletion,
    index: usize,
    out: *mut DbspecRelation,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let handle = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        *out = *at(&handle.ctes, index, "CTE")?;
        Ok(())
    })
}

/// The name of column number `k` of CTE `index`, valid until the completion is freed.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_cte_column(
    completion: *const DbspecCompletion,
    index: usize,
    k: usize,
    out: *mut *const c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null();
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let completion = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        let texts = at(&completion.cte_columns, index, "CTE")?;
        *out = *at(texts, k, "text")?;
        Ok(())
    })
}

/// Parameter number `index` at the cursor, copied to `*out`.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_parameter(
    completion: *const DbspecCompletion,
    index: usize,
    out: *mut DbspecParameter,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let handle = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        *out = *at(&handle.parameters, index, "parameter")?;
        Ok(())
    })
}

/// Word number `k` that parameter `index` takes, valid until the completion is freed.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_parameter_value(
    completion: *const DbspecCompletion,
    index: usize,
    k: usize,
    out: *mut *const c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null();
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let completion = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        let texts = at(&completion.parameter_values, index, "parameter")?;
        *out = *at(texts, k, "text")?;
        Ok(())
    })
}

/// Call number `index` around the innermost one, from the inside out, copied to `*out`.
///
/// # Safety
/// `completion` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_outer_call(
    completion: *const DbspecCompletion,
    index: usize,
    out: *mut DbspecCall,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let handle = unsafe { completion.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("completion is NULL".to_owned()))?;
        *out = *at(&handle.outer_calls, index, "call")?;
        Ok(())
    })
}

/// Frees it. NULL is ignored.
///
/// # Safety
/// `completion` must be NULL or a handle from `dbspec_profile_complete` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_completion_free(completion: *mut DbspecCompletion) {
    if !completion.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(completion) });
    }
}

/// The completion as JSON, like `dbspecs show complete --json`: `{"slots": [slot], "qualifier": {"text", "relation"} or
/// null, "relations": [{"name", "kind", "alias"?, "columns"?}], "ctes": [{"name", "columns"?}], "replace": {"start",
/// "end", "text"}, "signature": {"function", "argument", "signatures"?, "params"?, "outer"} or null}`, offsets in
/// bytes. Since ABI 0.10.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// As `dbspec_profile_complete`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_complete_json(
    profile: *const DbspecProfile,
    sql: *const c_char,
    len: usize,
    offset: usize,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        // SAFETY: forwarded caller contract.
        let sql = unsafe { input_arg(sql, len) }?;
        *out = into_c_string(profile.profile()?.complete_json(sql, offset)?)?;
        Ok(())
    })
}

/// Whether a function is written with parentheses. Since ABI 0.10.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbspecFunctionParens {
    Required = 0,
    /// `CURRENT_DATE`
    None = 1,
    Optional = 2,
}

/// A built-in function, or a construct such as `CAST` (`dbspec_function_list_get`). The strings are valid until the
/// list is freed. Since ABI 0.10.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecFunction {
    pub name: *const c_char,
    /// `DBSPEC_FUNCTION_KIND_*` bits.
    pub kinds: u32,
    /// Grammar rather than a function (`CAST(x AS type)`).
    pub construct: bool,
    pub parens: DbspecFunctionParens,
    /// One sentence, or NULL.
    pub description: *const c_char,
    /// Link to the vendor's documentation, or NULL.
    pub docs: *const c_char,
}

/// The functions of a server (`dbspec_profile_functions`). Immutable.
pub struct DbspecFunctionList {
    functions: Vec<DbspecFunction>,
    _texts: Texts,
}

// SAFETY: the raw pointers point into `_texts`, which the list owns and never changes.
unsafe impl Send for DbspecFunctionList {}
// SAFETY: as above; the list is immutable.
unsafe impl Sync for DbspecFunctionList {}

fn function_entry(f: &FunctionInfo<'_>, texts: &mut Texts) -> Result<DbspecFunction> {
    let kinds = f.kinds.iter().fold(0, |bits, k| {
        bits | match k.as_str() {
            "scalar" => DBSPEC_FUNCTION_KIND_SCALAR,
            "aggregate" => DBSPEC_FUNCTION_KIND_AGGREGATE,
            "window" => DBSPEC_FUNCTION_KIND_WINDOW,
            "table" => DBSPEC_FUNCTION_KIND_TABLE,
            "procedure" => DBSPEC_FUNCTION_KIND_PROCEDURE,
            _ => 0,
        }
    });
    Ok(DbspecFunction {
        name: texts.add(f.name)?,
        kinds,
        construct: f.construct,
        parens: match f.parens() {
            FunctionParens::Required => DbspecFunctionParens::Required,
            FunctionParens::None => DbspecFunctionParens::None,
            FunctionParens::Optional => DbspecFunctionParens::Optional,
        },
        description: texts.option(f.description)?,
        docs: texts.option(f.docs)?,
    })
}

/// The built-in functions and constructs a client can offer on this server, sorted by name (database-specs README,
/// "Functions"), without the engine's internal ones; an empty list if none is known for the version. Read it once per
/// profile. Since ABI 0.10.
///
/// On success `*out` receives a list to free; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_functions(
    profile: *const DbspecProfile,
    out: *mut *mut DbspecFunctionList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        let mut texts = Texts::default();
        let functions = profile
            .profile()?
            .functions()
            .iter()
            .filter(|f| !f.internal)
            .map(|f| function_entry(f, &mut texts))
            .collect::<Result<Vec<_>>>()?;
        *out = Box::into_raw(Box::new(DbspecFunctionList {
            functions,
            _texts: texts,
        }));
        Ok(())
    })
}

/// The number of entries in a list; 0 for NULL.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_function_list_len(list: *const DbspecFunctionList) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.functions.len())
}

/// Function number `index` (from 0), copied to `*out`.
///
/// # Safety
/// `list` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_function_list_get(
    list: *const DbspecFunctionList,
    index: usize,
    out: *mut DbspecFunction,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let handle = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        *out = *at(&handle.functions, index, "function")?;
        Ok(())
    })
}

/// Frees it. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a handle from `dbspec_profile_functions` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_function_list_free(list: *mut DbspecFunctionList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// The functions called `name` (ignoring case), or every function for NULL, as JSON with their signatures, like the
/// `functions` of `dbspecs show functions --json`: `[{"name", "kinds", "signatures": [{"params", "returns"} or
/// {"arity"} or {"min_arity"}], "forms"?: [{"text", "values"?, "notes"?}], "description"?, "docs"?, "notes"?,
/// "internal"?, "construct"?}]`. Since ABI 0.10.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `name` NULL or a NUL-terminated string; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_functions_json(
    profile: *const DbspecProfile,
    name: *const c_char,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        let name = if name.is_null() {
            None
        } else {
            // SAFETY: forwarded caller contract.
            Some(unsafe { str_arg(name, "name") }?)
        };
        *out = into_c_string(profile.profile()?.functions_json(name))?;
        Ok(())
    })
}

/// A spelling of a data type (`dbspec_type_list_get`). The strings are valid until the list is freed.
/// Since ABI 0.10.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DbspecType {
    /// The spelling: `INT4`, `double precision`.
    pub name: *const c_char,
    /// The type it spells: `INTEGER`.
    pub type_name: *const c_char,
    /// `integer`, `string`, `temporal`, ... (database-specs README, "Data types").
    pub category: *const c_char,
    /// Valid as a column type.
    pub column: bool,
    /// The engine has CAST; `cast`: the spelling is valid there.
    pub has_cast: bool,
    pub cast: bool,
    /// Of the type, or NULL.
    pub description: *const c_char,
    pub docs: *const c_char,
}

/// The data types of a server (`dbspec_profile_types`). Immutable.
pub struct DbspecTypeList {
    types: Vec<DbspecType>,
    _texts: Texts,
}

// SAFETY: the raw pointers point into `_texts`, which the list owns and never changes.
unsafe impl Send for DbspecTypeList {}
// SAFETY: as above; the list is immutable.
unsafe impl Sync for DbspecTypeList {}

fn type_entries(profile: &Profile<'_>, texts: &mut Texts) -> Result<Vec<DbspecType>> {
    let mut out = Vec::new();
    for t in profile.types() {
        let type_name = texts.add(t.name)?;
        let category = texts.add(t.category)?;
        let description = texts.option(t.description)?;
        let docs = texts.option(t.docs)?;
        for s in &t.spellings {
            out.push(DbspecType {
                name: texts.add(s.name)?,
                type_name,
                category,
                column: s.column,
                has_cast: s.cast.is_some(),
                cast: s.cast.unwrap_or(false),
                description,
                docs,
            });
        }
    }
    Ok(out)
}

/// Every spelling of the data types of this server (database-specs README, "Data types"); an empty list if none is
/// known for the version. Since ABI 0.10.
///
/// On success `*out` receives a list to free; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_types(
    profile: *const DbspecProfile,
    out: *mut *mut DbspecTypeList,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        let mut texts = Texts::default();
        let types = type_entries(&profile.profile()?, &mut texts)?;
        *out = Box::into_raw(Box::new(DbspecTypeList {
            types,
            _texts: texts,
        }));
        Ok(())
    })
}

/// The number of entries in a list; 0 for NULL.
///
/// # Safety
/// `list` must be NULL or a live list.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_type_list_len(list: *const DbspecTypeList) -> usize {
    // SAFETY: a live list per the caller's contract when non-NULL.
    unsafe { list.as_ref() }.map_or(0, |l| l.types.len())
}

/// Spelling number `index` (from 0), copied to `*out`.
///
/// # Safety
/// `list` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_type_list_get(
    list: *const DbspecTypeList,
    index: usize,
    out: *mut DbspecType,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        // SAFETY: a live handle per the caller's contract when non-NULL.
        let handle = unsafe { list.as_ref() }
            .ok_or_else(|| Error::InvalidArgument("list is NULL".to_owned()))?;
        *out = *at(&handle.types, index, "type")?;
        Ok(())
    })
}

/// Frees it. NULL is ignored.
///
/// # Safety
/// `list` must be NULL or a handle from `dbspec_profile_types` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_type_list_free(list: *mut DbspecTypeList) {
    if !list.is_null() {
        // SAFETY: allocated by `Box::into_raw`, per the caller's contract.
        drop(unsafe { Box::from_raw(list) });
    }
}

/// The data types as JSON, like the `types` of `dbspecs show types --json`: `[{"name", "category", "spellings":
/// [{"name", "column", "cast"?, "strict"?, "reported"}], "params"?, "description"?, "docs"?, ...}]`.
/// Since ABI 0.10.
///
/// On success `*out` receives a string to free with `dbspec_string_free`; on failure it is set to NULL.
///
/// # Safety
/// `profile` must be NULL or a live handle; `out` NULL or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dbspec_profile_types_json(
    profile: *const DbspecProfile,
    out: *mut *mut c_char,
) -> DbspecStatus {
    guard(|| {
        // SAFETY: forwarded caller contract.
        let out = unsafe { out_arg(out, "out") }?;
        *out = std::ptr::null_mut();
        // SAFETY: forwarded caller contract.
        let profile = unsafe { profile_arg(profile) }?;
        *out = into_c_string(profile.profile()?.types_json())?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    fn last_error() -> Option<String> {
        let ptr = dbspec_last_error();
        (!ptr.is_null()).then(|| unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned())
    }

    fn load(json: &str) -> (DbspecStatus, *mut DbspecSpecs) {
        let mut handle = ptr::null_mut();
        let status = unsafe { dbspec_specs_load_bytes(json.as_ptr(), json.len(), &mut handle) };
        (status, handle)
    }

    #[test]
    fn abi_version_packs_major_and_minor() {
        assert_eq!(dbspec_abi_version() >> 16, DBSPEC_ABI_VERSION_MAJOR);
        assert_eq!(dbspec_abi_version() & 0xffff, DBSPEC_ABI_VERSION_MINOR);
        let version = unsafe { CStr::from_ptr(dbspec_version()) };
        assert_eq!(version.to_str().unwrap(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn load_query_and_free() {
        let (status, handle) =
            load(r#"{"format_version": 3, "engines": {"mysql": {}, "a\"b": {}}}"#);
        assert_eq!(status, DbspecStatus::Ok);
        assert!(!handle.is_null());
        assert_eq!(last_error(), None);

        let mut version = 0u32;
        assert_eq!(
            unsafe { dbspec_specs_format_version(handle, &mut version) },
            DbspecStatus::Ok
        );
        assert_eq!(version, 3);

        let mut json = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_specs_engine_ids_json(handle, &mut json) },
            DbspecStatus::Ok
        );
        assert_eq!(
            unsafe { CStr::from_ptr(json) }.to_str().unwrap(),
            r#"["a\"b","mysql"]"#
        );
        unsafe { dbspec_string_free(json) };
        unsafe { dbspec_specs_free(handle) };
    }

    #[test]
    fn failure_sets_status_message_and_null_handle() {
        let (status, handle) = load(r#"{"format_version": 99, "engines": {}}"#);
        assert_eq!(status, DbspecStatus::UnsupportedFormat);
        assert!(handle.is_null());
        assert!(last_error().unwrap().contains("format_version 99"));

        // The next successful call clears the message.
        let (status, handle) = load(r#"{"format_version": 3, "engines": {}}"#);
        assert_eq!(status, DbspecStatus::Ok);
        assert_eq!(last_error(), None);
        unsafe { dbspec_specs_free(handle) };
    }

    #[test]
    fn null_arguments_are_rejected() {
        let mut handle = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_specs_load_file(ptr::null(), &mut handle) },
            DbspecStatus::InvalidArgument
        );
        assert!(last_error().unwrap().contains("path is NULL"));
        assert_eq!(
            unsafe { dbspec_specs_load_bytes(ptr::null(), 5, &mut handle) },
            DbspecStatus::InvalidArgument
        );
        let mut version = 0u32;
        assert_eq!(
            unsafe { dbspec_specs_format_version(ptr::null(), &mut version) },
            DbspecStatus::InvalidArgument
        );
        unsafe { dbspec_specs_free(ptr::null_mut()) };
        unsafe { dbspec_string_free(ptr::null_mut()) };
    }

    #[test]
    fn missing_file_is_an_io_error() {
        let path = CString::new("/nonexistent/db-specs.json").unwrap();
        let mut handle = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_specs_load_file(path.as_ptr(), &mut handle) },
            DbspecStatus::Io
        );
        assert!(handle.is_null());
    }

    #[test]
    fn panic_does_not_cross_the_boundary() {
        let status = guard(|| panic!("boom"));
        assert_eq!(status, DbspecStatus::Internal);
        assert_eq!(last_error().unwrap(), "internal error: boom");
    }

    #[test]
    fn detection_in_two_steps() {
        let (status, handle) = load(
            r#"{"format_version": 3,
                "engines": {
                    "a": {"protocols": [{"id": "p"}], "identification": {
                        "version_query": "SELECT v()", "version_pattern": "^([0-9]+)\\.([0-9]+)\\.([0-9]+)-A"}},
                    "b": {"protocols": [{"id": "p"}], "identification": {
                        "version_pattern": "^([0-9]+)\\.([0-9]+)(?:\\.([0-9]+))?"}}},
                "protocols": {"p": {"detection_order": ["a", "b"]}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok, "{:?}", last_error());
        let protocol = CString::new("p").unwrap();

        let mut count = 0usize;
        assert_eq!(
            unsafe { dbspec_detection_query_count(handle, protocol.as_ptr(), &mut count) },
            DbspecStatus::Ok
        );
        assert_eq!(count, 2);
        let mut query: *const c_char = ptr::null();
        assert_eq!(
            unsafe { dbspec_detection_query(handle, protocol.as_ptr(), 0, &mut query) },
            DbspecStatus::Ok
        );
        assert_eq!(
            unsafe { CStr::from_ptr(query) }.to_str().unwrap(),
            "SELECT v()"
        );
        assert_eq!(
            unsafe { dbspec_detection_query(handle, protocol.as_ptr(), 1, &mut query) },
            DbspecStatus::Ok
        );
        assert!(query.is_null(), "handshake");
        assert_eq!(
            unsafe { dbspec_detection_query(handle, protocol.as_ptr(), 2, &mut query) },
            DbspecStatus::InvalidArgument
        );

        // The query failed; the handshake decides.
        let handshake = CString::new("7.1 build").unwrap();
        let answers = [ptr::null(), handshake.as_ptr()];
        let mut found = DbspecDetected {
            engine: ptr::null(),
            major: 9,
            minor: 9,
            patch: 9,
        };
        assert_eq!(
            unsafe { dbspec_detect(handle, protocol.as_ptr(), answers.as_ptr(), 2, &mut found) },
            DbspecStatus::Ok
        );
        assert_eq!(
            unsafe { CStr::from_ptr(found.engine) }.to_str().unwrap(),
            "b"
        );
        assert_eq!((found.major, found.minor, found.patch), (7, 1, 0));

        // Nothing matches: Ok with a NULL engine.
        let answers = [ptr::null(), ptr::null()];
        assert_eq!(
            unsafe { dbspec_detect(handle, protocol.as_ptr(), answers.as_ptr(), 2, &mut found) },
            DbspecStatus::Ok
        );
        assert!(found.engine.is_null());

        // Wrong count and unknown protocol.
        assert_eq!(
            unsafe { dbspec_detect(handle, protocol.as_ptr(), answers.as_ptr(), 1, &mut found) },
            DbspecStatus::InvalidArgument
        );
        let unknown = CString::new("nope").unwrap();
        assert_eq!(
            unsafe { dbspec_detection_query_count(handle, unknown.as_ptr(), &mut count) },
            DbspecStatus::NotFound
        );
        assert!(last_error().unwrap().contains("\"nope\""));
        unsafe { dbspec_specs_free(handle) };
    }

    #[test]
    fn last_error_is_per_thread() {
        let (status, _) = load("not json");
        assert_eq!(status, DbspecStatus::Parse);
        std::thread::spawn(|| assert_eq!(last_error(), None))
            .join()
            .unwrap();
        assert!(last_error().is_some());
    }

    #[test]
    fn profile_outlives_specs() {
        let (status, handle) = load(
            r#"{"format_version": 3, "engines": {"e": {"name": "E"}},
                "capabilities": {"dml.returning": {"support": {"e": [{"since": "8", "status": "partial"}]}}},
                "keywords": {"e": {"8.0.1": {"complete": true, "reserved": ["RANK"]}}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok);
        let engine = c"e";
        let mut profile = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_new(handle, engine.as_ptr(), 8, 0, 3, &mut profile) },
            DbspecStatus::Ok
        );
        let mut missing = ptr::dangling_mut::<DbspecProfile>();
        assert_eq!(
            unsafe { dbspec_profile_new(handle, c"nope".as_ptr(), 8, 0, 3, &mut missing) },
            DbspecStatus::NotFound
        );
        assert!(missing.is_null());
        unsafe { dbspec_specs_free(handle) };

        let mut support = DbspecSupport::Unsupported;
        assert_eq!(
            unsafe { dbspec_profile_capability(profile, c"dml.returning".as_ptr(), &mut support) },
            DbspecStatus::Ok
        );
        assert_eq!(support, DbspecSupport::Partial);
        assert_eq!(
            unsafe { dbspec_profile_capability(profile, c"nope".as_ptr(), &mut support) },
            DbspecStatus::NotFound
        );
        assert_eq!(support, DbspecSupport::Unknown);

        let mut keyword = DbspecKeyword::Unknown;
        assert_eq!(
            unsafe { dbspec_profile_keyword(profile, c"rank".as_ptr(), &mut keyword) },
            DbspecStatus::Ok
        );
        assert_eq!(keyword, DbspecKeyword::Reserved);
        assert_eq!(
            unsafe { dbspec_profile_keyword(profile, c"other".as_ptr(), &mut keyword) },
            DbspecStatus::Ok
        );
        assert_eq!(keyword, DbspecKeyword::NotKeyword);

        let mut json = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_json(profile, &mut json) },
            DbspecStatus::Ok
        );
        let text = unsafe { CStr::from_ptr(json) }.to_str().unwrap().to_owned();
        assert!(text.contains(r#""version":"8.0.3""#), "{text}");
        unsafe { dbspec_string_free(json) };
        unsafe { dbspec_profile_free(profile) };

        assert_eq!(
            unsafe { dbspec_profile_keyword(ptr::null(), c"rank".as_ptr(), &mut keyword) },
            DbspecStatus::InvalidArgument
        );
    }

    /// ABI 0.8: classified tokens, the unit's terminator and settings, splitting again from a unit, unit at offset.
    #[test]
    fn highlight_unit_info_and_restart() {
        let (status, handle) = load(
            r#"{"format_version": 8, "engines": {"e": {"name": "E", "lexical": "l"}},
                "keywords": {"e": {"1": {"method": "grammar", "complete": true, "reserved": ["SET", "SELECT"]}}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [], "word_pattern": "[a-z_]+"},
                    "strings": [{"kind": "string", "open": "'", "close": "'", "escape": ["double"]}],
                    "numbers": [{"pattern": "[0-9]+", "kind": "integer"}],
                    "setting_changes": [{"setting": "mode", "forms": [{"kind": "set", "statement": ["SET"],
                        "names": ["mode"], "assign": ["="]}]}],
                    "statements": {"terminator": ";", "client_delimiter_command": {"keyword": "DELIMITER"}}}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok, "{:?}", last_error());
        let mut profile = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_new(handle, c"e".as_ptr(), 1, 0, 0, &mut profile) },
            DbspecStatus::Ok
        );
        unsafe { dbspec_specs_free(handle) };

        let sql = "set mode = 'x';\nDELIMITER //\nselect 1// select 'open";
        let mut list = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_profile_highlight(
                    profile,
                    sql.as_ptr().cast(),
                    sql.len(),
                    ptr::null(),
                    &mut list,
                )
            },
            DbspecStatus::Ok
        );
        let mut token = DbspecClassifiedToken {
            token_class: DbspecTokenClass::Unknown,
            kind: DbspecTokenKind::Whitespace,
            start: 0,
            end: 0,
        };
        assert_eq!(
            unsafe { dbspec_highlight_list_get(list, 0, &mut token) },
            DbspecStatus::Ok
        );
        assert_eq!(token.token_class, DbspecTokenClass::KeywordReserved);
        assert_eq!(&sql[token.start..token.end], "set");
        let n = unsafe { dbspec_highlight_list_len(list) };
        assert_eq!(
            unsafe { dbspec_highlight_list_get(list, n - 1, &mut token) },
            DbspecStatus::Ok
        );
        assert_eq!(token.token_class, DbspecTokenClass::Unterminated);
        unsafe { dbspec_highlight_list_free(list) };
        let name =
            unsafe { CStr::from_ptr(dbspec_token_class_name(DbspecTokenClass::Type as i32)) };
        assert_eq!(name.to_str().unwrap(), "type");
        assert!(dbspec_token_class_name(19).is_null());
        assert!(dbspec_token_class_name(-1).is_null());

        let mut units = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_split(profile, sql.as_ptr().cast(), sql.len(), &mut units) },
            DbspecStatus::Ok
        );
        assert_eq!(unsafe { dbspec_unit_list_len(units) }, 3);
        let mut info = DbspecUnitInfo {
            complete: false,
            changes_setting_count: 9,
            terminator: ptr::null(),
        };
        assert_eq!(
            unsafe { dbspec_unit_list_info(units, 0, &mut info) },
            DbspecStatus::Ok
        );
        assert!(info.complete);
        assert_eq!(info.changes_setting_count, 1);
        assert_eq!(
            unsafe { CStr::from_ptr(info.terminator) }.to_str().unwrap(),
            ";"
        );
        let mut setting = ptr::null();
        assert_eq!(
            unsafe { dbspec_unit_list_changed_setting(units, 0, 0, &mut setting) },
            DbspecStatus::Ok
        );
        assert_eq!(unsafe { CStr::from_ptr(setting) }.to_str().unwrap(), "mode");
        assert_eq!(
            unsafe { dbspec_unit_list_changed_setting(units, 0, 1, &mut setting) },
            DbspecStatus::InvalidArgument
        );
        assert!(setting.is_null());
        assert_eq!(
            unsafe { dbspec_unit_list_info(units, 2, &mut info) },
            DbspecStatus::Ok
        );
        assert!(!info.complete);
        assert_eq!(info.changes_setting_count, 0);
        assert_eq!(
            unsafe { CStr::from_ptr(info.terminator) }.to_str().unwrap(),
            "//"
        );

        // The unit under an offset; splitting again from unit 2 with its terminator gives the same unit.
        let mut index = 9;
        let inside = sql.find("1//").unwrap();
        assert_eq!(
            unsafe { dbspec_unit_list_find(units, inside, &mut index) },
            DbspecStatus::Ok
        );
        assert_eq!(index, 1);
        let mut unit = DbspecUnit {
            kind: DbspecUnitKind::Batch,
            start: 0,
            end: 0,
            has_repeat: false,
            repeat: 0,
        };
        assert_eq!(
            unsafe { dbspec_unit_list_get(units, 2, &mut unit) },
            DbspecStatus::Ok
        );
        let rest = &sql[unit.start..];
        unsafe { dbspec_unit_list_free(units) };
        let mut again = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_profile_split_from(
                    profile,
                    rest.as_ptr().cast(),
                    rest.len(),
                    c"//".as_ptr(),
                    &mut again,
                )
            },
            DbspecStatus::Ok
        );
        assert_eq!(unsafe { dbspec_unit_list_len(again) }, 1);
        assert_eq!(
            unsafe { dbspec_unit_list_find(again, 0, &mut index) },
            DbspecStatus::Ok
        );
        assert_eq!(index, 0);
        unsafe { dbspec_unit_list_free(again) };
        let mut empty = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_split(profile, ptr::null(), 0, &mut empty) },
            DbspecStatus::Ok
        );
        assert_eq!(
            unsafe { dbspec_unit_list_find(empty, 0, &mut index) },
            DbspecStatus::NotFound
        );
        unsafe { dbspec_unit_list_free(empty) };
        unsafe { dbspec_profile_free(profile) };
    }

    /// ABI 0.9: error location and class, statement classification.
    #[test]
    fn errors_and_statements() {
        let (status, handle) = load(
            r#"{"format_version": 8, "engines": {"e": {"name": "E", "lexical": "l"}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [], "word_pattern": "[a-z_]+"},
                    "numbers": [{"pattern": "[0-9]+", "kind": "integer"}],
                    "statements": {"terminator": ";"}}},
                "errors": {"e": {
                    "location": [{"id": "near", "codes": [7], "pattern": "near '([^']*)'", "kind": "near-text"}],
                    "classes": [{"id": "dup", "class": "duplicate-key", "codes": [9], "retry": "statement"}]}},
                "error_codes": {"e": {"versions": ["1"], "codes": [
                    {"code": 9, "name": "E_DUP", "versions": [{"since": "1"}]}]}},
                "statements": {"e": {"rules": [{"id": "use", "class": "session.use", "match": [["USE", "<name>"]],
                    "rows": "no", "writes": "no", "transaction": "implicit-commit", "changes": ["current-schema"]}]}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok, "{:?}", last_error());
        let mut profile = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_new(handle, c"e".as_ptr(), 1, 0, 0, &mut profile) },
            DbspecStatus::Ok
        );
        unsafe { dbspec_specs_free(handle) };

        // The message ends in a byte that is not UTF-8.
        let mut error = DbspecServerError {
            code: c"7".as_ptr(),
            message: c"near 'x y' \xff".as_ptr(),
            has_position: false,
            position: 0,
            has_line: false,
            line: 0,
            has_severity: false,
            severity: 0,
        };
        let sql = "a x y";
        let mut location = DbspecErrorLocation::default();
        let mut locate = |error: &DbspecServerError| {
            let status = unsafe {
                dbspec_profile_locate_error(
                    profile,
                    sql.as_ptr().cast(),
                    sql.len(),
                    error,
                    &mut location,
                )
            };
            (status, location)
        };
        let (status, found) = locate(&error);
        assert_eq!(status, DbspecStatus::Ok, "{:?}", last_error());
        assert!(found.located && !found.hint);
        assert_eq!(&sql[found.start..found.end], "x");
        error.code = c"8".as_ptr();
        assert_eq!(
            locate(&error),
            (DbspecStatus::Ok, DbspecErrorLocation::default())
        );

        error.code = c"9".as_ptr();
        let mut info = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_error_info(profile, &error, &mut info) },
            DbspecStatus::Ok
        );
        let mut details = unsafe { std::mem::zeroed::<DbspecErrorDetails>() };
        assert_eq!(
            unsafe { dbspec_error_info_get(info, &mut details) },
            DbspecStatus::Ok
        );
        let text = |p| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
        assert_eq!(text(details.error_class), "duplicate-key");
        assert_eq!(text(details.name), "E_DUP");
        assert_eq!(details.retry, DbspecRetry::Statement);
        assert!(details.sqlstate.is_null() && details.kind.is_null() && !details.has_severity);
        unsafe { dbspec_error_info_free(info) };
        unsafe { dbspec_error_info_free(ptr::null_mut()) };
        assert_eq!(
            unsafe { dbspec_profile_error_info(profile, ptr::null(), &mut info) },
            DbspecStatus::InvalidArgument
        );
        assert!(info.is_null());

        let classify = |sql: &str| {
            let mut list = ptr::null_mut();
            assert_eq!(
                unsafe {
                    dbspec_profile_classify(profile, sql.as_ptr().cast(), sql.len(), &mut list)
                },
                DbspecStatus::Ok
            );
            list
        };
        let list = classify("use shop;");
        assert_eq!(unsafe { dbspec_statement_info_list_len(list) }, 1);
        let mut statement = unsafe { std::mem::zeroed::<DbspecStatementInfo>() };
        assert_eq!(
            unsafe { dbspec_statement_info_list_get(list, 0, &mut statement) },
            DbspecStatus::Ok
        );
        assert_eq!(text(statement.statement_class), "session.use");
        assert_eq!((statement.start, statement.end), (0, 8));
        assert_eq!(statement.rows, DbspecStatementRows::No);
        assert_eq!(
            statement.transaction,
            DbspecStatementTransaction::ImplicitCommit
        );
        assert!(statement.changes_schema && !statement.changes_settings);
        assert_eq!(
            unsafe { dbspec_statement_info_list_get(list, 1, &mut statement) },
            DbspecStatus::InvalidArgument
        );
        unsafe { dbspec_statement_info_list_free(list) };
        let list = classify("other");
        assert_eq!(
            unsafe { dbspec_statement_info_list_get(list, 0, &mut statement) },
            DbspecStatus::Ok
        );
        assert!(statement.statement_class.is_null());
        assert_eq!(statement.rows, DbspecStatementRows::Unknown);
        unsafe { dbspec_statement_info_list_free(list) };
        unsafe { dbspec_profile_free(profile) };
    }

    /// ABI 0.10: completion and the catalogues.
    #[test]
    fn completion_and_catalogues() {
        let (status, handle) = load(
            r#"{"format_version": 8, "engines": {"e": {"name": "E", "lexical": "l"}},
                "keywords": {"e": {"1": {"method": "grammar", "complete": true, "reserved": ["SELECT", "FROM", "AS"]}}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [], "word_pattern": "[a-z_]+"},
                    "statements": {"terminator": ";"}}},
                "context": {"l": {"highlight": {"qualifier": ".", "call": "("}, "completion": {"clauses": [
                    {"open": [["SELECT"]], "slot": "expression", "list": true},
                    {"open": [["FROM"]], "slot": "relation", "list": true}]}}},
                "types": {"e": {"versions": ["1"], "types": [{"name": "INT", "category": "integer", "spellings": [
                    {"name": "int", "column": [{"since": "1"}], "reported": []}]}]}},
                "functions": {"e": {"versions": ["1"], "functions": [
                    {"name": "trim", "kinds": ["scalar"], "versions": [{"since": "1"}], "signatures": [{"arity": 1}],
                     "forms": [{"text": "trim({both|leading} <s>)", "parens": "required", "parts": [
                        {"param": "side", "slot": "keyword", "values": ["both", "leading"]},
                        {"param": "s", "slot": "expression"}]}]},
                    {"name": "secret", "kinds": ["scalar"], "versions": [{"since": "1"}], "internal": true}]}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok, "{:?}", last_error());
        let mut profile = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_new(handle, c"e".as_ptr(), 1, 0, 0, &mut profile) },
            DbspecStatus::Ok
        );
        unsafe { dbspec_specs_free(handle) };
        let text = |p| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
        let complete = |sql: &str, offset| {
            let mut c = ptr::null_mut();
            let status = unsafe {
                dbspec_profile_complete(profile, sql.as_ptr().cast(), sql.len(), offset, &mut c)
            };
            assert_eq!(status, DbspecStatus::Ok, "{:?}", last_error());
            let mut info = unsafe { std::mem::zeroed::<DbspecCompletionInfo>() };
            assert_eq!(
                unsafe { dbspec_completion_get(c, &mut info) },
                DbspecStatus::Ok
            );
            (c, info)
        };

        let (c, info) = complete("select x.na from orders as x, (select a, b from t) d", 11);
        assert_eq!(info.slots, DBSPEC_SLOT_COLUMN);
        assert_eq!((info.replace_start, info.replace_end), (9, 11));
        assert_eq!(text(info.qualifier), "x");
        assert!(info.has_qualifier_relation && info.function.is_null());
        assert_eq!((info.qualifier_relation, info.relation_count), (0, 2));
        let mut relation = unsafe { std::mem::zeroed::<DbspecRelation>() };
        assert_eq!(
            unsafe { dbspec_completion_relation(c, 1, &mut relation) },
            DbspecStatus::Ok
        );
        assert_eq!(relation.kind, DbspecRelationKind::Derived);
        assert!(relation.name.is_null() && relation.has_columns);
        assert_eq!(
            (text(relation.alias), relation.column_count),
            ("d".to_owned(), 2)
        );
        let mut column = ptr::null();
        assert_eq!(
            unsafe { dbspec_completion_relation_column(c, 1, 1, &mut column) },
            DbspecStatus::Ok
        );
        assert_eq!(text(column), "b");
        assert_eq!(
            unsafe { dbspec_completion_relation_column(c, 1, 2, &mut column) },
            DbspecStatus::InvalidArgument
        );
        assert!(column.is_null());
        unsafe { dbspec_completion_free(c) };

        let (c, info) = complete("select trim(", 12);
        assert_eq!(text(info.function), "trim");
        assert!(info.has_argument);
        assert_eq!((info.slots, info.parameter_count), (DBSPEC_SLOT_KEYWORD, 1));
        let mut parameter = unsafe { std::mem::zeroed::<DbspecParameter>() };
        assert_eq!(
            unsafe { dbspec_completion_parameter(c, 0, &mut parameter) },
            DbspecStatus::Ok
        );
        assert_eq!(
            (parameter.slot, parameter.value_count),
            (DbspecParameterSlot::Keyword, 2)
        );
        let mut value = ptr::null();
        assert_eq!(
            unsafe { dbspec_completion_parameter_value(c, 0, 1, &mut value) },
            DbspecStatus::Ok
        );
        assert_eq!(text(value), "leading");
        unsafe { dbspec_completion_free(c) };

        let mut functions = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_functions(profile, &mut functions) },
            DbspecStatus::Ok
        );
        assert_eq!(unsafe { dbspec_function_list_len(functions) }, 1);
        let mut function = unsafe { std::mem::zeroed::<DbspecFunction>() };
        assert_eq!(
            unsafe { dbspec_function_list_get(functions, 0, &mut function) },
            DbspecStatus::Ok
        );
        assert_eq!(text(function.name), "trim");
        assert_eq!(function.kinds, DBSPEC_FUNCTION_KIND_SCALAR);
        unsafe { dbspec_function_list_free(functions) };
        let mut json = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_functions_json(profile, c"TRIM".as_ptr(), &mut json) },
            DbspecStatus::Ok
        );
        assert!(text(json).contains(r#""signatures":[{"arity":1}]"#));
        unsafe { dbspec_string_free(json) };

        let mut types = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_types(profile, &mut types) },
            DbspecStatus::Ok
        );
        assert_eq!(unsafe { dbspec_type_list_len(types) }, 1);
        let mut ty = unsafe { std::mem::zeroed::<DbspecType>() };
        assert_eq!(
            unsafe { dbspec_type_list_get(types, 0, &mut ty) },
            DbspecStatus::Ok
        );
        assert_eq!(
            (text(ty.name), text(ty.type_name)),
            ("int".to_owned(), "INT".to_owned())
        );
        assert!(ty.column && !ty.has_cast);
        unsafe { dbspec_type_list_free(types) };
        unsafe { dbspec_profile_free(profile) };
    }

    #[test]
    fn tokens_split_and_settings() {
        let (status, handle) = load(
            r#"{"format_version": 3, "engines": {"e": {"name": "E", "lexical": "l"}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [{"open": "\"", "close": "\"", "escape": ["double"],
                        "when": {"setting": "mode", "value": "QUOTES", "effect": "enables"}}],
                        "word_pattern": "[a-z]+"},
                    "strings": [{"kind": "string", "open": "'", "close": "'", "escape": ["double"]}],
                    "comments": [{"kind": "line", "open": "--"}],
                    "numbers": [{"pattern": "[0-9]+", "kind": "integer"}],
                    "statements": {"terminator": ";", "client_delimiter_command": {"keyword": "DELIMITER"}}}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok);
        let mut profile = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_new(handle, c"e".as_ptr(), 1, 0, 0, &mut profile) },
            DbspecStatus::Ok
        );
        unsafe { dbspec_specs_free(handle) };

        let sql = "select 'a;b' -- c\n;\nDELIMITER //\nx;y//";
        let mut list = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_tokens(profile, sql.as_ptr().cast(), sql.len(), &mut list) },
            DbspecStatus::Ok
        );
        let mut token = unsafe { std::mem::zeroed::<DbspecToken>() };
        assert_eq!(
            unsafe { dbspec_token_list_get(list, 2, &mut token) },
            DbspecStatus::Ok
        );
        assert_eq!(token.kind, DbspecTokenKind::String);
        assert_eq!(&sql[token.start..token.end], "'a;b'");
        assert_eq!(
            unsafe { CStr::from_ptr(token.sub) }.to_str().unwrap(),
            "string"
        );
        let kinds: Vec<DbspecTokenKind> = (0..unsafe { dbspec_token_list_len(list) })
            .map(|i| {
                assert_eq!(
                    unsafe { dbspec_token_list_get(list, i, &mut token) },
                    DbspecStatus::Ok
                );
                token.kind
            })
            .collect();
        assert!(kinds.contains(&DbspecTokenKind::DelimiterCommand));
        assert_eq!(
            unsafe { dbspec_token_list_get(list, 999, &mut token) },
            DbspecStatus::InvalidArgument
        );
        unsafe { dbspec_token_list_free(list) };

        let mut units = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_split(profile, sql.as_ptr().cast(), sql.len(), &mut units) },
            DbspecStatus::Ok
        );
        let texts: Vec<&str> = (0..unsafe { dbspec_unit_list_len(units) })
            .map(|i| {
                let mut unit = DbspecUnit {
                    kind: DbspecUnitKind::Batch,
                    start: 0,
                    end: 0,
                    has_repeat: true,
                    repeat: 9,
                };
                assert_eq!(
                    unsafe { dbspec_unit_list_get(units, i, &mut unit) },
                    DbspecStatus::Ok
                );
                assert_eq!(unit.kind, DbspecUnitKind::Statement);
                assert!(!unit.has_repeat);
                &sql[unit.start..unit.end]
            })
            .collect();
        assert_eq!(texts, ["select 'a;b' -- c", "x;y"]);
        unsafe { dbspec_unit_list_free(units) };

        // "a" is a word without the setting and a quoted identifier with it.
        let quoted = "\"a\"";
        let mut with = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_profile_with_setting(
                    profile,
                    c"mode".as_ptr(),
                    c"x,quotes".as_ptr(),
                    &mut with,
                )
            },
            DbspecStatus::Ok
        );
        let mut json = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_profile_tokens_json(with, quoted.as_ptr().cast(), quoted.len(), &mut json)
            },
            DbspecStatus::Ok
        );
        let text = unsafe { CStr::from_ptr(json) }.to_str().unwrap().to_owned();
        assert!(text.contains(r#""kind":"identifier""#), "{text}");
        unsafe { dbspec_string_free(json) };
        assert_eq!(
            unsafe {
                dbspec_profile_tokens_json(profile, quoted.as_ptr().cast(), quoted.len(), &mut json)
            },
            DbspecStatus::Ok
        );
        let text = unsafe { CStr::from_ptr(json) }.to_str().unwrap().to_owned();
        assert!(!text.contains("identifier"), "{text}");
        unsafe { dbspec_string_free(json) };

        let bad = [0xffu8, 0xfe];
        assert_eq!(
            unsafe {
                dbspec_profile_split_json(profile, bad.as_ptr().cast(), bad.len(), &mut json)
            },
            DbspecStatus::InvalidArgument
        );
        assert!(json.is_null());
        unsafe { dbspec_profile_free(with) };
        unsafe { dbspec_profile_free(profile) };
    }

    #[test]
    fn queries_bind_and_transform() {
        let (status, handle) = load(
            r#"{"format_version": 3, "engines": {"e": {"name": "E", "lexical": "l"}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [{"open": "`", "close": "`", "escape": ["double"]}],
                                    "preferred_quote": "`", "word_pattern": "[a-z_]+"},
                    "strings": [{"kind": "string", "open": "'", "close": "'", "escape": ["double"]}],
                    "comments": [], "numbers": [], "statements": {"terminator": ";"}}},
                "queries": {"q": {"title": "Q", "parameters": [{"name": "t", "type": "string"}],
                    "result": {"columns": [{"name": "n", "type": "string", "nullable": false},
                                           {"name": "k", "type": "boolean", "nullable": false}]},
                    "variants": [{"engine": "e", "since": "2", "file": "e.sql", "sql": "SHOW {{t}} :t, :t",
                        "inline_parameters": {"t": "identifier"},
                        "transform": {"n": {"column": "Name"}, "k": {"column": "Key", "equals": "PRI"}},
                        "extra_columns": [{"name": "x", "column": "Extra"}]}]}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok);
        let new_profile = |major| {
            let mut profile = ptr::null_mut();
            assert_eq!(
                unsafe { dbspec_profile_new(handle, c"e".as_ptr(), major, 0, 0, &mut profile) },
                DbspecStatus::Ok
            );
            profile
        };
        let (old, profile) = (new_profile(1), new_profile(2));
        unsafe { dbspec_specs_free(handle) };

        let mut query = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_query(old, c"q".as_ptr(), &mut query) },
            DbspecStatus::NoVariant
        );
        assert!(query.is_null());
        assert_eq!(
            unsafe { dbspec_profile_query(profile, c"nope".as_ptr(), &mut query) },
            DbspecStatus::NotFound
        );
        assert_eq!(
            unsafe { dbspec_profile_query(profile, c"q".as_ptr(), &mut query) },
            DbspecStatus::Ok
        );

        let params = [DbspecParam {
            name: c"t".as_ptr(),
            value: c"a`b".as_ptr(),
        }];
        let mut bound = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_query_bind(
                    query,
                    params.as_ptr(),
                    1,
                    DbspecPlaceholderKind::Numbered,
                    c"$".as_ptr(),
                    &mut bound,
                )
            },
            DbspecStatus::Ok
        );
        let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
        assert_eq!(
            text(unsafe { dbspec_bound_query_sql(bound) }),
            "SHOW `a``b` $1, $1"
        );
        assert_eq!(unsafe { dbspec_bound_query_param_count(bound) }, 1);
        assert_eq!(
            text(unsafe { dbspec_bound_query_param_name(bound, 0) }),
            "t"
        );
        assert!(unsafe { dbspec_bound_query_param_name(bound, 1) }.is_null());
        unsafe { dbspec_bound_query_free(bound) };
        assert_eq!(
            unsafe {
                dbspec_query_bind(
                    query,
                    ptr::null(),
                    0,
                    DbspecPlaceholderKind::Positional,
                    c"?".as_ptr(),
                    &mut bound,
                )
            },
            DbspecStatus::InvalidValue
        );
        assert!(bound.is_null());

        let columns = [c"Extra".as_ptr(), c"Key".as_ptr(), c"Name".as_ptr()];
        let cells = [
            ptr::null(),
            c"PRI".as_ptr(),
            c"id".as_ptr(),
            c"e".as_ptr(),
            c"".as_ptr(),
            c"v".as_ptr(),
        ];
        let mut rows = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_query_transform(
                    query,
                    params.as_ptr(),
                    1,
                    columns.as_ptr(),
                    3,
                    cells.as_ptr(),
                    2,
                    &mut rows,
                )
            },
            DbspecStatus::Ok
        );
        assert_eq!(unsafe { dbspec_rows_len(rows) }, 2);
        assert_eq!(unsafe { dbspec_rows_column_count(rows) }, 3);
        assert_eq!(text(unsafe { dbspec_rows_column_name(rows, 2) }), "x");
        let mut cell = unsafe { std::mem::zeroed::<DbspecCell>() };
        assert_eq!(
            unsafe { dbspec_rows_get(rows, 0, 1, &mut cell) },
            DbspecStatus::Ok
        );
        assert_eq!((cell.kind, cell.boolean), (DbspecCellKind::Boolean, true));
        assert_eq!(
            unsafe { dbspec_rows_get(rows, 0, 2, &mut cell) },
            DbspecStatus::Ok
        );
        assert_eq!(cell.kind, DbspecCellKind::Null);
        assert_eq!(
            unsafe { dbspec_rows_get(rows, 1, 0, &mut cell) },
            DbspecStatus::Ok
        );
        assert_eq!(
            (cell.kind, text(cell.text)),
            (DbspecCellKind::Text, "v".to_owned())
        );
        assert_eq!(
            unsafe { dbspec_rows_get(rows, 2, 0, &mut cell) },
            DbspecStatus::InvalidArgument
        );
        unsafe { dbspec_rows_free(rows) };

        let mut json = ptr::null_mut();
        assert_eq!(
            unsafe {
                dbspec_query_transform_json(
                    query,
                    ptr::null(),
                    0,
                    c"[{\"Name\": \"a\", \"Key\": null, \"Extra\": \"z\"}]".as_ptr(),
                    &mut json,
                )
            },
            DbspecStatus::Ok
        );
        assert_eq!(text(json), r#"[{"k":false,"n":"a","x":"z"}]"#);
        unsafe { dbspec_string_free(json) };
        assert_eq!(
            unsafe { dbspec_query_info_json(query, &mut json) },
            DbspecStatus::Ok
        );
        assert!(text(json).contains(r#""extra_columns":["x"]"#));
        unsafe { dbspec_string_free(json) };

        unsafe { dbspec_query_free(query) };
        assert_eq!(
            unsafe { dbspec_profile_quote_string(profile, c"it's".as_ptr(), &mut json) },
            DbspecStatus::Ok
        );
        assert_eq!(text(json), "'it''s'");
        unsafe { dbspec_string_free(json) };
        assert_eq!(
            unsafe { dbspec_profile_quote_identifier(profile, c"a`b".as_ptr(), &mut json) },
            DbspecStatus::Ok
        );
        assert_eq!(text(json), "`a``b`");
        unsafe { dbspec_string_free(json) };
        unsafe { dbspec_profile_free(profile) };
        unsafe { dbspec_profile_free(old) };
    }

    #[test]
    fn operations_render() {
        let (status, handle) = load(
            r#"{"format_version": 3, "engines": {"e": {"name": "E", "lexical": "l"}},
                "lexical": {"l": {
                    "identifiers": {"quotes": [{"open": "`", "close": "`", "escape": ["double"]}],
                                    "preferred_quote": "`", "word_pattern": "[a-z_]+"},
                    "strings": [], "comments": [], "numbers": [], "statements": {"terminator": ";"}}},
                "operations": {"o": {"id": "o", "title": "O",
                    "parameters": [{"name": "t", "kind": "identifier"}, {"name": "c", "kind": "boolean"}],
                    "implementations": {"e": [
                        {"since": "2", "status": "partial", "method": "emulated",
                         "steps": ["A {{t}}", "{{#c}}B{{/c}}", "C"]},
                        {"since": "3", "status": "supported", "method": "protocol", "protocol_call": "p()"}]}}}}"#,
        );
        assert_eq!(status, DbspecStatus::Ok);
        let new_profile = |major| {
            let mut profile = ptr::null_mut();
            assert_eq!(
                unsafe { dbspec_profile_new(handle, c"e".as_ptr(), major, 0, 0, &mut profile) },
                DbspecStatus::Ok
            );
            profile
        };
        let (old, profile, protocol) = (new_profile(1), new_profile(2), new_profile(3));
        unsafe { dbspec_specs_free(handle) };

        let mut op = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_operation(old, c"o".as_ptr(), &mut op) },
            DbspecStatus::NoVariant
        );
        assert!(op.is_null());
        assert_eq!(
            unsafe { dbspec_profile_operation(profile, c"nope".as_ptr(), &mut op) },
            DbspecStatus::NotFound
        );
        assert_eq!(
            unsafe { dbspec_profile_operation(profile, c"o".as_ptr(), &mut op) },
            DbspecStatus::Ok
        );
        let mut support = DbspecSupport::Unknown;
        assert_eq!(
            unsafe { dbspec_operation_status(op, &mut support) },
            DbspecStatus::Ok
        );
        assert_eq!(support, DbspecSupport::Partial);
        let mut method = DbspecOperationMethod::Template;
        assert_eq!(
            unsafe { dbspec_operation_method(op, &mut method) },
            DbspecStatus::Ok
        );
        assert_eq!(method, DbspecOperationMethod::Emulated);

        let params = [
            DbspecParam {
                name: c"t".as_ptr(),
                value: c"a`b".as_ptr(),
            },
            DbspecParam {
                name: c"c".as_ptr(),
                value: c"false".as_ptr(),
            },
        ];
        let mut list = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_operation_render(op, params.as_ptr(), 2, &mut list) },
            DbspecStatus::Ok
        );
        let texts: Vec<String> = (0..unsafe { dbspec_statement_list_len(list) })
            .map(|i| {
                let s = unsafe { CStr::from_ptr(dbspec_statement_list_get(list, i)) };
                s.to_str().unwrap().to_owned()
            })
            .collect();
        assert_eq!(texts, ["A `a``b`", "C"]);
        assert!(unsafe { dbspec_statement_list_get(list, 2) }.is_null());
        unsafe { dbspec_statement_list_free(list) };

        let mut json = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_operation_render_json(op, params.as_ptr(), 1, &mut json) },
            DbspecStatus::Ok
        );
        let text = unsafe { CStr::from_ptr(json) }.to_str().unwrap().to_owned();
        assert_eq!(text, r#"{"statements":["A `a``b`","C"]}"#);
        unsafe { dbspec_string_free(json) };

        let bad = [DbspecParam {
            name: c"c".as_ptr(),
            value: c"yes".as_ptr(),
        }];
        list = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_operation_render(op, bad.as_ptr(), 1, &mut list) },
            DbspecStatus::InvalidValue
        );
        assert!(list.is_null());
        assert!(last_error().unwrap().contains("boolean"));

        assert_eq!(
            unsafe { dbspec_operation_info_json(op, &mut json) },
            DbspecStatus::Ok
        );
        let info: serde_json::Value =
            serde_json::from_str(unsafe { CStr::from_ptr(json) }.to_str().unwrap()).unwrap();
        assert_eq!(info["method"], "emulated");
        unsafe { dbspec_string_free(json) };
        unsafe { dbspec_operation_free(op) };

        let mut op = ptr::null_mut();
        assert_eq!(
            unsafe { dbspec_profile_operation(protocol, c"o".as_ptr(), &mut op) },
            DbspecStatus::Ok
        );
        assert_eq!(
            unsafe { dbspec_operation_render(op, ptr::null(), 0, &mut list) },
            DbspecStatus::InvalidArgument
        );
        unsafe { dbspec_operation_free(op) };
        for p in [old, profile, protocol] {
            unsafe { dbspec_profile_free(p) };
        }
    }
}
