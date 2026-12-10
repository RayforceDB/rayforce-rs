//! Typed homogeneous vectors: `Value<Vector<E>>`.
//!
//! The performance-critical path: [`Value::as_slice`] exposes a fixed-width
//! vector's storage as a zero-copy slice of its cells, and [`Value::vec`]
//! builds one from a slice in a single `memcpy` (`ray_vec_from_raw`) — both
//! avoiding the element-by-element FFI loop the Python bindings pay. A GUID is
//! a fixed-width element too: 16 raw bytes, `[u8; 16]` ([`Value::guid_vec`]).
//!
//! Mutators (`set`/`push`) follow the core's copy-on-write move semantics: they
//! consume the current buffer and install the (possibly relocated) result. A
//! write that fails leaves the value as it was.

use crate::error::{check, owned, owned_kind_or_panic, Error, ErrorCode, Result};
use crate::kinds::{Kind, Vector};
use crate::raw::{self, Raw};
use crate::runtime::assert_on_runtime_thread;
use crate::types::Elem;
use crate::value::Value;
use crate::{Guid, Str};
use core::ffi::c_void;
use core::ops::{Bound, Range, RangeBounds};
use rayforce_sys as sys;

pub(crate) mod sealed {
    use crate::types::Elem;

    pub trait Sealed {
        /// The element type of a vector of these.
        const ELEM: Elem;
        /// The marker's name, for `Debug`.
        const MARKER: &'static str;
    }

    /// A Rust type laid out as a vector's cell, and the element marker of
    /// the vector whose cells it is.
    pub trait Native: Copy {
        type Elem: super::FixedElem<Cell = Self>;
    }
}

/// An element type of a vector, `E` in [`Vector<E>`]: the markers [`B8`],
/// [`U8`], [`I16`], [`I32`], [`I64`], [`F32`], [`F64`], [`Date`], [`Time`],
/// [`Timestamp`], [`Timespan`], [`Guid`], [`Sym`] and [`Str`], named after
/// the core's types. Sealed.
pub trait VecElem: sealed::Sealed {}

/// A fixed-width element type: every [`VecElem`] but [`Sym`] and [`Str`].
/// Its vector's storage is a slice of [`Cell`](FixedElem::Cell)s.
pub trait FixedElem: VecElem {
    /// The Rust type of one cell of the vector's storage: `i64` for [`I64`],
    /// `i32` days for [`Date`], `u8` for [`B8`], `[u8; 16]` for [`Guid`].
    type Cell: Copy;
}

/// Element markers, one per core type. Zero-sized, with a private field, so
/// only the crate makes one; they appear in type position alone.
macro_rules! elem_marker {
    ($($name:ident: $what:literal),+ $(,)?) => {$(
        #[doc = concat!("The element marker of ", $what, ": `Value<Vector<", stringify!($name), ">>`.")]
        #[derive(Debug)]
        pub struct $name(());
    )+};
}
elem_marker!(
    B8: "a boolean vector, one byte per element",
    U8: "a byte vector",
    I16: "an i16 vector",
    I32: "an i32 vector",
    I64: "an i64 vector",
    F32: "an f32 vector",
    F64: "an f64 vector",
    Date: "a date vector, `i32` days since 2000-01-01",
    Time: "a time vector, `i32` milliseconds since midnight",
    Timestamp: "a timestamp vector, `i64` nanoseconds since 2000-01-01",
    Timespan: "a timespan vector, signed `i64` nanoseconds",
    Sym: "a symbol vector",
);

macro_rules! fixed_elem {
    ($($marker:ty: $cell:ty = $elem:expr),+ $(,)?) => {$(
        impl sealed::Sealed for $marker {
            const ELEM: Elem = $elem;
            const MARKER: &'static str = stringify!($marker);
        }
        impl VecElem for $marker {}
        impl FixedElem for $marker {
            type Cell = $cell;
        }
    )+};
}
fixed_elem!(
    B8: u8 = Elem::B8,
    U8: u8 = Elem::U8,
    I16: i16 = Elem::I16,
    I32: i32 = Elem::I32,
    I64: i64 = Elem::I64,
    F32: f32 = Elem::F32,
    F64: f64 = Elem::F64,
    Date: i32 = Elem::Date,
    Time: i32 = Elem::Time,
    Timestamp: i64 = Elem::Timestamp,
    Timespan: i64 = Elem::Timespan,
    Guid: [u8; 16] = Elem::Guid,
);

