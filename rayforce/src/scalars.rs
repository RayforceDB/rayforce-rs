//! Typed scalar (atom) constructors and readers on [`Value`].
//!
//! Constructors wrap the core `ray_*` atom builders; readers verify the type
//! tag and decode the payload. Temporal encodings match the engine: `date` =
//! days since 2000-01-01, `time` = milliseconds since midnight, `timestamp` =
//! nanoseconds since 2000-01-01 UTC.
#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "S12 (documentation audit and 2.0 release): this module's audit \
              re-enables what lib.rs allows; the release removes both"
)]

use crate::error::{owned, owned_or_panic, Result};
use crate::raw;
use crate::runtime::assert_on_runtime_thread;
use crate::types::Elem;
use crate::value::Value;
use rayforce_sys as sys;

impl Value {
    // ---- constructors ----

    /// A 64-bit signed integer atom (`-RAY_I64`), `i64::MIN` included:
    /// `Value::try_from(x)` refuses that one.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the atom.
    #[expect(
        clippy::panic,
        reason = "a constructor has no Result: failing to allocate panics, as Box's does"
    )]
    pub(crate) fn i64(v: i64) -> Self {
        Self::try_i64(v).unwrap_or_else(|e| panic!("rayforce: failed to construct atom: {e}"))
    }

    /// [`Value::i64`], `Err` with [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    /// where that panics: for a conversion, which answers a `Result`.
    pub(crate) fn try_i64(v: i64) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_i64(v) };
        // SAFETY: `ray_i64`'s answer, an owned atom or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(p) }
    }

    /// A string atom holding `bytes` exactly, UTF-8 or not: strings in the
    /// core are bytes. Empty `bytes` build the empty string, the core's
    /// null, with no refusal: for the text the crate sends the core itself.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the atom.
    pub(crate) fn string_bytes(bytes: &[u8]) -> Self {
        assert_on_runtime_thread("Value::string_bytes");
        // SAFETY: on the runtime's thread (asserted above); `bytes` is valid for
        // its `len()` bytes, which the core copies, and the constructor answers
        // an owned atom or an owned error.
        let p = unsafe { sys::ray_str(bytes.as_ptr().cast(), bytes.len()) };
        // SAFETY: `ray_str`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }

    /// A symbol atom used as a **name reference** (column / global-env lookup):
    /// the `ATTR_QUOTED` flag is cleared so the query compiler resolves it by
    /// name rather than treating it as a literal symbol.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub(crate) fn name_ref(name: &str) -> Self {
        assert_on_runtime_thread("Value::name_ref");
        // SAFETY: on the runtime's thread (asserted above); the core reads the
        // `name.len()` bytes of `name` during the call and copies them.
        let id = unsafe { sys::ray_sym_intern(name.as_ptr().cast(), name.len()) };
        // SAFETY: takes a plain id, and answers an owned atom or an owned error.
        let p = unsafe { sys::ray_sym(id) };
        // SAFETY: `ray_sym`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        let v = unsafe { owned_or_panic(p, "construct atom") };
        // SAFETY: `v` is the fresh atom `ray_sym` allocated, live, and its only
        // reference is `v`'s, so no other handle sees the attribute change.
        unsafe { raw::set_attrs(v.as_ptr(), 0) };
        v
    }

    /// The typed null atom of `elem`: `0Nl` for [`Elem::I64`], and for
    /// [`Elem::B8`] and [`Elem::U8`] the typed null atom the core allows for
    /// them, though their vectors hold no null.
    ///
    /// The type is an [`Elem`], so no code that names no atom type can be
    /// passed:
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|_rt| {
    /// let null = rayforce::Value::typed_null(5)?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// use rayforce::{Elem, Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let null = Value::typed_null(Elem::I64)?;
    ///     assert!(null.is_null());
    ///     assert_eq!(null.to_string(), "0Nl");
    ///     assert_eq!(Value::typed_null(Elem::B8)?.to_string(), "0Nb");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    /// The core's error when it cannot build the atom, such as
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn typed_null(elem: Elem) -> Result<Self> {
        assert_on_runtime_thread("Value::typed_null");
        // The core takes the atom's own tag, the negated vector code.
        // SAFETY: on the runtime's thread (asserted above); takes a plain tag,
        // and answers an owned atom or an owned error.
        let p = unsafe { sys::ray_typed_null(-elem.code()) };
        // SAFETY: `ray_typed_null`'s answer, an owned atom or error, not yet
        // used, on this thread: what `owned` takes.
        unsafe { owned(p) }
    }
}
