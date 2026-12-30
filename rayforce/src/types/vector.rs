//! Typed homogeneous vectors: `Value<Vector<E>>`.
//!
//! The performance-critical path: [`Value::with_slice`] lends a fixed-width
//! vector's storage to a closure as a zero-copy slice of its elements, the
//! core's own values ([`I64`], [`F64`], ...), and `From<&[E]>` builds one from
//! a slice in a single `memcpy` (`ray_vec_from_raw`); both avoid the
//! element-by-element FFI loop the Python bindings pay.
//!
//! Mutators (`set`/`push`) follow the core's copy-on-write move semantics: they
//! consume the current buffer and install the (possibly relocated) result. A
//! write that fails leaves the value as it was.

use crate::error::{check, owned, owned_kind_or_panic, Error, ErrorCode, Result};
use crate::raw::{self, Raw};
use crate::runtime::assert_on_runtime_thread;
use crate::text::{StrText, SymText};
pub use crate::types::elem::{
    Date, Guid, Time, Timespan, Timestamp, B8, F32, F64, I16, I32, I64, U8,
};
use crate::types::Elem;
use crate::types::{Kind, Vector};
use crate::value::{Value, WithCapacity};
use core::ffi::c_void;
use core::ops::{Bound, Range, RangeBounds};
use rayforce_sys as sys;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::mem::MaybeUninit;

pub(crate) mod sealed {
    use crate::raw::Raw;
    use crate::types::Elem;

    pub trait Sealed {
        /// The element type of a vector of these.
        const ELEM: Elem;
        /// The marker's name, for `Debug`.
        const MARKER: &'static str;

        /// Store this type's null in element `idx` of `v`: `v` itself, written
        /// in place, or the answer of the core's growing write. `None`, `v`
        /// untouched, where a vector holds no null (`B8` and `U8`).
        ///
        /// # Safety
        /// `v` is a live vector of this type whose reference the write may
        /// take, `idx` is below its length, on the runtime's thread.
        unsafe fn write_null(v: Raw, idx: usize) -> Option<Raw>;
    }

    /// A fixed-width element: its atom and its null.
    pub trait Fixed: Copy {
        /// Whether this is the core's null; never for `B8` and `U8`.
        fn is_null(self) -> bool;

        /// A new atom holding `self`, the constructor's owned answer (an
        /// atom or an owned error, never NULL).
        ///
        /// # Safety
        /// On the runtime's thread.
        unsafe fn atom(self) -> Raw;

        /// The value an atom of this type holds.
        ///
        /// # Safety
        /// `v` is a live atom of this type, on the runtime's thread.
        unsafe fn read(v: Raw) -> Self;
    }
}

/// An element type of a vector, `E` in [`Vector<E>`]: [`B8`], [`U8`],
/// [`I16`], [`I32`], [`I64`], [`F32`], [`F64`], [`Date`], [`Time`],
/// [`Timestamp`], [`Timespan`], [`Guid`], and the text markers [`Sym`] and
/// [`Str`], named after the core's types. Sealed.
pub trait VecElem: sealed::Sealed {}

/// A fixed-width element type: every [`VecElem`] but [`Sym`] and [`Str`].
/// Each is the core's value, null included, so a vector's storage is a slice
/// of them. Sealed.
///
/// No element hands out its stored bits as a native number: `get()` answers
/// an `Option`, so the core's null never reaches Rust as one.
///
/// ```compile_fail
/// let n: i64 = rayforce::types::I64::NULL.get();
/// ```
/// ```compile_fail
/// let n: i64 = rayforce::types::I64::NULL.0;
/// ```
/// Control:
/// ```
/// let n: Option<i64> = rayforce::types::I64::NULL.get();
/// assert_eq!(n, None);
/// ```
///
/// A text vector has no slice: its elements are of varying width.
///
/// ```compile_fail
/// # rayforce::Runtime::scope(|_rt| {
/// # use rayforce::text::sym;
/// # use rayforce::types::{Sym, Vector};
/// # use rayforce::Value;
/// let s = Value::<Vector<Sym>>::try_from([sym("a")])?;
/// let n = s.with_slice(<[_]>::len);
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control:
/// ```
/// # use rayforce::types::{Vector, I64};
/// # use rayforce::Value;
/// # rayforce::Runtime::scope(|_rt| {
/// let v = Value::<Vector<I64>>::try_from([1i64, 2])?;
/// let n = v.with_slice(<[_]>::len);
/// # Ok(())
/// # }).unwrap();
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not convert into a value",
    label = "no conversion from `{Self}`",
    note = "`i64`, `f64` and `bool`, and a `Vec`, slice or array of them, convert directly",
    note = "any other width goes through the core's type: `I32::try_from(x)?`, `U8::from(x)`",
    note = "text is written `sym(\"A\")` or `string(\"A\")`"
)]
pub trait FixedElem: VecElem + sealed::Fixed {}

/// The sealed traits of a fixed-width element, with the constructor `$atom`
/// and the reader `$read` of its atom, and the null a vector of them stores,
/// if it stores one.
macro_rules! fixed_elem {
    ($($t:ident = $elem:ident, $null:expr, |$x:ident| $atom:expr, |$v:ident| $read:expr;)+) => {$(
        impl sealed::Sealed for $t {
            const ELEM: Elem = Elem::$elem;
            const MARKER: &'static str = stringify!($t);
            unsafe fn write_null(v: Raw, idx: usize) -> Option<Raw> {
                let null: Option<Self> = $null;
                // SAFETY: a vector of these cells to write to and an index in
                // range (this function's contract), and a cell of their width.
                null.map(|null| unsafe { write_cell(v, idx, &null) })
            }
        }
        impl VecElem for $t {}
        impl FixedElem for $t {}
        impl sealed::Fixed for $t {
            fn is_null(self) -> bool {
                self.get().is_none()
            }
            unsafe fn atom(self) -> Raw {
                let $x = self.bits();
                // SAFETY: on the runtime's thread (this function's contract);
                // the constructor takes a plain value (a GUID's 16 bytes,
                // which it copies) and answers an owned atom or error.
                unsafe { $atom }
            }
            unsafe fn read($v: Raw) -> Self {
                // SAFETY: `v` is a live atom of this type (this function's
                // contract), whose value the arm reads.
                Self::from_bits(unsafe { $read })
            }
        }
    )+};
}
fixed_elem!(
    B8 = B8, None, |x| sys::ray_bool(x != 0), |v| u8::from(raw::as_b8(v));
    U8 = U8, None, |x| sys::ray_u8(x), |v| raw::as_u8(v);
    I16 = I16, Some(I16::NULL), |x| sys::ray_i16(x), |v| raw::as_i16(v);
    I32 = I32, Some(I32::NULL), |x| sys::ray_i32(x), |v| raw::as_i32(v);
    I64 = I64, Some(I64::NULL), |x| sys::ray_i64(x), |v| raw::as_i64(v);
    F32 = F32, Some(F32::NULL), |x| sys::ray_f32(x), |v| raw::as_f32(v);
    F64 = F64, Some(F64::NULL), |x| sys::ray_f64(x), |v| raw::as_f64(v);
    Date = Date, Some(Date::NULL), |x| sys::ray_date(i64::from(x)), |v| raw::as_i32(v);
    Time = Time, Some(Time::NULL), |x| sys::ray_time(i64::from(x)), |v| raw::as_i32(v);
    Timestamp = Timestamp, Some(Timestamp::NULL), |x| sys::ray_timestamp(x), |v| raw::as_i64(v);
    Timespan = Timespan, Some(Timespan::NULL), |x| sys::ray_timespan(x), |v| raw::as_i64(v);
    Guid = Guid, Some(Guid::NULL), |x| sys::ray_guid(x.as_ptr()), |v| raw::guid_bytes(v).unwrap_or([0; 16]);
);