impl sealed::Sealed for Sym {
    const ELEM: Elem = Elem::Sym;
    const MARKER: &'static str = "Sym";
}
impl VecElem for Sym {}
impl sealed::Sealed for Str {
    const ELEM: Elem = Elem::Str;
    const MARKER: &'static str = "Str";
}
impl VecElem for Str {}

macro_rules! native {
    ($($cell:ty => $marker:ty),+ $(,)?) => {$(
        impl sealed::Native for $cell {
            type Elem = $marker;
        }
    )+};
}
native!(u8 => U8, i16 => I16, i32 => I32, i64 => I64, f32 => F32, f64 => F64, [u8; 16] => Guid);

/// Cell `idx` of a vector payload whose cells are `T`.
///
/// # Safety
/// `base` is the payload of a live vector whose cells are `T`, and `idx` is
/// below its length. The core aligns a payload to its cell width: it starts
/// 32 bytes into a block or file mapping that is at least 32-aligned (heap,
/// direct and arena blocks, mapped columns), and a slice starts its parent's
/// payload plus a whole number of cells.
unsafe fn cell<T: Copy>(base: *const u8, idx: usize) -> T {
    // SAFETY: `idx` is below the length, so the cell is inside the payload.
    let p = unsafe { base.cast::<T>().add(idx) };
    // SAFETY: an initialised, aligned cell of a live payload, and the callers'
    // `T` (integers, floats, byte arrays) takes any bit pattern.
    unsafe { p.read() }
}

impl Value {
    // ---- construction ----

    /// Build a vector from a slice of fixed-width elements: a single `memcpy`,
    /// followed by one pass over the payload that raises `HAS_NULLS` if it
    /// already holds the type's sentinel — see [`Value::is_null_at`].
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the vector.
    #[expect(
        clippy::panic,
        reason = "a constructor has no Result: failing to allocate panics, as Vec's do"
    )]
    pub fn vec<T: sealed::Native>(data: &[T]) -> Value<Vector<T::Elem>> {
        Self::try_vec(data).unwrap_or_else(|e| panic!("rayforce: failed to build vector: {e}"))
    }

    /// [`Value::vec`], `Err` with [`ErrorCode::Oom`] where that panics: for a
    /// conversion, which answers a `Result`.
    pub(crate) fn try_vec<T: sealed::Native>(data: &[T]) -> Result<Value<Vector<T::Elem>>> {
        assert_on_runtime_thread("Value::vec");
        // SAFETY: on the runtime's thread (asserted above). The core copies
        // `data.len()` cells of `T::Elem`'s width out of `data`, and each
        // sealed `Native` cell is that width (`ray_type_sizes`).
        let p = unsafe {
            sys::ray_vec_from_raw(
                <T::Elem as sealed::Sealed>::ELEM.code(),
                data.as_ptr().cast::<c_void>(),
                raw::to_i64(data.len()),
            )
        };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let v = unsafe { owned(p) }?;
        // SAFETY: not an error, so the vector of `T::Elem`s the core made.
        Ok(unsafe { v.into_kind() })
    }

    /// Build a GUID vector (`RAY_GUID`) from 16-byte cells: one `memcpy` of
    /// the whole slice, as [`Value::vec`] does — `Value::vec(data)` is the same
    /// call. An all-zero cell is the GUID null and raises `HAS_NULLS` at
    /// construction, so `is_null_at` reports it.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn guid_vec(data: &[[u8; 16]]) -> Value<Vector<Guid>> {
        Self::vec(data)
    }

    /// Build a boolean vector (`RAY_BOOL`) from a slice of `bool`.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn bool_vec(data: &[bool]) -> Value<Vector<B8>> {
        assert_on_runtime_thread("Value::bool_vec");
        // bool is a 1-byte 0/1 value — reinterpret as the byte buffer.
        // SAFETY: on the runtime's thread (asserted above). The core copies
        // `data.len()` one-byte cells out of `data`, and a `bool` is one byte
        // holding 0 or 1, as a `RAY_BOOL` cell does.
        let p = unsafe {
            sys::ray_vec_from_raw(
                raw::type_id(sys::RAY_BOOL),
                data.as_ptr().cast::<c_void>(),
                raw::to_i64(data.len()),
            )
        };
        // SAFETY: the constructor's owned answer, just made on this thread, a
        // vector of `B8`s.
        unsafe { owned_kind_or_panic(p, "build bool vector") }
    }

    /// Build a symbol vector, interning each string.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn sym_vec<S: AsRef<str>>(items: &[S]) -> Value<Vector<Sym>> {
        assert_on_runtime_thread("Value::sym_vec");
        // SAFETY: on the runtime's thread (asserted above); answers an owned
        // symbol vector of 8-byte cells, or an owned error.
        let p =
            unsafe { sys::ray_sym_vec_new(raw::flag(sys::RAY_SYM_W64), raw::to_i64(items.len())) };
        // SAFETY: the constructor's owned answer, just made on this thread, a
        // vector of `Sym`s.
        let mut v: Value<Vector<Sym>> = unsafe { owned_kind_or_panic(p, "build symbol vector") };
        for it in items {
            let s = it.as_ref();
            // SAFETY: the core reads the `s.len()` bytes at `s` during the call.
            let id = unsafe { sys::ray_sym_intern(s.as_ptr().cast(), s.len()) };
            // SAFETY: `v` is live and its reference is the one a growing write
            // takes; `id` is an `i64`, the width of a W64 cell, copied in.
            let r = unsafe { sys::ray_vec_append(v.as_ptr(), (&raw const id).cast::<c_void>()) };
            // SAFETY: `r` is what the growing write answered for `v.as_ptr()`.
            unsafe { v.grow_or_panic(r, "Value::sym_vec") };
        }
        v
    }

    /// Build a string vector (`RAY_STR`).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn str_vec<S: AsRef<str>>(items: &[S]) -> Value<Vector<Str>> {
        assert_on_runtime_thread("Value::str_vec");
        // SAFETY: on the runtime's thread (asserted above); answers an owned,
        // empty string vector or an owned error.
        let p = unsafe { sys::ray_vec_new(raw::type_id(sys::RAY_STR), raw::to_i64(items.len())) };
        // SAFETY: the constructor's owned answer, just made on this thread, a
        // vector of `Str`s.
        let mut v: Value<Vector<Str>> = unsafe { owned_kind_or_panic(p, "build string vector") };
        for it in items {
            let s = it.as_ref();
            // SAFETY: `v` is a live string vector whose reference is the one a
            // growing write takes; the core copies the `s.len()` bytes at `s`.
            let r = unsafe { sys::ray_str_vec_append(v.as_ptr(), s.as_ptr().cast(), s.len()) };
            // SAFETY: `r` is what the growing write answered for `v.as_ptr()`.
            unsafe { v.grow_or_panic(r, "Value::str_vec") };
        }
        v
    }
}

