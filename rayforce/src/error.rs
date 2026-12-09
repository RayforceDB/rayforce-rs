//! Error types for the safe API.
//!
//! Core operations return a `*mut ray_t` that may be a `RAY_ERROR` object. We
//! detect it ([`raw::is_err`]), extract the short ASCII code and the per-thread
//! message, free the error, and surface a typed [`RayError`].

use crate::raw::{self, Raw};
use rayforce_sys as sys;
use std::ffi::CStr;
use std::fmt;

/// A categorized RayforceDB error code (mirrors the core `ray_err_t` enum and
/// the short codes carried by `RAY_ERROR` objects).
///
/// The core adds codes, and a variant follows each, so a `match` on this
/// outside the crate needs a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorCode {
    Oom,
    Type,
    Range,
    Length,
    Rank,
    Domain,
    Nyi,
    Io,
    Schema,
    Corrupt,
    Cancel,
    Parse,
    Name,
    Limit,
    /// A reserved name: binding, setting or deleting a name that starts with
    /// `.` (the system namespaces' prefix), or writing a stored column whose
    /// file would land on the symfile or its lock. The five `.ipc.on.*`
    /// connection hooks are exempt, except as a lambda parameter. The core's
    /// code string is `reserve`.
    Reserved,
    /// A serialized object or stored column in a format version this core
    /// does not read or write.
    Version,
    /// Unsupported floating-point controls.
    FpEnv,
    /// Refused in restricted mode.
    Access,
    /// An error the bindings raised, whose `code_str` is empty, or a core code
    /// this crate does not map yet.
    Other,
}

impl ErrorCode {
    /// Map a core `ray_err_t` numeric value.
    fn from_err_t(e: sys::ray_err_t) -> Self {
        match e {
            sys::ray_err_t_RAY_ERR_OOM => ErrorCode::Oom,
            sys::ray_err_t_RAY_ERR_TYPE => ErrorCode::Type,
            sys::ray_err_t_RAY_ERR_RANGE => ErrorCode::Range,
            sys::ray_err_t_RAY_ERR_LENGTH => ErrorCode::Length,
            sys::ray_err_t_RAY_ERR_RANK => ErrorCode::Rank,
            sys::ray_err_t_RAY_ERR_DOMAIN => ErrorCode::Domain,
            sys::ray_err_t_RAY_ERR_NYI => ErrorCode::Nyi,
            sys::ray_err_t_RAY_ERR_IO => ErrorCode::Io,
            sys::ray_err_t_RAY_ERR_SCHEMA => ErrorCode::Schema,
            sys::ray_err_t_RAY_ERR_CORRUPT => ErrorCode::Corrupt,
            sys::ray_err_t_RAY_ERR_CANCEL => ErrorCode::Cancel,
            sys::ray_err_t_RAY_ERR_PARSE => ErrorCode::Parse,
            sys::ray_err_t_RAY_ERR_NAME => ErrorCode::Name,
            sys::ray_err_t_RAY_ERR_LIMIT => ErrorCode::Limit,
            sys::ray_err_t_RAY_ERR_RESERVED => ErrorCode::Reserved,
            sys::ray_err_t_RAY_ERR_VERSION => ErrorCode::Version,
            sys::ray_err_t_RAY_ERR_FPENV => ErrorCode::FpEnv,
            sys::ray_err_t_RAY_ERR_ACCESS => ErrorCode::Access,
            _ => ErrorCode::Other,
        }
    }
}

/// An error returned by a RayforceDB operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RayError {
    /// Categorized error code.
    pub code: ErrorCode,
    /// The raw short code string as produced by the core (e.g. `"type"`).
    pub code_str: String,
    /// Human-readable detail, when the core provided one.
    pub message: String,
}

impl RayError {
    /// Construct a binding-side error (not originating from a core object).
    pub(crate) fn binding(message: impl Into<String>) -> Self {
        RayError {
            code: ErrorCode::Other,
            code_str: String::new(),
            message: message.into(),
        }
    }

    /// An `io` error the bindings raise for a connection the core has already
    /// closed, with the code the core gives a send on one.
    pub(crate) fn io(message: impl Into<String>) -> Self {
        Self::with_code(sys::ray_err_t_RAY_ERR_IO, message.into())
    }

    /// Check a `ray_err_t` a core call answered: `Ok` for `RAY_OK`, otherwise
    /// an error keeping the core's code, its message naming `op`.
    pub(crate) fn check_code(e: sys::ray_err_t, op: impl FnOnce() -> String) -> Result<()> {
        if e == sys::ray_err_t_RAY_OK {
            return Ok(());
        }
        Err(Self::with_code(e, op()))
    }

    /// An error carrying the core's code `e` and its code string.
    fn with_code(e: sys::ray_err_t, message: String) -> Self {
        RayError {
            code: ErrorCode::from_err_t(e),
            // SAFETY: the core answers a static string for any value of `e`.
            code_str: unsafe { cstr_to_string(sys::ray_err_code_str(e)) },
            message,
        }
    }