/// The element marker of a symbol vector: `Value<Vector<Sym>>`. Zero-sized,
/// with a private field, so it appears in type position alone.
#[derive(Debug)]
pub struct Sym(());

/// The element marker of a string vector: `Value<Vector<Str>>`. Zero-sized,
/// with a private field, so it appears in type position alone.
#[derive(Debug)]
pub struct Str(());

impl Sym {
    /// The symbol null, the empty symbol: written into an atom or a vector,
    /// it stores a null the core counts, where `sym("")` is refused.
    pub const NULL: SymText<'static> = SymText::NULL;
}

impl Str {
    /// The string null, the empty string: written into an atom or a vector,
    /// it stores a null the core counts, where `string("")` is refused.
    pub const NULL: StrText<'static> = StrText::NULL;
}

impl sealed::Sealed for Sym {
    const ELEM: Elem = Elem::Sym;
    const MARKER: &'static str = "Sym";
    unsafe fn write_null(v: Raw, idx: usize) -> Option<Raw> {
        // The null is position 0 of every symbol domain, in a cell of 1, 2,
        // 4 or 8 bytes: zeros of the widest serve each.
        // SAFETY: a symbol vector and an index in range (this function's
        // contract), and a cell as wide as the widest it can have.
        Some(unsafe { write_cell(v, idx, &0i64) })
    }
}
impl VecElem for Sym {}
impl sealed::Sealed for Str {
    const ELEM: Elem = Elem::Str;
    const MARKER: &'static str = "Str";
    unsafe fn write_null(v: Raw, idx: usize) -> Option<Raw> {
        let idx = raw::to_i64(idx);
        // SAFETY: a live vector (this function's contract).
        if unsafe { raw::rc(v) } == 1 {
            // In place, which leaves the text pool alone. `ray_str_vec_set`
            // first copies one that other vectors share, as a query's result
            // shares its column's.
            // SAFETY: a live string vector with one reference, which the
            // setter asks for, and an index in range (this function's
            // contract).
            let written = unsafe { sys::ray_vec_set_null_checked(v, idx, true) };
            if written == sys::ray_err_t_RAY_OK {
                return Some(v);
            }
        }
        // Shared, or a slice, which the setter refuses.
        // SAFETY: a string vector whose reference the write may take (this
        // function's contract); the core reads none of the 0 bytes at the
        // literal.
        Some(unsafe { sys::ray_str_vec_set(v, idx, c"".as_ptr(), 0) })
    }
}
impl VecElem for Str {}

/// Overwrite cell `idx` of `v` with `cell`: the answer of the core's growing
/// write, which raises the vector's null flag for a null and drops an index
/// it carries.
///
/// # Safety
/// `v` is a live fixed-width or symbol vector whose reference the write may
/// take, `idx` is below its length, and `cell` is at least as wide as a cell
/// of `v` and starts with its bits; on the runtime's thread.
unsafe fn write_cell<T>(v: Raw, idx: usize, cell: &T) -> Raw {
    // SAFETY: this function's contract; the core copies one cell out of
    // `cell`, which it does not keep.
    unsafe { sys::ray_vec_set(v, raw::to_i64(idx), std::ptr::from_ref(cell).cast()) }
}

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
    // `T` (the element newtypes) takes any bit pattern.
    unsafe { p.read() }
}

/// An empty vector of `E`s with room for `capacity` of them.
///
/// ```
/// use rayforce::types::{Vector, WithCapacity, I64};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let mut v: Value<Vector<I64>> = Value::with_capacity(2);
///     assert!(v.is_empty());
///     v.push(I64::try_from(1)?)?;
///     assert_eq!(v.to_string(), "[1]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
/// and when the core cannot allocate the room, as `Vec::with_capacity`
/// panics.
impl<E: VecElem> WithCapacity for Value<Vector<E>> {
    fn with_capacity(capacity: usize) -> Self {
        assert_on_runtime_thread("Value::with_capacity");
        // SAFETY: on the runtime's thread (asserted above); the core takes
        // any vector type and a capacity it checks, and answers an owned
        // vector or owned error.
        let p = unsafe { sys::ray_vec_new(E::ELEM.code(), crate::raw::capacity_i64(capacity)) };
        // SAFETY: the constructor's owned answer, just made on this thread, a
        // vector of `E`s.
        unsafe { owned_kind_or_panic(p, "allocate vector") }
    }
}

impl<E: VecElem> Value<Vector<E>> {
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