impl<E: VecElem> Value<Vector<E>> {
    /// An empty vector of `E`s with room for `capacity` of them.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the room, as `Vec::with_capacity`
    /// panics.
    pub fn with_capacity(capacity: usize) -> Self {
        assert_on_runtime_thread("Value::with_capacity");
        // SAFETY: on the runtime's thread (asserted above); the core takes
        // any vector type and a capacity it checks, and answers an owned
        // vector or owned error.
        let p = unsafe { sys::ray_vec_new(E::ELEM.code(), crate::raw::capacity_i64(capacity)) };
        // SAFETY: the constructor's owned answer, just made on this thread, a
        // vector of `E`s.
        unsafe { owned_kind_or_panic(p, "allocate vector") }
    }

    /// An empty vector of `E`s, as `with_capacity(0)`, but `Err` with
    /// [`ErrorCode::Oom`] where that panics: for a conversion, which answers a
    /// `Result`.
    pub(crate) fn try_empty() -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        // SAFETY: on the runtime's thread (asserted above); the core takes
        // any vector type and capacity 0, and answers an owned vector or
        // owned error, never NULL.
        let p = unsafe { sys::ray_vec_new(E::ELEM.code(), 0) };
        // SAFETY: the core's owned answer, just made on this thread.
        let v = unsafe { owned(p) }?;
        // SAFETY: not an error, so the vector of `E`s the core made.
        Ok(unsafe { v.into_kind() })
    }

    /// Element count.
    pub fn len(&self) -> usize {
        self.count()
    }

    /// True if the vector has no elements.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True if element `idx` is null.
    ///
    /// Nulls are in-band. For the sentinel-encoded types (`i16`/`i32`/`i64`,
    /// `f32`/`f64`, date/time/timestamp/timespan, GUID) the core first consults the
    /// vector's `HAS_NULLS` attribute — raised by [`Value::vec`] when the raw
    /// payload already holds a sentinel, and by `set_null` — and only
    /// then compares the element against its sentinel (`i64::MIN`, `NaN`, the
    /// all-zero GUID, ...). Symbol and string vectors skip the gate: the empty
    /// symbol and the empty string *are* their nulls. `bool`/`u8` vectors are
    /// never null.
    ///
    /// Because of the gate, a numeric sentinel written later through
    /// `set` or `push` is not reported here; the boxed atom
    /// still answers [`Value::is_null`], which is why
    /// `to_vec::<Option<T>>()` maps it to `None` either way. Use `set_null` to
    /// null an element.
    pub fn is_null_at(&self, idx: usize) -> bool {
        if idx >= self.len() {
            return false;
        }
        // SAFETY: `self` is a live vector, which the core borrows; `idx` is
        // below its length (checked above).
        unsafe { sys::ray_vec_is_null(self.as_ptr(), raw::to_i64(idx)) }
    }

    /// Box element `idx` as a [`Value`]. Bounds-checked.
    ///
    /// Null elements of the sentinel-encoded types (integers, floats,
    /// temporals, GUID) come back as the untyped null singleton
    /// ([`Value::is_null`]). Symbol and string vectors carry their null
    /// in-band, so an empty element comes back as the empty atom:
    /// [`Value::is_null`] is true for it and an `Option<String>` read
    /// yields `None`, while a plain `String` read still succeeds.
    pub fn get(&self, idx: usize) -> Result<Value> {
        self.as_any().element(idx)
    }

    /// Collect all elements, reading each with `T::try_from(&element)`:
    /// `Vec<i64>`, or `Vec<Option<i64>>` to read nulls as `None`.
    pub fn to_vec<T>(&self) -> Result<Vec<T>>
    where
        T: for<'a> TryFrom<&'a Value, Error = Error>,
    {
        let n = self.len();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(T::try_from(&self.get(i)?)?);
        }
        Ok(out)
    }

    /// Iterate over boxed elements.
    pub fn iter(&self) -> VecIter<'_> {
        VecIter::new(self.as_any(), self.len())
    }

    /// Mark element `idx` as null: writes the type's sentinel into the payload
    /// (`i64::MIN`, `NaN`, symbol id 0, the empty string, the all-zero GUID)
    /// and raises `HAS_NULLS` so `is_null_at` reports it. Rejected with `type`
    /// for `bool`/`u8` vectors and for slices, and with `range` for an index
    /// past the end.
    ///
    /// `is_null = false` is a no-op in the core — it cannot know the prior real
    /// value — so the sentinel stays and the element remains null until the
    /// caller overwrites it with `set`.
    ///
    /// A vector this value shares (a clone, a global from `get_global`) is
    /// copied first, so the write reaches this value alone. A call refused for
    /// a slice or an index past the end copies nothing; a
    /// `bool`/`u8` vector is copied before the core refuses it.
    pub fn set_null(&mut self, idx: usize, is_null: bool) -> Result<()> {
        let op = || format!("set_null({idx})");
        // The core's refusals up to its range check, in its order, so these
        // calls copy nothing; bool/u8 stay the core's.
        // SAFETY: `self` is live on the runtime's thread (a `Value`'s invariant).
        let attrs = unsafe { raw::attrs(self.as_ptr()) };
        let refused = if attrs & raw::flag(sys::RAY_ATTR_SLICE) != 0 {
            sys::ray_err_t_RAY_ERR_TYPE
        } else if idx >= self.len() {
            sys::ray_err_t_RAY_ERR_RANGE
        } else {
            sys::ray_err_t_RAY_OK
        };
        Error::check_code(refused, op)?;
        // The core's setter writes in place and leaves the copy to us.
        // SAFETY: `self` is live and holds the reference `ray_cow` releases
        // when it copies; it answers `self`, a copy, NULL or an error.
        let r = unsafe { sys::ray_cow(self.as_ptr()) };
        // SAFETY: `r` is what `ray_cow` answered for `self.as_ptr()`.
        unsafe { self.install_mutation(r, "set_null") }?;
        // SAFETY: after `ray_cow`, `self` holds the vector's only reference,
        // which the in-place setter asks for; it is a vector, not a slice,
        // and `idx` is in range (all checked above).
        let e = unsafe { sys::ray_vec_set_null_checked(self.as_ptr(), raw::to_i64(idx), is_null) };
        Error::check_code(e, op)
    }

    /// A zero-copy view of the elements in `range`, as `&v[range]` is for a
    /// slice: `v.slice(1..3)`, `v.slice(2..)`, `v.slice(..)`.
    ///
    /// # Errors
    /// [`ErrorCode::Range`] when the range ends past the vector's length or
    /// starts after its end, where a slice panics. The range is not clamped.
    pub fn slice(&self, range: impl RangeBounds<usize>) -> Result<Self> {
        let Range { start, end } = checked_range(range, self.len())?;
        // SAFETY: `self` is live, and the core borrows it; it checks the range
        // and answers an owned view (retaining the vector) or an owned error.
        let r = unsafe {
            sys::ray_vec_slice(self.as_ptr(), raw::to_i64(start), raw::to_i64(end - start))
        };
        // SAFETY: `ray_vec_slice`'s answer, owned and not yet used, on this thread
        // (`self` is a `Value`): what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// Concatenate two vectors of `E`s into a new one.
    pub fn concat(&self, other: &Self) -> Result<Self> {
        // SAFETY: both are live, and the core borrows both; it answers an owned
        // new vector or an owned error.
        let r = unsafe { sys::ray_vec_concat(self.as_ptr(), other.as_ptr()) };
        // SAFETY: `ray_vec_concat`'s answer, owned and not yet used, on this thread
        // (`self` is a `Value`): what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }
}

/// `range` as start and end positions in a sequence of `len`, or a range
/// error where indexing a slice of `len` with it would panic.
fn checked_range(range: impl RangeBounds<usize>, len: usize) -> Result<Range<usize>> {
    let past_max = || Error::msg(ErrorCode::Range, "slice: range bound overflows usize");
    let start = match range.start_bound() {
        Bound::Included(&s) => s,
        Bound::Excluded(&s) => s.checked_add(1).ok_or_else(past_max)?,
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(&e) => e.checked_add(1).ok_or_else(past_max)?,
        Bound::Excluded(&e) => e,
        Bound::Unbounded => len,
    };
    if start > end {
        return Err(Error::msg(
            ErrorCode::Range,
            format!("slice: range starts at {start} but ends at {end}"),
        ));
    }
    if end > len {
        return Err(Error::msg(
            ErrorCode::Range,
            format!("slice: range ends at {end}, past the vector's length {len}"),
        ));
    }
    Ok(start..end)
}

impl<E: FixedElem> Value<Vector<E>> {
    /// Zero-copy view of the vector's storage as its cells: `&[i64]` for a
    /// `Value<Vector<I64>>`, `&[i32]` days for a `Value<Vector<Date>>`, `&[u8]`
    /// for a `Value<Vector<B8>>`. The slice borrows `self`, so it cannot
    /// outlive the vector. A null reads as its sentinel (`i64::MIN`, `NaN`,
    /// sixteen zero bytes).
    pub fn as_slice(&self) -> &[E::Cell] {
        let n = self.len();
        if n == 0 {
            return &[];
        }
        // SAFETY: `self` is a live vector, which `raw::data` reads.
        let ptr = unsafe { raw::data(self.as_ptr()) }
            .cast_const()
            .cast::<E::Cell>();
        // SAFETY: the payload holds `n` initialised cells of `E`, which
        // `E::Cell` is laid out as (`ray_type_sizes`), aligned to that width by
        // the allocator, and every bit pattern is a valid `E::Cell`. The slice
        // borrows `self`, which keeps the vector alive, and every write through
        // this crate takes `&mut self` or copies a shared vector first, so
        // nothing changes it meanwhile.
        unsafe { std::slice::from_raw_parts(ptr, n) }
    }

    /// Overwrite element `idx` with `elem`.
    pub fn set(&mut self, idx: usize, elem: E::Cell) -> Result<()> {
        // Bounds-check here, so the error names the index and the length.
        let n = self.len();
        if idx >= n {
            return Err(Error::msg(
                ErrorCode::Range,
                format!("set: index {idx} out of range for length {n}"),
            ));
        }
        // SAFETY: `self` is a live vector of `E::Cell` cells whose reference is
        // the one a growing write takes; the core copies one cell of
        // `size_of::<E::Cell>()` bytes from `elem`, and `idx` is in range.
        let r = unsafe {
            sys::ray_vec_set(
                self.as_ptr(),
                raw::to_i64(idx),
                (&raw const elem).cast::<c_void>(),
            )
        };
        // SAFETY: `r` is what the growing write answered for `self.as_ptr()`.
        unsafe { self.install_mutation(r, "set") }
    }

    /// Append `elem`.
    pub fn push(&mut self, elem: E::Cell) -> Result<()> {
        // SAFETY: `self` is a live vector of `E::Cell` cells whose reference is
        // the one a growing write takes; the core copies
        // `size_of::<E::Cell>()` bytes from `elem`.
        let r = unsafe { sys::ray_vec_append(self.as_ptr(), (&raw const elem).cast::<c_void>()) };
        // SAFETY: `r` is what the growing write answered for `self.as_ptr()`.
        unsafe { self.install_mutation(r, "push") }
    }
}

impl Value {
    /// Box element `idx` of a vector or a list as a [`Value`]. Bounds-checked.
    pub(crate) fn element(&self, idx: usize) -> Result<Self> {
        if !self.is_vec() && self.type_code() != raw::type_id(sys::RAY_LIST) {
            return Err(Error::mismatch("vector or LIST", self.ty()));
        }
        let n = self.count();
        if idx >= n {
            return Err(Error::msg(
                ErrorCode::Range,
                format!("index {idx} out of range for length {n}"),
            ));
        }
        // Heterogeneous list: elements are boxed values (borrowed from the list).
        if self.type_code() == raw::type_id(sys::RAY_LIST) {
            // SAFETY: `self` is a live list, which the core borrows; `idx` is
            // below its length (checked above), so the answer is not NULL.
            let e = unsafe { sys::ray_list_get(self.as_ptr(), raw::to_i64(idx)) };
            // SAFETY: `e` is the list's own reference to a live item, valid
            // while `self` holds it; the new `Value` takes one of its own, on
            // the runtime's thread (`self` is a `Value`).
            return Ok(unsafe { Self::from_borrowed(e) });
        }
        let t = u32::from(self.abs_type().unsigned_abs());
        // SYM/STR carry their null in-band (the empty symbol / empty string
        // *is* the null): box it, so callers get an atom `is_null`
        // recognises. Every other nullable type has a sentinel that would
        // otherwise box as an ordinary value, so those collapse to the
        // untyped null singleton.
        // SAFETY: `self` is a live vector, which the core borrows; `idx` is
        // below its length (checked above).
        let null = unsafe { sys::ray_vec_is_null(self.as_ptr(), raw::to_i64(idx)) };
        if !matches!(t, sys::RAY_SYM | sys::RAY_STR) && null {
            return Ok(Self::null());
        }
        // SAFETY: `self` is a live vector (checked above), which `raw::data` reads.
        let base = unsafe { raw::data(self.as_ptr()) }.cast_const();
        // Each fixed-width arm reads cell `idx` of a payload whose cells are
        // the type its tag names (`ray_type_sizes`); `idx` is below the length.
        let v = match t {
            // SAFETY: a bool vector's cells are one byte each.
            sys::RAY_BOOL => Self::bool(unsafe { cell::<u8>(base, idx) } != 0),
            // SAFETY: a u8 vector's cells are one byte each.
            sys::RAY_U8 => Self::u8(unsafe { cell(base, idx) }),
            // SAFETY: an i16 vector's cells are i16.
            sys::RAY_I16 => Self::i16(unsafe { cell(base, idx) }),
            // SAFETY: an i32 vector's cells are i32.
            sys::RAY_I32 => Self::i32(unsafe { cell(base, idx) }),
            // SAFETY: an i64 vector's cells are i64.
            sys::RAY_I64 => Self::i64(unsafe { cell(base, idx) }),
            // SAFETY: an f32 vector's cells are f32.
            sys::RAY_F32 => Self::f32(unsafe { cell(base, idx) }),
            // SAFETY: an f64 vector's cells are f64.
            sys::RAY_F64 => Self::f64(unsafe { cell(base, idx) }),
            // SAFETY: a date vector's cells are i32 days.
            sys::RAY_DATE => Self::date_days(unsafe { cell(base, idx) }),
            // SAFETY: a time vector's cells are i32 milliseconds.
            sys::RAY_TIME => Self::time_millis(unsafe { cell(base, idx) }),
            // SAFETY: a timestamp vector's cells are i64 nanoseconds.
            sys::RAY_TIMESTAMP => Self::timestamp_nanos(unsafe { cell(base, idx) }),
            // SAFETY: a timespan vector's cells are i64 nanoseconds.
            sys::RAY_TIMESPAN => Self::timespan_nanos(unsafe { cell(base, idx) }),
            // SAFETY: a GUID vector's cells are 16 bytes.
            sys::RAY_GUID => Self::guid(&unsafe { cell::<[u8; 16]>(base, idx) }),
            // SAFETY: `self` is a symbol vector and `idx` is below its length.
            sys::RAY_SYM => unsafe { self.sym_at(idx) }?,
            sys::RAY_STR => {
                let mut len: usize = 0;
                // SAFETY: `self` is a live string vector, which the core
                // borrows; `len` is a live place for it to write.
                let p =
                    unsafe { sys::ray_str_vec_get(self.as_ptr(), raw::to_i64(idx), &raw mut len) }
                        .cast::<u8>();
                if p.is_null() {
                    Self::string("")
                } else {
                    // SAFETY: `p` points at the `len` bytes of string `idx`,
                    // valid until `self` is written or released, and the copy
                    // is made before either.
                    Self::string_bytes(unsafe { std::slice::from_raw_parts(p, len) })
                }
            }
            other => {
                return Err(Error::msg(
                    ErrorCode::Type,
                    format!("get: unsupported vector element type {other}"),
                ))
            }
        };
        Ok(v)
    }

    /// Box symbol element `idx`.
    ///
    /// # Safety
    /// `self` is a `RAY_SYM` vector and `idx` is below its length.
    unsafe fn sym_at(&self, idx: usize) -> Result<Self> {
        // A cell is a *position* in the vector's symbol domain, not a
        // runtime intern id. For the runtime domain positions pass
        // through; for FILE domains (loaded splayed columns) the LUT
        // maps position -> runtime id.
        // SAFETY: `self` is a live symbol vector, which the core borrows, and
        // `idx` is below its length (this function's contract).
        let pos = unsafe { sys::ray_vec_get_sym_id(self.as_ptr(), raw::to_i64(idx)) };
        // SAFETY: `self` is a live `RAY_SYM` vector, what `raw::sym_domain` reads.
        let dom = unsafe { raw::sym_domain(self.as_ptr()) };
        // SAFETY: takes no argument; answers the runtime's immortal domain.
        let runtime = unsafe { sys::ray_sym_runtime_domain() };
        let id = if dom == runtime {
            pos
        } else {
            // SAFETY: `dom` is the vector's domain, held by it while `self` lives.
            let lut = unsafe { sys::ray_sym_domain_runtime_lut(dom) };
            // For a FILE domain NULL is a failed build: out of memory, or a
            // vocabulary entry it could not read or intern (domain.h, and
            // `ray_sym_domain_runtime_lut` in src/table/domain.c). The core
            // answers `oom` for it (`dict_sym_keys_to_runtime`, src/table/dict.c).
            if lut.is_null() {
                Error::check_code(sys::ray_err_t_RAY_ERR_OOM, || {
                    "the symbol domain's id table could not be built".to_owned()
                })?;
            }
            // The LUT holds one id per position in the domain. The
            // loader refuses a column with a position outside it;
            // should one get through, it is corrupt, as the core
            // says for the same check, not a read past the LUT.
            // SAFETY: `dom` is the vector's domain, held by it while `self` lives.
            if pos < 0 || pos >= unsafe { sys::ray_sym_domain_count(dom) } {
                Error::check_code(sys::ray_err_t_RAY_ERR_CORRUPT, || {
                    format!("symbol position {pos} is outside its domain")
                })?;
            }
            // SAFETY: the LUT holds `ray_sym_domain_count(dom)` ids
            // (`src/table/domain.h`), and `pos` is in `0..count` (checked
            // above). Nothing appends to the domain between the two calls,
            // so the count is the LUT's.
            let slot = unsafe { lut.add(raw::to_usize(pos)) };
            // SAFETY: an initialised id, held by the domain while `self` lives.
            unsafe { *slot }
        };
        // SAFETY: takes an id and answers an owned atom or owned error.
        let atom = unsafe { sys::ray_sym(id) };
        // SAFETY: `ray_sym`'s answer, owned and not yet used, on this thread
        // (`self` is a `Value`): what `owned` takes.
        unsafe { owned(atom) }
    }
}

impl<K: Kind> Value<K> {
    /// Element count of a vector or a list: its `len` arm.
    pub(crate) fn count(&self) -> usize {
        raw::to_usize(self.len_raw())
    }

    /// Install the answer of a growing write on `self`, or answer its error as
    /// the core classed it. A NULL answer, `ray_cow`'s failed copy, is `oom`.
    /// On an error `self` keeps its value.
    ///
    /// # Safety
    /// `result` must be what a growing write (`ray_vec_append`, `ray_vec_set`,
    /// `ray_list_append` and the like) or `ray_cow` answered for
    /// `self.as_ptr()`.
    pub(crate) unsafe fn try_install(&mut self, result: Raw) -> Result<()> {
        // A growing write or a copy that fails leaves its input untouched and
        // still the caller's (core #1862), so `self` keeps its value and its
        // reference. Only an error object is ours to free, and `check` frees it.
        if result.is_null() {
            Error::check_code(sys::ray_err_t_RAY_ERR_OOM, String::new)?;
        }
        // SAFETY: `result` is the owned answer of a growing write or `ray_cow`
        // (this function's contract), NULL excluded above.
        let result = unsafe { check(result) }?;
        // SAFETY: on success a growing write or `ray_cow` took `self`'s old
        // reference, and `result` is the owned vector that replaces it.
        unsafe { self.replace_ptr_consumed(result) };
        Ok(())
    }

    /// [`Value::try_install`], naming `op` in the error's message.
    ///
    /// # Safety
    /// As for [`Value::try_install`].
    pub(crate) unsafe fn install_mutation(&mut self, result: Raw, op: &str) -> Result<()> {
        // SAFETY: `result` is what `try_install` asks for (this function's contract).
        unsafe { self.try_install(result) }.map_err(|e| e.context(op))
    }

    /// [`Value::try_install`] for a builder, which panics on an error.
    /// `self` still holds what it had built, so the unwind releases it.
    ///
    /// # Safety
    /// As for [`Value::try_install`].
    #[expect(
        clippy::panic,
        reason = "a builder has no Result to return; a failed growing write is an allocation failure and panics"
    )]
    pub(crate) unsafe fn grow_or_panic(&mut self, result: Raw, op: &str) {
        // SAFETY: `result` is what `try_install` asks for (this function's contract).
        if let Err(e) = unsafe { self.try_install(result) } {
            panic!("rayforce: {op}: {e}");
        }
    }
}

