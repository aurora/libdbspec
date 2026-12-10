//! The C ABI. `include/dbspec.h` is generated from this module by cbindgen (`cbindgen.toml`).
//!
//! Rules (ADR-0001, decision 6):
//! - Strings are UTF-8 and NUL-terminated. Strings the library hands over (`char **out`) are freed with
//!   `dbspec_string_free`, never with the caller's allocator.
//! - Every fallible function returns a `DbspecStatus`; the message of a failure is available with
//!   `dbspec_last_error` on the same thread.
//! - No panic crosses the boundary: it is caught and reported as `DBSPEC_STATUS_INTERNAL`.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::error::{DbspecStatus, Error, Result};
use crate::specs::Specs;

/// Major version of the C ABI. Changes only when the ABI breaks; `0` while the ABI is not stable yet.
pub const DBSPEC_ABI_VERSION_MAJOR: u32 = 0;
/// Minor version of the C ABI. Grows when functions are added within one major version.
pub const DBSPEC_ABI_VERSION_MINOR: u32 = 1;

/// A loaded bundle. Immutable; one handle may be used from several threads at the same time.
pub struct DbspecSpecs {
    inner: Specs,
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
unsafe fn specs_arg<'a>(ptr: *const DbspecSpecs) -> Result<&'a Specs> {
    // SAFETY: a live handle per the caller's contract when non-NULL.
    unsafe { ptr.as_ref() }
        .map(|handle| &handle.inner)
        .ok_or_else(|| Error::InvalidArgument("specs is NULL".to_owned()))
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
        *out = Box::into_raw(Box::new(DbspecSpecs { inner: specs }));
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
        *out = Box::into_raw(Box::new(DbspecSpecs { inner: specs }));
        Ok(())
    })
}

/// Frees a bundle handle. NULL is ignored. No profile created from it may be used afterwards.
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
            load(r#"{"format_version": 2, "engines": {"mysql": {}, "a\"b": {}}}"#);
        assert_eq!(status, DbspecStatus::Ok);
        assert!(!handle.is_null());
        assert_eq!(last_error(), None);

        let mut version = 0u32;
        assert_eq!(
            unsafe { dbspec_specs_format_version(handle, &mut version) },
            DbspecStatus::Ok
        );
        assert_eq!(version, 2);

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
        let (status, handle) = load(r#"{"format_version": 2, "engines": {}}"#);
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
    fn last_error_is_per_thread() {
        let (status, _) = load("not json");
        assert_eq!(status, DbspecStatus::Parse);
        std::thread::spawn(|| assert_eq!(last_error(), None))
            .join()
            .unwrap();
        assert!(last_error().is_some());
    }
}