    /// Element count, nulls included.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::<Vector<I64>>::from([I64::try_from(1)?, I64::NULL]);
    ///     assert_eq!(v.len(), 2);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.count()
    }

    /// True if the vector has no elements. A vector of nulls is not empty.
    ///
    /// ```
    /// use rayforce::types::{Vector, WithCapacity, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     assert!(Value::<Vector<I64>>::with_capacity(4).is_empty());
    ///     assert!(!Value::<Vector<I64>>::from([I64::NULL]).is_empty());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Mark element `idx` as null: writes the type's sentinel into the payload
    /// (`i64::MIN`, `NaN`, symbol id 0, the empty string, the all-zero GUID)
    /// and raises the core's null flag, as `set(idx, I64::NULL)` does.
    ///
    /// There is no clearing call: the core cannot know the value a null
    /// replaced. Overwrite the element with [`set`](Self::set) to clear it.
    ///
    /// A vector this value shares (a clone, a global from `get_global`) is
    /// copied first, so the write reaches this value alone. A shared text
    /// vector is copied with all its text, even for one null. A refused call
    /// copies nothing.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
    ///     let before = v.clone();
    ///     v.set_null(1)?;
    ///     assert_eq!(v.to_string(), "[1 0Nl 3]");
    ///     assert_eq!(before.to_string(), "[1 2 3]");
    ///     v.set(1, I64::try_from(2)?)?;
    ///     assert_eq!(v.to_string(), "[1 2 3]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Type`] for a `B8` or `U8` vector, whose elements have no
    /// null, and for a view from [`slice`](Self::slice);
    /// [`ErrorCode::Range`] for an index past the end; the core's error,
    /// such as [`ErrorCode::Oom`], when it cannot copy a shared vector.
    pub fn set_null(&mut self, idx: usize) -> Result<()> {
        let refuse = |code| Error::msg(code, format!("set_null({idx})"));
        // SAFETY: `self` is live on the runtime's thread (a `Value`'s invariant).
        let attrs = unsafe { raw::attrs(self.as_ptr()) };
        if attrs & raw::flag(sys::RAY_ATTR_SLICE) != 0 {
            return Err(refuse(ErrorCode::Type));
        }
        if idx >= self.len() {
            return Err(refuse(ErrorCode::Range));
        }
        // SAFETY: `self` is a live vector of `E`s whose reference is the one a
        // growing write takes, and `idx` is in range.
        let r =
            unsafe { E::write_null(self.as_ptr(), idx) }.ok_or_else(|| refuse(ErrorCode::Type))?;
        // SAFETY: `r` is `self.as_ptr()`, written in place, or what a growing
        // write answered for it (`write_null`).
        unsafe { self.install_mutation(r, "set_null") }
    }

    /// A zero-copy view of the elements in `range`, as `&v[range]` is for a
    /// slice: `v.slice(1..3)`, `v.slice(2..)`, `v.slice(..)`. The view holds a
    /// reference to the vector, which stays alive with it. A `set` or `push`
    /// on the view copies its elements into a vector of its own first, so the
    /// vector is never written through it; [`set_null`](Self::set_null) on a
    /// view is refused.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4])?;
    ///     let mut mid = v.slice(1..3)?;
    ///     assert_eq!(mid.to_string(), "[2 3]");
    ///     mid.set(0, I64::try_from(9)?)?;
    ///     assert_eq!(mid.to_string(), "[9 3]");
    ///     assert_eq!(v.to_string(), "[1 2 3 4]");
    ///     assert!(v.slice(3..9).is_err());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] when the range ends past the vector's length or
    /// starts after its end, where a slice panics. The range is not clamped.
    /// The core's error, such as [`ErrorCode::Oom`], when it cannot make the
    /// view.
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

    /// A new vector of `self`'s elements followed by `other`'s, nulls
    /// included. Neither input changes.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let a = Value::<Vector<I64>>::try_from([1i64, 2])?;
    ///     let b = Value::<Vector<I64>>::from([I64::NULL]);
    ///     assert_eq!(a.concat(&b)?.to_string(), "[1 2 0Nl]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The core's error, such as [`ErrorCode::Oom`], when it cannot build the
    /// new vector.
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
    let past_max = || Error::fixed(ErrorCode::Range, &"slice: range bound overflows usize");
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
    /// A vector of `elems`, one copy: `Err` with [`ErrorCode::Oom`] when the
    /// core cannot allocate it. The core scans the copy once and raises its
    /// null flag if it holds a null.
    pub(crate) fn try_from_elems(elems: &[E]) -> Result<Self> {
        assert_on_runtime_thread("Value::from");
        // SAFETY: on the runtime's thread (asserted above). The core copies
        // `elems.len()` cells of `E`'s width out of `elems`, and each element
        // newtype is that width (`#[repr(transparent)]` over the core's cell,
        // `ray_type_sizes`).
        let p = unsafe {
            sys::ray_vec_from_raw(
                E::ELEM.code(),
                elems.as_ptr().cast::<c_void>(),
                raw::to_i64(elems.len()),
            )
        };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let v = unsafe { owned(p) }?;
        // SAFETY: not an error, so the vector of `E`s the core made.
        Ok(unsafe { v.into_kind() })
    }

    /// [`try_from_elems`](Self::try_from_elems), panicking where it fails,
    /// as `Vec`'s allocation does.
    #[expect(
        clippy::panic,
        reason = "a conversion that cannot fail on its value has no Result: failing to allocate panics, as Vec's do"
    )]
    pub(crate) fn from_elems(elems: &[E]) -> Self {
        Self::try_from_elems(elems)
            .unwrap_or_else(|e| panic!("rayforce: failed to build vector: {e}"))
    }

    /// Lends the vector's storage to `f` as its elements, `&[I64]` for a
    /// `Value<Vector<I64>>`, and answers what `f` answers. No scan, no copy,
    /// no `Result`: a null is [`I64::NULL`], whose `get()` is `None`.
    ///
    /// The slice lives only for the call, as `LocalKey::with` lends its
    /// value: `f` cannot return it, keep it or send it anywhere, so it
    /// cannot outlive the runtime that owns the memory, even when the vector
    /// was leaked. A helper therefore cannot answer a view, and a struct
    /// cannot hold one: pass the work in as a closure, or copy the elements
    /// out with [`iter`](Self::iter) or `with_slice(<[_]>::to_vec)`.
    ///
    /// ```
    /// use rayforce::types::{Vector, F64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let px = Value::<Vector<F64>>::from([F64::try_from(1.5)?, F64::NULL, F64::try_from(2.5)?]);
    ///     let sum: f64 = px.with_slice(|cells| cells.iter().filter_map(|x| x.get()).sum());
    ///     assert_eq!(sum, 4.0);
    ///     let last = px.with_slice(|cells| cells.last().copied());
    ///     assert_eq!(last.and_then(F64::get), Some(2.5));
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// The slice cannot leave the closure:
    ///
    /// ```compile_fail
    /// # use rayforce::types::{Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// # Runtime::scope(|_rt| {
    /// let v = Value::<Vector<I64>>::try_from([1i64, 2])?;
    /// let cells: &[I64] = v.with_slice(|cells| cells);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    pub fn with_slice<R>(&self, f: impl FnOnce(&[E]) -> R) -> R {
        f(self.as_slice())
    }

    /// The vector's storage as its elements, borrowed from `self`: for the
    /// crate, which never lets the borrow outlive the call that took it. The
    /// public read is [`with_slice`](Self::with_slice), as a leaked `self`
    /// would make this borrow `'static`.
    pub(crate) fn as_slice(&self) -> &[E] {
        let n = self.len();
        if n == 0 {
            return &[];
        }
        // SAFETY: `self` is a live vector, which `raw::data` reads.
        let ptr = unsafe { raw::data(self.as_ptr()) }.cast_const().cast::<E>();
        // SAFETY: the payload holds `n` initialised cells of `E`, which `E` is
        // laid out as (`#[repr(transparent)]` over the cell, `ray_type_sizes`),
        // aligned to that width by the allocator, and every bit pattern is a
        // valid `E`. The slice borrows `self`, which keeps the vector alive,
        // and every write through this crate takes `&mut self` or copies a
        // shared vector first, so nothing changes it meanwhile.
        unsafe { std::slice::from_raw_parts(ptr, n) }
    }

    /// Element `idx`, or `None` past the end only: a null element is
    /// `Some(I64::NULL)`.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::<Vector<I64>>::from([I64::try_from(7)?, I64::NULL]);
    ///     assert_eq!(v.get(0).and_then(I64::get), Some(7));
    ///     assert_eq!(v.get(1), Some(I64::NULL));
    ///     assert_eq!(v.get(2), None);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn get(&self, idx: usize) -> Option<E> {
        self.as_slice().get(idx).copied()
    }

    /// The elements, front to back or back to front, nulls included.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::<Vector<I64>>::from([I64::try_from(1)?, I64::NULL]);
    ///     let read: Vec<Option<i64>> = v.iter().map(I64::get).collect();
    ///     assert_eq!(read, [Some(1), None]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn iter(&self) -> VectorIter<'_, E> {
        VectorIter {
            cells: self.as_slice().iter().copied(),
            _vec: PhantomData,
        }
    }

    /// Overwrite element `idx` with `elem`. A null, such as `I64::NULL`, is
    /// a null to the core too, as one [`set_null`](Self::set_null) writes is:
    /// the core's write raises the vector's null flag when it copies a null
    /// (RayforceDB/rayforce#2520).
    /// A slice is copied into a vector of its own first, whatever `elem` is,
    /// and so is a vector another handle shares, so the write reaches this
    /// value alone.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let mut v = Value::<Vector<I64>>::try_from([1i64, 2])?;
    ///     v.set(0, I64::try_from(5)?)?;
    ///     v.set(1, I64::NULL)?;
    ///     assert_eq!(v.to_string(), "[5 0Nl]");
    ///     assert!(v.set(2, I64::NULL).is_err());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the end, and the core's error when it cannot
    /// copy a shared vector or a slice.
    pub fn set(&mut self, idx: usize, elem: E) -> Result<()> {
        // Bounds-check here, so the error names the index and the length.
        let n = self.len();
        if idx >= n {
            return Err(Error::msg(
                ErrorCode::Range,
                format!("set: index {idx} out of range for length {n}"),
            ));
        }
        // SAFETY: `self` is a live vector of `E` cells whose reference is the
        // one a growing write takes, and `idx` is in range.
        let r = unsafe { write_cell(self.as_ptr(), idx, &elem) };
        // SAFETY: `r` is what the growing write answered for `self.as_ptr()`.
        unsafe { self.install_mutation(r, "set") }
    }

    /// Append `elem`. A null, such as `I64::NULL`, is a null to the core
    /// too. A vector another handle shares is copied first.
    ///
    /// ```
    /// use rayforce::types::{Vector, WithCapacity, F64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let mut v = Value::<Vector<F64>>::with_capacity(2);
    ///     v.push(F64::try_from(0.5)?)?;
    ///     v.push(F64::NULL)?;
    ///     assert_eq!(v.to_string(), "[0.5 0Nf]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The core's error, such as [`ErrorCode::Oom`], when it cannot grow the
    /// vector; the vector is left as it was.
    pub fn push(&mut self, elem: E) -> Result<()> {
        // SAFETY: `self` is a live vector of `E` cells whose reference is the
        // one a growing write takes; the core copies one cell of `E`'s width
        // from `elem`.
        let r = unsafe { sys::ray_vec_append(self.as_ptr(), (&raw const elem).cast::<c_void>()) };
        // A null's bits raise the vector's null flag in the core's append
        // (RayforceDB/rayforce#2520).
        // SAFETY: `r` is what the growing write answered for `self.as_ptr()`.
        unsafe { self.install_mutation(r, "push") }
    }
}

