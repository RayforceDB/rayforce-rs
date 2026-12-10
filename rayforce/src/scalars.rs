//! Typed scalar (atom) constructors and readers on [`Value`].
//!
//! Constructors wrap the core `ray_*` atom builders; readers verify the type
//! tag and decode the payload. Temporal encodings match the engine: `date` =
//! days since 2000-01-01, `time` = milliseconds since midnight, `timestamp` =
//! nanoseconds since 2000-01-01 UTC.

use crate::error::{owned, owned_or_panic, Error, Result};
use crate::raw::{self, Raw};
use crate::runtime::assert_on_runtime_thread;
use crate::types::{Elem, Type};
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

    /// A symbol atom (`-RAY_SYM`): interns `s` in the global table.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn sym(s: &str) -> Self {
        assert_on_runtime_thread("Value::sym");
        // SAFETY: on the runtime's thread (asserted above); the core reads the
        // `s.len()` bytes of `s` during the call and copies them into its table.
        let id = unsafe { sys::ray_sym_intern(s.as_ptr().cast(), s.len()) };
        // SAFETY: takes a plain id, and answers an owned atom or an owned error.
        let p = unsafe { sys::ray_sym(id) };
        // SAFETY: `ray_sym`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }

    /// A string atom (`-RAY_STR`).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn string(s: &str) -> Self {
        Self::string_bytes(s.as_bytes())
    }

    /// A string atom holding `bytes` exactly, UTF-8 or not: strings in the
    /// core are bytes.
    pub(crate) fn string_bytes(bytes: &[u8]) -> Self {
        assert_on_runtime_thread("Value::string");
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
    /// ```no_run
    /// # rayforce::Runtime::scope(|_rt| {
    /// let null = rayforce::Value::typed_null(rayforce::Elem::I64)?;
    /// assert!(null.is_null());
    /// # Ok(())
    /// # }).unwrap();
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

    // ---- readers ----

    /// Read a symbol atom as an owned `String`.
    pub fn as_sym(&self) -> Result<String> {
        self.expect_atom(Elem::Sym)?;
        // SAFETY: a `Value` is live on the runtime's thread, and a symbol atom
        // (checked above), which stores its id in the i64 arm.
        let id = unsafe { raw::as_i64(self.as_ptr()) };
        // SAFETY: takes a plain id; answers a borrowed string atom or NULL.
        let s = unsafe { sys::ray_sym_str(id) };
        if s.is_null() {
            return Ok(String::new());
        }
        // SAFETY: `s` is the symbol table's string atom, in its arena and valid
        // until the runtime is destroyed, which cannot happen during this call.
        Ok(unsafe { read_str_atom(s) })
    }

    /// Read a string atom as an owned `String`.
    pub fn as_string(&self) -> Result<String> {
        self.expect_atom(Elem::Str)?;
        // SAFETY: a `Value` is live on the runtime's thread, and a string atom
        // (checked above).
        Ok(unsafe { read_str_atom(self.as_ptr()) })
    }

    /// Verify this is an atom of `elem`.
    fn expect_atom(&self, elem: Elem) -> Result<()> {
        let want = Type::Atom(elem);
        if self.ty() == want {
            Ok(())
        } else {
            Err(Error::mismatch(want.name(), self.ty()))
        }
    }
}

/// Read the bytes of a `-RAY_STR` atom into an owned `String`.
///
/// # Safety
/// `p` must be a live string atom, read on the runtime's thread.
unsafe fn read_str_atom(p: Raw) -> String {
    // SAFETY: `p` is a live string atom (this function's contract); the
    // pointer is borrowed from it.
    let ptr = unsafe { sys::ray_str_ptr(p) }.cast::<u8>();
    // SAFETY: `p` is still a live string atom; the length is read from it.
    let n = unsafe { sys::ray_str_len(p) };
    if ptr.is_null() || n == 0 {
        String::new()
    } else {
        // SAFETY: `ptr` points at the `n` bytes of `p`, which lives for the
        // call and is not written during the copy.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, n) }).into_owned()
    }
}