/// Iterator over a vector's or a list's boxed elements.
#[derive(Debug)]
pub struct VecIter<'a> {
    value: &'a Value,
    idx: usize,
    len: usize,
}

impl<'a> VecIter<'a> {
    /// The `len` elements of the vector or list `value`.
    pub(crate) fn new(value: &'a Value, len: usize) -> Self {
        VecIter { value, idx: 0, len }
    }
}

impl Iterator for VecIter<'_> {
    type Item = Result<Value>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.len {
            return None;
        }
        let r = self.value.element(self.idx);
        self.idx += 1;
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::Runtime;

    // Every growing write that answers its caller an error goes through
    // install_mutation, the q decoder's str_vector among them. This drives it
    // with `range`, which str_vector's append answers only once a string or
    // its pool passes u32::MAX bytes; tests/failed_write.rs drives `type`
    // through a push on an atom.
    #[test]
    fn a_failed_install_keeps_the_core_error_and_the_value() {
        Runtime::scope(|_rt| {
            let mut out = Value::str_vec(&["kept"]);
            // SAFETY: a NUL-terminated code and no format; answers an owned error.
            let r = unsafe { sys::ray_error(c"range".as_ptr(), std::ptr::null()) };
            // SAFETY: an owned error is one of the answers a growing write
            // gives, and `install_mutation` frees it.
            let err = unsafe { out.install_mutation(r, "str_vector") }.unwrap_err();
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
            assert_eq!(err.to_string(), "range: str_vector");
            assert_eq!(out.len(), 1, "the failed append changed the value");
            assert_eq!(out.get(0)?.as_string()?, "kept");
            Ok(())
        })
        .unwrap();
    }

    // ray_cow answers NULL when its copy fails to allocate.
    #[test]
    fn a_null_answer_is_oom_and_keeps_the_value() {
        Runtime::scope(|_rt| {
            let mut v = Value::vec(&[1i64, 2, 3]);
            let held = v.as_ptr();
            // SAFETY: NULL is `ray_cow`'s answer for a failed copy.
            let r = unsafe { v.try_install(std::ptr::null_mut()) };
            let kept = v.as_ptr() == held;
            if !kept {
                // Put the reference back before anything reads or drops `v`.
                // SAFETY: `held` is the live vector whose reference `v` owned.
                unsafe { v.replace_ptr_consumed(held) };
            }
            let err = r.expect_err("try_install(NULL) answered Ok");
            assert!(kept, "try_install(NULL) replaced the value");
            assert_eq!(err.code(), ErrorCode::Oom, "{err}");
            assert_eq!(err.to_string(), "oom");
            assert_eq!(v.as_slice(), &[1, 2, 3]);
            Ok(())
        })
        .unwrap();
    }
}