impl<'a, E: FixedElem> IntoIterator for &'a Value<Vector<E>> {
    type Item = E;
    type IntoIter = VectorIter<'a, E>;
    fn into_iter(self) -> VectorIter<'a, E> {
        self.iter()
    }
}

/// The elements of a fixed-width vector, copied out one by one, nulls
/// included: `for x in &v`. Like the vector, it stays on the runtime's
/// thread and inside the scope, so no element is read after the runtime
/// is gone.
///
/// ```
/// use rayforce::types::{Vector, I64};
/// use rayforce::{Runtime, Value};
///
/// let read = Runtime::scope(|_rt| {
///     let v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
///     let it = v.iter();
///     assert_eq!(it.len(), 3);
///     let back: Vec<i64> = it.rev().filter_map(I64::get).collect();
///     let mut sum = 0;
///     for x in &v {
///         sum += x.get().unwrap_or(0);
///     }
///     Ok((back, sum))
/// })?;
/// assert_eq!(read, (vec![3, 2, 1], 6));
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// It cannot leave the scope, even from a leaked vector:
///
/// ```compile_fail
/// # use rayforce::types::{Vector, I64};
/// # use rayforce::{Runtime, Value};
/// let it = Runtime::scope(|_rt| {
///     let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
///     Ok(v.iter())
/// })
/// .unwrap();
/// ```
#[derive(Debug, Clone)]
pub struct VectorIter<'a, E: FixedElem> {
    cells: std::iter::Copied<std::slice::Iter<'a, E>>,
    /// Borrows the vector, whose handle is neither `Send` nor `Sync`, so
    /// the iterator is neither: a `'static` one from a leaked vector cannot
    /// leave the scope.
    _vec: PhantomData<&'a Value<Vector<E>>>,
}

impl<E: FixedElem> Iterator for VectorIter<'_, E> {
    type Item = E;
    fn next(&mut self) -> Option<E> {
        self.cells.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.cells.size_hint()
    }
    fn fold<B, F: FnMut(B, E) -> B>(self, init: B, f: F) -> B {
        self.cells.fold(init, f)
    }
}

impl<E: FixedElem> DoubleEndedIterator for VectorIter<'_, E> {
    fn next_back(&mut self) -> Option<E> {
        self.cells.next_back()
    }
}

