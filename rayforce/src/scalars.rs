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

    /// A boolean atom (`-RAY_BOOL`): `Value::from(b)`.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub(crate) fn bool(v: bool) -> Self {
        assert_on_runtime_thread("Value::from");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_bool(v) };
        // SAFETY: `ray_bool`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// An unsigned byte atom (`-RAY_U8`).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn u8(v: u8) -> Self {
        assert_on_runtime_thread("Value::u8");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_u8(v) };
        // SAFETY: `ray_u8`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// A 16-bit signed integer atom (`-RAY_I16`).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn i16(v: i16) -> Self {
        assert_on_runtime_thread("Value::i16");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_i16(v) };
        // SAFETY: `ray_i16`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// A 32-bit signed integer atom (`-RAY_I32`).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn i32(v: i32) -> Self {
        assert_on_runtime_thread("Value::i32");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_i32(v) };
        // SAFETY: `ray_i32`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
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
    /// A 32-bit float atom (`-RAY_F32`).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn f32(v: f32) -> Self {
        assert_on_runtime_thread("Value::f32");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_f32(v) };
        // SAFETY: `ray_f32`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// A 64-bit float atom (`-RAY_F64`), NaN included: `Value::try_from(x)`
    /// refuses that one.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the atom.
    #[expect(
        clippy::panic,
        reason = "a constructor has no Result: failing to allocate panics, as Box's does"
    )]
    pub(crate) fn f64(v: f64) -> Self {
        Self::try_f64(v).unwrap_or_else(|e| panic!("rayforce: failed to construct atom: {e}"))
    }

    /// [`Value::f64`], `Err` with [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    /// where that panics: for a conversion, which answers a `Result`.
    pub(crate) fn try_f64(v: f64) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_f64(v) };
        // SAFETY: `ray_f64`'s answer, an owned atom or error, not yet used, on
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

    /// A date atom: raw days since 2000-01-01.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn date_days(days: i32) -> Self {
        assert_on_runtime_thread("Value::date_days");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_date(i64::from(days)) };
        // SAFETY: `ray_date`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// A time atom: raw milliseconds since midnight.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn time_millis(ms: i32) -> Self {
        assert_on_runtime_thread("Value::time_millis");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_time(i64::from(ms)) };
        // SAFETY: `ray_time`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// A timestamp atom: raw nanoseconds since 2000-01-01 UTC.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn timestamp_nanos(ns: i64) -> Self {
        assert_on_runtime_thread("Value::timestamp_nanos");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_timestamp(ns) };
        // SAFETY: `ray_timestamp`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }
    /// A timespan atom: a signed duration in raw nanoseconds, what subtracting
    /// two timestamps yields and how a q timespan decodes. `i64::MIN` is its
    /// null.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn timespan_nanos(ns: i64) -> Self {
        assert_on_runtime_thread("Value::timespan_nanos");
        // SAFETY: on the runtime's thread (asserted above); takes a plain value, and the
        // constructor answers an owned atom or an owned error.
        let p = unsafe { sys::ray_timespan(ns) };
        // SAFETY: `ray_timespan`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
    }

    /// A GUID atom from 16 raw bytes.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn guid(bytes: &[u8; 16]) -> Self {
        assert_on_runtime_thread("Value::guid");
        // SAFETY: on the runtime's thread (asserted above); `bytes` is 16
        // readable bytes, which the core copies, and the constructor answers an
        // owned atom or an owned error.
        let p = unsafe { sys::ray_guid(bytes.as_ptr()) };
        // SAFETY: `ray_guid`'s answer, an owned atom or error (never NULL),
        // not yet used: what `owned_or_panic` takes.
        unsafe { owned_or_panic(p, "construct atom") }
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

    /// Read a boolean atom.
    pub fn as_bool(&self) -> Result<bool> {
        self.expect_atom(Elem::B8)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_BOOL` atom (checked above), whose value `as_b8` reads.
        Ok(unsafe { raw::as_b8(self.as_ptr()) })
    }
    /// Read an unsigned-byte atom.
    pub fn as_u8(&self) -> Result<u8> {
        self.expect_atom(Elem::U8)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_U8` atom (checked above), whose value `as_u8` reads.
        Ok(unsafe { raw::as_u8(self.as_ptr()) })
    }
    /// Read an `i16` atom.
    pub fn as_i16(&self) -> Result<i16> {
        self.expect_atom(Elem::I16)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_I16` atom (checked above), whose value `as_i16` reads.
        Ok(unsafe { raw::as_i16(self.as_ptr()) })
    }
    /// Read an `i32` atom.
    pub fn as_i32(&self) -> Result<i32> {
        self.expect_atom(Elem::I32)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_I32` atom (checked above), whose value `as_i32` reads.
        Ok(unsafe { raw::as_i32(self.as_ptr()) })
    }
    /// Read an `i64` atom.
    pub fn as_i64(&self) -> Result<i64> {
        self.expect_atom(Elem::I64)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_I64` atom (checked above), whose value `as_i64` reads.
        Ok(unsafe { raw::as_i64(self.as_ptr()) })
    }
    /// Read an `f32` atom.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the core keeps an f32 atom widened in its f64 slot, so narrowing it back is exact"
    )]
    pub fn as_f32(&self) -> Result<f32> {
        self.expect_atom(Elem::F32)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_F32` atom (checked above), whose value `as_f64` reads.
        Ok(unsafe { raw::as_f64(self.as_ptr()) as f32 })
    }
    /// Read an `f64` atom.
    pub fn as_f64(&self) -> Result<f64> {
        self.expect_atom(Elem::F64)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_F64` atom (checked above), whose value `as_f64` reads.
        Ok(unsafe { raw::as_f64(self.as_ptr()) })
    }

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

    /// Read a date atom as raw days since 2000-01-01.
    pub fn as_date_days(&self) -> Result<i32> {
        self.expect_atom(Elem::Date)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_DATE` atom (checked above), whose value `as_i32` reads.
        Ok(unsafe { raw::as_i32(self.as_ptr()) })
    }
    /// Read a time atom as raw milliseconds since midnight.
    pub fn as_time_millis(&self) -> Result<i32> {
        self.expect_atom(Elem::Time)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_TIME` atom (checked above), whose value `as_i32` reads.
        Ok(unsafe { raw::as_i32(self.as_ptr()) })
    }
    /// Read a timestamp atom as raw nanoseconds since 2000-01-01 UTC.
    pub fn as_timestamp_nanos(&self) -> Result<i64> {
        self.expect_atom(Elem::Timestamp)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_TIMESTAMP` atom (checked above), whose value `as_i64` reads.
        Ok(unsafe { raw::as_i64(self.as_ptr()) })
    }
    /// Read a timespan atom as raw nanoseconds.
    pub fn as_timespan_nanos(&self) -> Result<i64> {
        self.expect_atom(Elem::Timespan)?;
        // SAFETY: a `Value` is live on the runtime's thread, and is a
        // `RAY_TIMESPAN` atom (checked above), whose value `as_i64` reads.
        Ok(unsafe { raw::as_i64(self.as_ptr()) })
    }

    /// Read a GUID atom as 16 raw bytes.
    pub fn as_guid(&self) -> Result<[u8; 16]> {
        self.expect_atom(Elem::Guid)?;
        // SAFETY: a `Value` is live on the runtime's thread, and a GUID atom
        // (checked above), what `guid_bytes` reads.
        Ok(unsafe { raw::guid_bytes(self.as_ptr()) }.unwrap_or([0u8; 16]))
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
