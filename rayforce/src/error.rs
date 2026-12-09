//! Error types for the safe API.
//!
//! Core operations return a `*mut ray_t` that may be a `RAY_ERROR` object. We
//! detect it ([`raw::is_err`]), extract the short ASCII code and the per-thread
//! message, free the error, and surface a typed [`RayError`].

use crate::raw::{self, Raw};
use crate::value::Value;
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
            sys::ray_err_t_RAY_ERR_OOM => Self::Oom,
            sys::ray_err_t_RAY_ERR_TYPE => Self::Type,
            sys::ray_err_t_RAY_ERR_RANGE => Self::Range,
            sys::ray_err_t_RAY_ERR_LENGTH => Self::Length,
            sys::ray_err_t_RAY_ERR_RANK => Self::Rank,
            sys::ray_err_t_RAY_ERR_DOMAIN => Self::Domain,
            sys::ray_err_t_RAY_ERR_NYI => Self::Nyi,
            sys::ray_err_t_RAY_ERR_IO => Self::Io,
            sys::ray_err_t_RAY_ERR_SCHEMA => Self::Schema,
            sys::ray_err_t_RAY_ERR_CORRUPT => Self::Corrupt,
            sys::ray_err_t_RAY_ERR_CANCEL => Self::Cancel,
            sys::ray_err_t_RAY_ERR_PARSE => Self::Parse,
            sys::ray_err_t_RAY_ERR_NAME => Self::Name,
            sys::ray_err_t_RAY_ERR_LIMIT => Self::Limit,
            sys::ray_err_t_RAY_ERR_RESERVED => Self::Reserved,
            sys::ray_err_t_RAY_ERR_VERSION => Self::Version,
            sys::ray_err_t_RAY_ERR_FPENV => Self::FpEnv,
            sys::ray_err_t_RAY_ERR_ACCESS => Self::Access,
            _ => Self::Other,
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
        Self {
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
        // SAFETY: takes any value of `e`, and answers a static string.
        let code_str = unsafe { sys::ray_err_code_str(e) };
        Self {
            code: ErrorCode::from_err_t(e),
            // SAFETY: `ray_err_code_str` answers a static, NUL-terminated string.
            code_str: unsafe { cstr_to_string(code_str) },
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
        // SAFETY: `err` is a live error (this function's contract); borrowed.
        let code = ErrorCode::from_err_t(unsafe { sys::ray_err_from_obj(err) });
        // SAFETY: `err` is still live and borrowed; the answer is static text,
        // or NULL for a non-error.
        let code_str = unsafe { sys::ray_err_code(err) };
        // SAFETY: static, NUL-terminated text, or NULL.
        let code_str = unsafe { cstr_to_string(code_str) };
        // SAFETY: the calling thread's last message, or NULL.
        let message = unsafe { sys::ray_error_msg() };
        // SAFETY: NUL-terminated and valid until the next error on this thread,
        // and nothing between here and the copy makes one.
        let message = unsafe { cstr_to_string(message) };
        // ray_release is a no-op for error objects; free explicitly.
        // SAFETY: this function owns `err` (its contract) and reads it no more.
        unsafe { sys::ray_error_free(err) };
        Self {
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
    // SAFETY: `err` is a live error (this function's contract); borrowed.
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

/// A lossy copy of a C string; empty for null.
///
/// # Safety
/// `p` is null or points at a NUL-terminated string that stays valid and
/// unchanged for the call.
unsafe fn cstr_to_string(p: *const std::os::raw::c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: not null, so NUL-terminated and valid (this function's contract).
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// Inspect a freshly-returned, owned core pointer: convert `RAY_ERROR` into
/// `Err` (freeing it), pass everything else through unchanged.
///
/// # Safety
/// `v` must be an owned pointer just returned by a core call (or null).
pub(crate) unsafe fn check(v: Raw) -> Result<Raw> {
    // SAFETY: `v` is null or owned, so live (this function's contract).
    if unsafe { raw::is_err(v) } {
        // SAFETY: an owned error, which `from_obj` takes over and frees.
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
    // SAFETY: `v` is owned, so live (this function's contract).
    if !unsafe { raw::is_lazy(v) } {
        return Ok(v);
    }
    // SAFETY: `v` is an owned lazy handle on the runtime's thread; the call
    // takes its reference (`src/ops/graph.c` releases it) and answers an
    // owned value or error.
    let m = unsafe { sys::ray_lazy_materialize(v) };
    if m.is_null() {
        return Err(RayError::binding("lazy materialization failed"));
    }
    // SAFETY: `m` is not null and owned, so live.
    if unsafe { raw::is_err(m) } {
        // SAFETY: an owned error, which `from_obj` takes over and frees.
        return Err(unsafe { RayError::from_obj(m) });
    }
    Ok(m)
}

/// An owned core answer as a [`Value`]: `Err` for an error, and the null
/// singleton for a bare NULL, which no value the core answers should be.
///
/// # Safety
/// `v` is the owned answer of a core call made on the runtime's thread: a
/// value or an error whose reference passes to this function, or NULL.
pub(crate) unsafe fn owned(v: Raw) -> Result<Value> {
    if v.is_null() {
        return Ok(Value::null());
    }
    // SAFETY: owned (this function's contract), what `check` takes.
    let v = unsafe { check(v) }?;
    // SAFETY: owned, not null and not an error, what `from_owned` takes.
    Ok(unsafe { Value::from_owned(v) })
}

/// As [`owned`], with a lazy answer materialized first.
///
/// # Safety
/// As for [`owned`].
pub(crate) unsafe fn owned_materialized(v: Raw) -> Result<Value> {
    if v.is_null() {
        return Ok(Value::null());
    }
    // SAFETY: owned (this function's contract), what `check` takes.
    let v = unsafe { check(v) }?;
    // SAFETY: owned and not an error, what `materialize` takes.
    let v = unsafe { materialize(v) }?;
    // SAFETY: `materialize` answers an owned, non-error value, never NULL
    // (`ray_lazy_materialize` answers a value or an error).
    Ok(unsafe { Value::from_owned(v) })
}

/// As [`owned`], panicking on an error: for a constructor that has no
/// `Result` to answer, whose failures are allocation and, for `empty_vec` and
/// `empty_list`, a type or capacity the core refuses.
///
/// # Safety
/// As for [`owned`].
#[expect(
    clippy::panic,
    reason = "a constructor has no Result: allocation failure, or a type or capacity the core \
              refuses, panics rather than return a null"
)]
pub(crate) unsafe fn owned_or_panic(v: Raw, what: &str) -> Value {
    // SAFETY: as for `owned`, which is this function's contract.
    match unsafe { owned(v) } {
        Ok(v) => v,
        Err(e) => panic!("rayforce: failed to {what}: {e}"),
    }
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
                // SAFETY: takes any value of `e`, and answers a static string.
                let s = unsafe { sys::ray_err_code_str(e) };
                // SAFETY: `s` is static and NUL-terminated.
                let core_str = unsafe { cstr_to_string(s) };
                if core_str == "error" {
                    break;
                }
                // SAFETY: inside the scope, on its thread; `s` is a NUL-terminated
                // code, and a null format makes an error with no message.
                let obj = unsafe { sys::ray_error(s, std::ptr::null()) };
                // SAFETY: `obj` is the owned error just made; borrowed here.
                let back = unsafe { sys::ray_err_from_obj(obj) };
                // SAFETY: `obj` is still the owned error, now handed to `from_obj`,
                // which frees it; it is not read after.
                let err = unsafe { RayError::from_obj(obj) };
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