impl<E: FixedElem> ExactSizeIterator for VectorIter<'_, E> {}
impl<E: FixedElem> FusedIterator for VectorIter<'_, E> {}

/// The items of a vector or a list as [`Value`]s, from
/// [`Value::cells`]: each boxed as the iterator reaches it. It holds its own
/// reference to the vector or list.
///
/// An item is `Err` when the core cannot box it, the errors
/// [`Value::cells`] names.
#[derive(Debug, Clone)]
pub struct CellsIter {
    items: Value,
    front: usize,
    back: usize,
}

impl CellsIter {
    /// A cursor over all of `items`, which the caller knows to be a vector
    /// or a list. Anything else yields one `Err` per counted item, never
    /// undefined behaviour: `element` checks again.
    pub(crate) fn over(items: Value) -> Self {
        let back = items.count();
        Self {
            items,
            front: 0,
            back,
        }
    }

    /// The next item from the front and its index in the vector or list.
    pub(crate) fn next_at(&mut self) -> Option<(usize, Result<Value>)> {
        if self.front == self.back {
            return None;
        }
        let idx = self.front;
        self.front += 1;
        Some((idx, self.items.element(idx)))
    }

    /// The next item from the back and its index in the vector or list.
    pub(crate) fn next_back_at(&mut self) -> Option<(usize, Result<Value>)> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some((self.back, self.items.element(self.back)))
    }
}

impl Iterator for CellsIter {
    type Item = Result<Value>;
    fn next(&mut self) -> Option<Result<Value>> {
        self.next_at().map(|(_, item)| item)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.back - self.front;
        (n, Some(n))
    }
}

impl DoubleEndedIterator for CellsIter {
    fn next_back(&mut self) -> Option<Result<Value>> {
        self.next_back_at().map(|(_, item)| item)
    }
}

impl ExactSizeIterator for CellsIter {}
impl FusedIterator for CellsIter {}

/// The cells of one append: up to [`CHUNK`] elements gathered on the stack,
/// so `collect` and `extend` hand the core a run at a time and Rust's
/// allocator holds no copy of the vector.
struct Chunk<E> {
    cells: [MaybeUninit<E>; CHUNK],
    /// Cells `0..len` are written.
    len: usize,
}

/// The cells in a [`Chunk`]: 4 KiB of `Guid`s at the widest, and one FFI
/// call per 256 elements.
const CHUNK: usize = 256;

impl<E: Copy> Chunk<E> {
    fn new() -> Self {
        Self {
            cells: [MaybeUninit::uninit(); CHUNK],
            len: 0,
        }
    }

    /// Refill from `iter`, from the first cell: `false` once `iter`
    /// answered `None`. A panic in `iter` leaves the cells written so far,
    /// which hold no destructor to run (`E: Copy`).
    fn refill(&mut self, iter: &mut impl Iterator<Item = E>) -> bool {
        self.len = 0;
        while self.len < CHUNK {
            let Some(e) = iter.next() else {
                return false;
            };
            self.cells[self.len].write(e);
            self.len += 1;
        }
        true
    }

    /// The cells written since the last refill.
    fn as_slice(&self) -> &[E] {
        // SAFETY: `refill` wrote cells `0..len` since it last reset `len`,
        // `len <= CHUNK`, and `MaybeUninit<E>` is laid out as `E`.
        unsafe { std::slice::from_raw_parts(self.cells.as_ptr().cast::<E>(), self.len) }
    }
}

impl<E: FixedElem> Value<Vector<E>> {
    /// Append every element of `iter`, a [`Chunk`] at a time: one raw
    /// append per chunk, into room made up front for the lower bound of the
    /// size hint. Room made for a hint that promises too much is held until
    /// the vector drops, possibly as a file on disk. On an error the elements
    /// of the chunks before stay appended, and the vector stays valid.
    fn append_iter(&mut self, iter: impl IntoIterator<Item = E>) -> Result<()> {
        let mut iter = iter.into_iter();
        let hint = iter.size_hint().0;
        // One chunk's append makes its own room.
        if hint > CHUNK {
            // SAFETY: `self` is a live vector of fixed-width cells whose
            // reference is the one a growing write takes.
            let r = unsafe { sys::ray_vec_reserve(self.as_ptr(), raw::capacity_i64(hint)) };
            // A hint may promise more than comes, so room the core cannot
            // make is no failure here, though `collect`'s `with_capacity`
            // panics on it: the appends grow the vector as they go.
            // SAFETY: `r` is what the growing write answered for `self.as_ptr()`.
            let _ = unsafe { self.try_install(r) };
        }
        let mut chunk = Chunk::new();
        loop {
            let more = chunk.refill(&mut iter);
            self.append_cells(chunk.as_slice())?;
            if !more {
                return Ok(());
            }
        }
    }

    /// Append `cells` in one growing write. The core raises the vector's
    /// null flag when one of them is a null (RayforceDB/rayforce#2594).
    fn append_cells(&mut self, cells: &[E]) -> Result<()> {
        if cells.is_empty() {
            return Ok(());
        }
        // SAFETY: `self` is a live vector of `E` cells whose reference is the
        // one a growing write takes; the core copies `cells.len()` cells of
        // `E`'s width (`#[repr(transparent)]` over the core's cell) out of
        // `cells`, which it does not keep.
        let r = unsafe {
            sys::ray_vec_append_raw(
                self.as_ptr(),
                cells.as_ptr().cast::<c_void>(),
                raw::to_i64(cells.len()),
            )
        };
        // SAFETY: `r` is what the growing write answered for `self.as_ptr()`.
        unsafe { self.install_mutation(r, "extend") }
    }
}

/// A vector of the elements, nulls included: `iter.collect()`. One
/// allocation for the lower bound of the iterator's size hint, then the
/// elements gathered on the stack a chunk at a time and appended, as
/// `extend` does.
///
/// ```
/// use rayforce::types::{Vector, I64};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let odd: Value<Vector<I64>> = (1..6i64)
///         .filter(|n| n % 2 == 1)
///         .map(I64::try_from)
///         .collect::<rayforce::Result<_>>()?;
///     assert_eq!(odd.to_string(), "[1 3 5]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
/// and when the core cannot allocate the vector, as `Vec`'s `collect`
/// panics. A panic in the iterator leaves nothing to drop.
impl<E: FixedElem> FromIterator<E> for Value<Vector<E>> {
    fn from_iter<I: IntoIterator<Item = E>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut v = Self::with_capacity(iter.size_hint().0);
        v.extend(iter);
        v
    }
}