    /// Name the operation that failed, keeping the core's category and code.
    pub(crate) fn context(mut self, op: &str) -> Self {
        self.message = if self.message.is_empty() {
            op.to_owned()
        } else {
            format!("{op}: {}", self.message)
        };
        self
    }

    /// Build a [`RayError`] from a core `RAY_ERROR` object and release it.
    ///
    /// # Safety
    /// `err` must be a valid `RAY_ERROR` pointer (see [`raw::is_err`]).
    pub(crate) unsafe fn from_obj(err: Raw) -> Self {
        let code = ErrorCode::from_err_t(unsafe { sys::ray_err_from_obj(err) });
        let code_str = unsafe { cstr_to_string(sys::ray_err_code(err)) };
        let message = unsafe { cstr_to_string(sys::ray_error_msg()) };
        // ray_release is a no-op for error objects; free explicitly.
        unsafe { sys::ray_error_free(err) };
        RayError {
            code,
            code_str,
            message,
        }
    }
}

/// The category of a core `RAY_ERROR` object, which stays the caller's: unlike
/// [`RayError::from_obj`] this frees nothing, for a caller that hands the object
/// on, as the IPC guard hands a request's error back to its client.
///
/// # Safety
/// `err` must be a valid `RAY_ERROR` pointer (see [`raw::is_err`]).
pub(crate) unsafe fn code_of(err: Raw) -> ErrorCode {
    ErrorCode::from_err_t(unsafe { sys::ray_err_from_obj(err) })
}

impl fmt::Display for RayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = if self.code_str.is_empty() {
            "rayforce error"
        } else {
            &self.code_str
        };
        if self.message.is_empty() {
            write!(f, "{label}")
        } else {
            write!(f, "{label}: {}", self.message)
        }
    }
}

impl std::error::Error for RayError {}

/// Convenience result alias for the crate.
pub type Result<T> = std::result::Result<T, RayError>;

unsafe fn cstr_to_string(p: *const std::os::raw::c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Inspect a freshly-returned, owned core pointer: convert `RAY_ERROR` into
/// `Err` (freeing it), pass everything else through unchanged.
///
/// # Safety
/// `v` must be an owned pointer just returned by a core call (or null).
pub(crate) unsafe fn check(v: Raw) -> Result<Raw> {
    if unsafe { raw::is_err(v) } {
        Err(unsafe { RayError::from_obj(v) })
    } else {
        Ok(v)
    }
}

/// Materialize a lazy DAG result into a concrete value. A no-op for non-lazy
/// inputs; consumes the lazy reference and returns the owned materialized one.
///
/// # Safety
/// `v` must be an owned, non-error pointer (post-[`check`]).
pub(crate) unsafe fn materialize(v: Raw) -> Result<Raw> {
    if !unsafe { raw::is_lazy(v) } {
        return Ok(v);
    }
    let m = unsafe { sys::ray_lazy_materialize(v) };
    if m.is_null() {
        return Err(RayError::binding("lazy materialization failed"));
    }
    if unsafe { raw::is_err(m) } {
        return Err(unsafe { RayError::from_obj(m) });
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Runtime;

    #[test]
    fn check_code_passes_ok_and_keeps_the_cores_code_otherwise() {
        RayError::check_code(sys::ray_err_t_RAY_OK, || {
            unreachable!("formatted on success")
        })
        .unwrap();
        let err =
            RayError::check_code(sys::ray_err_t_RAY_ERR_RESERVED, || "op".into()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Reserved);
        assert_eq!(err.code_str, "reserve");
        assert_eq!(err.message, "op");
    }

    #[test]
    fn every_core_code_has_its_own_category() {
        Runtime::scope(|_rt| {
            // ray_err_code_str answers "error" past the last code, so the sweep
            // reaches any code a core bump adds. The oracle is the variant's
            // name, not a copy of from_err_t's arms, so a swapped arm fails too.
            let mut e = sys::ray_err_t_RAY_ERR_OOM;
            loop {
                let s = unsafe { sys::ray_err_code_str(e) };
                let core_str = unsafe { cstr_to_string(s) };
                if core_str == "error" {
                    break;
                }
                let (back, err) = unsafe {
                    let obj = sys::ray_error(s, std::ptr::null());
                    (sys::ray_err_from_obj(obj), RayError::from_obj(obj))
                };
                assert_eq!(err.code_str, core_str);
                assert_eq!(back, e, "{err}");
                assert_ne!(err.code, ErrorCode::Other, "{err}");
                let name = format!("{:?}", err.code).to_lowercase();
                assert!(name.starts_with(&err.code_str), "{name} for {err}");
                e += 1;
            }
            assert!(e > sys::ray_err_t_RAY_ERR_ACCESS);
            Ok(())
        })
        .unwrap();
    }
}