/// Appends each element, nulls included: room made once for the lower bound
/// of the iterator's size hint, then the elements gathered on the stack, 256
/// at a time, and each run appended in one write.
///
/// ```
/// use rayforce::types::{Vector, I64};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let mut v = Value::<Vector<I64>>::try_from([1i64])?;
///     v.extend([I64::NULL, I64::try_from(3)?]);
///     assert_eq!(v.to_string(), "[1 0Nl 3]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Panics
///
/// When the core cannot grow the vector, as `Vec`'s `extend` panics.
///
/// A panic in the iterator leaves the vector valid, holding the elements of
/// the runs appended before it: up to 255 elements the iterator yielded
/// last are lost, where `Vec`'s `extend` keeps every one.
impl<E: FixedElem> Extend<E> for Value<Vector<E>> {
    #[expect(
        clippy::panic,
        reason = "Extend has no Result; an append that fails on elements it accepts is an allocation failure"
    )]
    fn extend<I: IntoIterator<Item = E>>(&mut self, iter: I) {
        if let Err(err) = self.append_iter(iter) {
            panic!("rayforce: extend: {err}");
        }
    }
}

impl Value {
    /// Each item of a vector or a list as a [`Value`] of its own, in order:
    /// an atom per element of a vector, its null included, and a list's
    /// items as they are. For a dump that reads a value of any kind; the
    /// `iter` of a typed vector boxes nothing.
    ///
    /// A view, not a copy: each item is boxed as the iterator reaches it,
    /// none up front, and its `len` is the count of items left.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime};
    ///
    /// Runtime::scope(|rt| {
    ///     let cells = rt.eval("[1 0Nl 3]")?.cells()?;
    ///     assert_eq!(cells.len(), 3);
    ///     let longs = cells.map(|c| Option::<i64>::try_from(c?));
    ///     assert_eq!(longs.collect::<rayforce::Result<Vec<_>>>()?, [Some(1), None, Some(3)]);
    ///     let err = rt.eval("(dict [a] [1])")?.cells().unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Type);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Type`] for anything but a vector or a list: an atom, a
    /// dict or a table. Each item is a `Result` of its own:
    /// [`ErrorCode::Oom`] when the core cannot allocate an atom or make a
    /// loaded symbol's text, and [`ErrorCode::Corrupt`] for a loaded symbol
    /// outside its file's symbol table.
    pub fn cells(&self) -> Result<CellsIter> {
        self.vec_or_list()?;
        Ok(CellsIter::over(self.clone()))
    }

    /// `Ok` for a vector or a list, else the one mismatch error that
    /// [`cells`](Self::cells) and [`element`](Self::element) answer.
    fn vec_or_list(&self) -> Result<()> {
        if self.is_vec_or_list() {
            Ok(())
        } else {
            Err(Error::mismatch(&"vector or LIST", self.ty()))
        }
    }

    /// Box element `idx` of a vector or a list as a [`Value`]. Bounds-checked.
    pub(crate) fn element(&self, idx: usize) -> Result<Self> {
        self.vec_or_list()?;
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
        // SAFETY: `self` is a live vector (checked above), which `raw::data` reads.
        let base = unsafe { raw::data(self.as_ptr()) }.cast_const();
        // Each fixed-width arm reads cell `idx` of a payload whose cells are
        // the element type its tag names (`ray_type_sizes`), `idx` below the
        // length, and boxes it as an atom of that type, a null as the typed
        // null, `Err` when the core cannot allocate the atom.
        match t {
            // SAFETY: a bool vector's cells are one byte each.
            sys::RAY_BOOL => Self::try_atom(unsafe { cell::<B8>(base, idx) }),
            // SAFETY: a u8 vector's cells are one byte each.
            sys::RAY_U8 => Self::try_atom(unsafe { cell::<U8>(base, idx) }),
            // SAFETY: an i16 vector's cells are i16.
            sys::RAY_I16 => Self::try_atom(unsafe { cell::<I16>(base, idx) }),
            // SAFETY: an i32 vector's cells are i32.
            sys::RAY_I32 => Self::try_atom(unsafe { cell::<I32>(base, idx) }),
            // SAFETY: an i64 vector's cells are i64.
            sys::RAY_I64 => Self::try_atom(unsafe { cell::<I64>(base, idx) }),
            // SAFETY: an f32 vector's cells are f32.
            sys::RAY_F32 => Self::try_atom(unsafe { cell::<F32>(base, idx) }),
            // SAFETY: an f64 vector's cells are f64.
            sys::RAY_F64 => Self::try_atom(unsafe { cell::<F64>(base, idx) }),
            // SAFETY: a date vector's cells are i32 days.
            sys::RAY_DATE => Self::try_atom(unsafe { cell::<Date>(base, idx) }),
            // SAFETY: a time vector's cells are i32 milliseconds.
            sys::RAY_TIME => Self::try_atom(unsafe { cell::<Time>(base, idx) }),
            // SAFETY: a timestamp vector's cells are i64 nanoseconds.
            sys::RAY_TIMESTAMP => Self::try_atom(unsafe { cell::<Timestamp>(base, idx) }),
            // SAFETY: a timespan vector's cells are i64 nanoseconds.
            sys::RAY_TIMESPAN => Self::try_atom(unsafe { cell::<Timespan>(base, idx) }),
            // SAFETY: a GUID vector's cells are 16 bytes.
            sys::RAY_GUID => Self::try_atom(unsafe { cell::<Guid>(base, idx) }),
            // SAFETY: `self` is a symbol vector and `idx` is below its length.
            sys::RAY_SYM => unsafe { self.sym_at(idx) },
            sys::RAY_STR => {
                let mut len: usize = 0;
                // SAFETY: `self` is a live string vector, which the core
                // borrows; `len` is a live place for it to write.
                let p =
                    unsafe { sys::ray_str_vec_get(self.as_ptr(), raw::to_i64(idx), &raw mut len) }
                        .cast::<u8>();
                if p.is_null() {
                    Self::string_bytes(b"")
                } else {
                    // SAFETY: `p` points at the `len` bytes of string `idx`,
                    // valid until `self` is written or released, and the copy
                    // is made before either.
                    Self::string_bytes(unsafe { std::slice::from_raw_parts(p, len) })
                }
            }
            other => Err(Error::msg(
                ErrorCode::Type,
                format!("get: unsupported vector element type {other}"),
            )),
        }
    }

    /// Box symbol element `idx`.
    ///
    /// # Safety
    /// `self` is a `RAY_SYM` vector and `idx` is below its length.
    unsafe fn sym_at(&self, idx: usize) -> Result<Self> {
        // SAFETY: this function's contract is `sym_id_at`'s.
        let id = unsafe { self.sym_id_at(idx) }?;
        // SAFETY: takes an id and answers an owned atom or owned error.
        let atom = unsafe { sys::ray_sym(id) };
        // SAFETY: `ray_sym`'s answer, owned and not yet used, on this thread
        // (`self` is a `Value`): what `owned` takes.
        unsafe { owned(atom) }
    }

    /// The runtime intern id of symbol element `idx`.
    ///
    /// # Safety
    /// `self` is a `RAY_SYM` vector and `idx` is below its length.
    pub(crate) unsafe fn sym_id_at(&self, idx: usize) -> Result<i64> {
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
        if dom == runtime {
            return Ok(pos);
        }
        // SAFETY: `dom` is the vector's domain, held by it while `self` lives.
        let lut = unsafe { sys::ray_sym_domain_runtime_lut(dom) };
        // For a FILE domain NULL is a failed build: out of memory, or a
        // vocabulary entry it could not read or intern (domain.h, and
        // `ray_sym_domain_runtime_lut` in src/table/domain.c). The core
        // answers `oom` for it (`dict_sym_keys_to_runtime`, src/table/dict.c).
        if lut.is_null() {
            return Err(Error::fixed(
                ErrorCode::Oom,
                &"the symbol domain's id table could not be built",
            ));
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
        Ok(unsafe { *slot })
    }
}

impl<K: Kind> Value<K> {
    /// Element count of a vector or a list: its `len` arm.
    pub(crate) fn count(&self) -> usize {
        raw::to_usize(self.len_raw())
    }

    /// Install the answer of a growing write on `self`, or answer its error as
    /// the core classed it. On an error `self` keeps its value.
    ///
    /// # Safety
    /// `result` must be `self.as_ptr()` itself, written in place, or what a
    /// growing write (`ray_vec_append`, `ray_vec_set`, `ray_list_append` and
    /// the like) answered for it, or NULL, which none answers and which is
    /// refused as `oom`.
    pub(crate) unsafe fn try_install(&mut self, result: Raw) -> Result<()> {
        // A growing write that fails leaves its input untouched and still the
        // caller's (core #1862), so `self` keeps its value and its reference.
        // Only an error object is ours to free, and `check` frees it.
        if result.is_null() {
            return Err(ErrorCode::Oom.into());
        }
        // SAFETY: `result` is `self`'s own block or the owned answer of a
        // growing write (this function's contract), NULL excluded above.
        let result = unsafe { check(result) }?;
        // SAFETY: `result` carries `self`'s reference, or a growing write took
        // that one and `result` is the owned vector that replaces it.
        unsafe { self.replace_ptr_consumed(result) };
        Ok(())
    }

    /// [`Value::try_install`], naming `op` in the error's message, as
    /// [`Error::context`](crate::error::Error::context) does.
    ///
    /// # Safety
    /// As for [`Value::try_install`].
    pub(crate) unsafe fn install_mutation(&mut self, result: Raw, op: &str) -> Result<()> {
        // SAFETY: `result` is what `try_install` asks for (this function's contract).
        unsafe { self.try_install(result) }.map_err(|e| e.context(op))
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
    // its pool passes u32::MAX bytes; tests/it/types/failed_write.rs drives `type`
    // through a push on an atom.
    #[test]
    fn a_failed_install_keeps_the_core_error_and_the_value() {
        Runtime::scope(|_rt| {
            let mut out = Value::<Vector<Str>>::try_from([crate::text::string("kept")])?;
            // SAFETY: a NUL-terminated code and no format; answers an owned error.
            let r = unsafe { sys::ray_error(c"range".as_ptr(), std::ptr::null()) };
            // SAFETY: an owned error is one of the answers a growing write
            // gives, and `install_mutation` frees it.
            let err = unsafe { out.install_mutation(r, "str_vector") }.unwrap_err();
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
            assert_eq!(err.to_string(), "range: str_vector");
            assert_eq!(out.len(), 1, "the failed append changed the value");
            assert_eq!(out.get(0)?.flatten().unwrap(), "kept");
            Ok(())
        })
        .unwrap();
    }

    // The core's append raises the vector's null flag when it copies the
    // minimum (RayforceDB/rayforce#2520), so its null test and the newtype,
    // which reads the minimum as null always, agree on a null written by a
    // raw append, as they do on one `push` writes.
    #[test]
    fn a_minimum_appended_by_the_core_is_null_to_both() {
        Runtime::scope(|_rt| {
            let mut v = Value::<Vector<I64>>::try_from([1i64])?;
            let min = i64::MIN;
            // SAFETY: `v` is a live i64 vector whose reference is the one a
            // growing write takes; the core copies 8 bytes from `min`.
            let r = unsafe { sys::ray_vec_append(v.as_ptr(), (&raw const min).cast::<c_void>()) };
            // SAFETY: `r` is what the growing write answered for `v.as_ptr()`.
            unsafe { v.install_mutation(r, "append") }?;
            assert_eq!(v.get(1).and_then(I64::get), None);
            // SAFETY: `v` is a live vector and 1 is below its length.
            let core_null = unsafe { sys::ray_vec_is_null(v.as_ptr(), 1) };
            assert!(core_null, "the core's append left the minimum a value");
            Ok(())
        })
        .unwrap();
    }

    // No growing write answers NULL; one that did must not install it.
    #[test]
    fn a_null_answer_is_oom_and_keeps_the_value() {
        Runtime::scope(|_rt| {
            let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
            let held = v.as_ptr();
            // SAFETY: NULL is an answer `try_install` takes, and refuses.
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
            assert_eq!(
                v.iter().map(I64::get).collect::<Vec<_>>(),
                [Some(1), Some(2), Some(3)]
            );
            Ok(())
        })
        .unwrap();
    }
}

// The element cast under Miri, which cannot run the core: a vector block made
// in Rust, its cells typed as the core's own numbers, read back as the element
// types through `as_slice`, `with_slice`, `get`, `iter` and `cell`. A slice view
// reaches its payload through the core (`ray_data_slice_path`), so only a
// vector that owns its cells is read here. The handle is never dropped, so no
// release reaches the core; the test frees the block itself. These run under
// plain `cargo test` too.
#[cfg(test)]
mod miri {
    use super::*;
    use std::fmt::Debug;
    use std::mem::ManuallyDrop;

    /// A vector block as the core's allocator lays one out: the 32-byte
    /// header, then the cells, the whole 32-aligned.
    #[repr(C, align(32))]
    struct Block<R, const N: usize> {
        hdr: sys::ray_t__bindgen_ty_1,
        cells: [R; N],
    }

    /// The bytes of `e`.
    fn bytes<E>(e: &E) -> &[u8] {
        // SAFETY: `e` is a live, initialised `E` of `size_of::<E>()` bytes,
        // none of them padding: each element type is `repr(transparent)`
        // over a number or a byte array.
        unsafe { std::slice::from_raw_parts(std::ptr::from_ref(e).cast::<u8>(), size_of::<E>()) }
    }

    /// Asserts `got` holds the bits of `want`, which `==` does not tell for
    /// -0.0, or for a NaN, which reads as the null.
    #[track_caller]
    fn same<E: Debug>(got: &E, want: &E) {
        assert_eq!(bytes(got), bytes(want), "{got:?} is not {want:?}");
    }

    /// Reads `cells`, a block of type `t` whose cells are the core's own
    /// numbers `R`, back through every element read, and checks each gives
    /// the bits of `want`, borrowing the block's own cells.
    fn reads_back<R: Copy, E: FixedElem + Debug, const N: usize>(
        t: u32,
        cells: [R; N],
        want: [E; N],
    ) {
        // SAFETY: the header is integers, pointers and unions of them, for
        // which all zero bytes are valid, as the core's allocator leaves it.
        let mut hdr: sys::ray_t__bindgen_ty_1 = unsafe { std::mem::zeroed() };
        hdr.type_ = raw::type_id(t);
        hdr.__bindgen_anon_2.len = raw::to_i64(N);
        let block = Box::into_raw(Box::new(Block { hdr, cells }));
        let p = block.cast::<sys::ray_t>();
        // SAFETY: `from_owned` wants a core object carrying a reference. `p`
        // is a block laid out as one, which serves: the handle is never
        // dropped, so no release reaches the core, and the reads below make
        // no core call for a vector that is not a slice.
        let v = ManuallyDrop::new(unsafe { Value::<Vector<E>>::from_owned(p) });
        assert_eq!(v.len(), N);
        let slice = v.as_slice();
        assert_eq!(slice.len(), N);
        if N > 0 {
            // SAFETY: `block` is live; `addr_of!` makes no reference.
            let cells = unsafe { std::ptr::addr_of!((*block).cells) };
            assert_eq!(slice.as_ptr().cast::<R>(), cells.cast::<R>());
        }
        // SAFETY: `p` is a live vector; not a slice, so `raw::data` makes no
        // core call.
        let base = unsafe { raw::data(p) }.cast_const();
        for (i, w) in want.iter().enumerate() {
            same(&slice[i], w);
            v.with_slice(|cells| same(&cells[i], w));
            same(&v.get(i).expect("an element below the length"), w);
            // SAFETY: `base` is the payload of `p`, whose cells are `E`'s
            // width, and `i` is below its length.
            same(&unsafe { cell::<E>(base, i) }, w);
        }
        assert!(v.get(N).is_none());
        assert_eq!(v.iter().len(), N);
        for (got, w) in v.iter().zip(&want) {
            same(&got, w);
        }
        for (got, w) in v.iter().rev().zip(want.iter().rev()) {
            same(&got, w);
        }
        for (got, w) in (&*v).into_iter().zip(&want) {
            same(&got, w);
        }
        // SAFETY: `block` came from `Box::into_raw`, and the handle, not used
        // again and never dropped, does not free it, so it is freed once.
        drop(unsafe { Box::from_raw(block) });
    }

    #[test]
    fn as_slice_casts_each_cell_width() {
        let bools = [1u8, 0, 2];
        reads_back(sys::RAY_BOOL, bools, bools.map(B8::from_bits));
        let bytes = [0u8, 255];
        reads_back(sys::RAY_U8, bytes, bytes.map(U8::from_bits));
        let i16s = [7i16, i16::MIN, -1];
        reads_back(sys::RAY_I16, i16s, i16s.map(I16::from_bits));
        let i32s = [7i32, i32::MIN, -1];
        reads_back(sys::RAY_I32, i32s, i32s.map(I32::from_bits));
        reads_back(sys::RAY_DATE, i32s, i32s.map(Date::from_bits));
        reads_back(sys::RAY_TIME, i32s, i32s.map(Time::from_bits));
        let i64s = [7i64, i64::MIN, -1];
        reads_back(sys::RAY_I64, i64s, i64s.map(I64::from_bits));
        reads_back(sys::RAY_TIMESTAMP, i64s, i64s.map(Timestamp::from_bits));
        reads_back(sys::RAY_TIMESPAN, i64s, i64s.map(Timespan::from_bits));
        let f32s = [1.5f32, f32::NAN, -0.0];
        reads_back(sys::RAY_F32, f32s, f32s.map(F32::from_bits));
        let f64s = [1.5f64, f64::NAN, -0.0];
        reads_back(sys::RAY_F64, f64s, f64s.map(F64::from_bits));
        let guids = [[0u8; 16], [0xab; 16], *b"0123456789abcdef"];
        reads_back(sys::RAY_GUID, guids, guids.map(Guid::from_bits));
    }

    #[test]
    fn as_slice_of_an_empty_vector_is_empty() {
        reads_back::<i64, I64, 0>(sys::RAY_I64, [], []);
    }

    /// Drain `src` through one [`Chunk`], refill by refill, as `extend`
    /// does, and check every element comes out once, in order.
    fn drain<E: Copy + PartialEq + Debug>(src: &[E]) {
        let mut it = src.iter().copied();
        let mut chunk = Chunk::new();
        let mut got = Vec::new();
        loop {
            let more = chunk.refill(&mut it);
            got.extend_from_slice(chunk.as_slice());
            if !more {
                break;
            }
        }
        assert_eq!(got, src);
    }

    #[test]
    fn a_chunk_reads_back_only_what_was_written() {
        for n in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 7] {
            drain(
                &(0..n)
                    .map(|i| i64::try_from(i).unwrap_or(0))
                    .collect::<Vec<_>>(),
            );
            drain(
                &(0..n)
                    .map(|i| [u8::try_from(i % 256).unwrap_or(0); 16])
                    .collect::<Vec<_>>(),
            );
            drain(
                &(0..n)
                    .map(|i| u8::try_from(i % 256).unwrap_or(0))
                    .collect::<Vec<_>>(),
            );
        }
    }

    #[test]
    fn a_panic_mid_refill_leaves_the_cells_written() {
        let mut chunk = Chunk::<i64>::new();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut it = (0..10i64).inspect(|&i| assert!(i != 5, "the iterator fails at 5"));
            chunk.refill(&mut it)
        }));
        assert!(caught.is_err());
        assert_eq!(chunk.as_slice(), [0, 1, 2, 3, 4]);
    }
}
