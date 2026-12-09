//! Typed homogeneous vectors.
//!
//! The performance-critical path: [`Value::as_slice`] exposes a fixed-width
//! vector's storage as a zero-copy `&[T]`, and [`Value::vec`] builds one from a
//! `&[T]` in a single `memcpy` (`ray_vec_from_raw`) — both avoiding the
//! element-by-element FFI loop the Python bindings pay. A GUID is a fixed-width
//! element too: 16 raw bytes, `[u8; 16]` ([`Value::guid_vec`],
//! [`Value::guid_slice`]).
//!
//! Mutators (`set`/`push`) follow the core's copy-on-write move semantics: they
//! consume the current buffer and install the (possibly relocated) result. A
//! write that fails leaves the value as it was.

use crate::error::{check, RayError, Result};
use crate::raw::{self, Raw};
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use core::ffi::c_void;
use rayforce_sys as sys;

mod sealed {
    pub trait Sealed {}
}

/// A fixed-width vector element type, mapping a Rust scalar to a core vector
/// type tag for zero-copy slicing and bulk construction.
///
/// `[u8; 16]` is the GUID element (`RAY_GUID`): the core stores a GUID vector
/// as contiguous 16-byte cells, so a slice of byte arrays is its exact layout.
pub trait VecElem: Copy + sealed::Sealed {
    /// Canonical (positive) core vector type id.
    const RAY_TYPE: i8;
}

macro_rules! vec_elem {
    ($t:ty, $tag:expr) => {
        impl sealed::Sealed for $t {}
        impl VecElem for $t {
            const RAY_TYPE: i8 = crate::raw::type_id($tag);
        }
    };
}
vec_elem!(u8, sys::RAY_U8);
vec_elem!(i16, sys::RAY_I16);
vec_elem!(i32, sys::RAY_I32);
vec_elem!(i64, sys::RAY_I64);
vec_elem!(f32, sys::RAY_F32);
vec_elem!(f64, sys::RAY_F64);
vec_elem!([u8; 16], sys::RAY_GUID);

impl Value {
    // ---- construction ----

    /// Build a vector from a slice of fixed-width elements: a single `memcpy`,
    /// followed by one pass over the payload that raises `HAS_NULLS` if it
    /// already holds the type's sentinel — see [`Value::is_null_at`].
    #[expect(
        clippy::panic,
        reason = "allocation failure is unrecoverable: a constructor panics rather than return a null"
    )]
    pub fn vec<T: VecElem>(data: &[T]) -> Self {
        assert_on_runtime_thread("Value::vec");
        unsafe {
            let p = check(sys::ray_vec_from_raw(
                T::RAY_TYPE,
                data.as_ptr().cast::<c_void>(),
                raw::to_i64(data.len()),
            ));
            match p {
                Ok(p) => Self::from_owned(p),
                Err(e) => panic!("rayforce: failed to build vector: {e}"),
            }
        }
    }

    /// Build a GUID vector (`RAY_GUID`) from 16-byte cells: one `memcpy` of
    /// the whole slice, as [`Value::vec`] does — `Value::vec(data)` is the same
    /// call. An all-zero cell is the GUID null and raises `HAS_NULLS` at
    /// construction, so [`Value::is_null_at`] reports it.
    pub fn guid_vec(data: &[[u8; 16]]) -> Self {
        Self::vec(data)
    }

    /// Build a boolean vector (`RAY_BOOL`) from a slice of `bool`.
    #[expect(
        clippy::panic,
        reason = "allocation failure is unrecoverable: a constructor panics rather than return a null"
    )]
    pub fn bool_vec(data: &[bool]) -> Self {
        assert_on_runtime_thread("Value::bool_vec");
        unsafe {
            // bool is a 1-byte 0/1 value — reinterpret as the byte buffer.
            let p = check(sys::ray_vec_from_raw(
                raw::type_id(sys::RAY_BOOL),
                data.as_ptr().cast::<c_void>(),
                raw::to_i64(data.len()),
            ));
            match p {
                Ok(p) => Self::from_owned(p),
                Err(e) => panic!("rayforce: failed to build bool vector: {e}"),
            }
        }
    }

    /// Build a symbol vector, interning each string.
    #[expect(
        clippy::panic,
        reason = "allocation failure is unrecoverable: a constructor panics rather than return a null"
    )]
    pub fn sym_vec<S: AsRef<str>>(items: &[S]) -> Self {
        assert_on_runtime_thread("Value::sym_vec");
        unsafe {
            let mut v = match check(sys::ray_sym_vec_new(
                raw::flag(sys::RAY_SYM_W64),
                raw::to_i64(items.len()),
            )) {
                Ok(v) => Self::from_owned(v),
                Err(e) => panic!("rayforce: failed to build symbol vector: {e}"),
            };
            for it in items {
                let s = it.as_ref();
                let id = sys::ray_sym_intern(s.as_ptr().cast(), s.len());
                let r = sys::ray_vec_append(v.as_ptr(), (&raw const id).cast::<c_void>());
                v.grow_or_panic(r, "Value::sym_vec");
            }
            v
        }
    }

    /// Build a string vector (`RAY_STR`).
    #[expect(
        clippy::panic,
        reason = "allocation failure is unrecoverable: a constructor panics rather than return a null"
    )]
    pub fn str_vec<S: AsRef<str>>(items: &[S]) -> Self {
        assert_on_runtime_thread("Value::str_vec");
        unsafe {
            let mut v = match check(sys::ray_vec_new(
                raw::type_id(sys::RAY_STR),
                raw::to_i64(items.len()),
            )) {
                Ok(v) => Self::from_owned(v),
                Err(e) => panic!("rayforce: failed to build string vector: {e}"),
            };
            for it in items {
                let s = it.as_ref();
                let r = sys::ray_str_vec_append(v.as_ptr(), s.as_ptr().cast(), s.len());
                v.grow_or_panic(r, "Value::str_vec");
            }
            v
        }
    }

    /// Allocate an empty vector of the given canonical type with `capacity`.
    #[expect(
        clippy::panic,
        reason = "with no Result to return, a type or capacity the core refuses, or a failed allocation, panics"
    )]
    pub fn empty_vec(abs_type: i8, capacity: i64) -> Self {
        assert_on_runtime_thread("Value::empty_vec");
        unsafe {
            match check(sys::ray_vec_new(abs_type, capacity)) {
                Ok(p) => Self::from_owned(p),
                Err(e) => panic!("rayforce: failed to allocate vector: {e}"),
            }
        }
    }

    // ---- inspection / reads ----

    /// Element count, for vectors / lists / dicts.
    pub fn len(&self) -> usize {
        unsafe {
            if self.is_vec() || self.is_list() {
                raw::to_usize(raw::len(self.as_ptr()))
            } else if self.is_dict() {
                raw::to_usize(sys::ray_dict_len(self.as_ptr()))
            } else {
                0
            }
        }
    }

    /// True if the collection has zero elements.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Zero-copy view of a fixed-width vector's storage as `&[T]`.
    ///
    /// Errors if the vector's element type doesn't match `T`. The slice borrows
    /// `self`, so it cannot outlive the vector.
    pub fn as_slice<T: VecElem>(&self) -> Result<&[T]> {
        self.raw_slice::<T>(T::RAY_TYPE)
    }

    /// Zero-copy view of a GUID vector's storage as 16-byte cells —
    /// `as_slice::<[u8; 16]>()`. A null cell reads as sixteen zero bytes.
    pub fn guid_slice(&self) -> Result<&[[u8; 16]]> {
        self.as_slice::<[u8; 16]>()
    }

    /// Zero-copy view of a boolean vector's storage (each byte is 0 or 1).
    pub fn bool_slice(&self) -> Result<&[u8]> {
        self.raw_slice::<u8>(raw::type_id(sys::RAY_BOOL))
    }

    /// Zero-copy view of a date vector as raw days since 2000-01-01.
    pub fn date_days_slice(&self) -> Result<&[i32]> {
        self.raw_slice::<i32>(raw::type_id(sys::RAY_DATE))
    }

    /// Zero-copy view of a time vector as raw milliseconds since midnight.
    pub fn time_millis_slice(&self) -> Result<&[i32]> {
        self.raw_slice::<i32>(raw::type_id(sys::RAY_TIME))
    }

    /// Zero-copy view of a timestamp vector as raw nanoseconds since
    /// 2000-01-01 UTC.
    pub fn timestamp_nanos_slice(&self) -> Result<&[i64]> {
        self.raw_slice::<i64>(raw::type_id(sys::RAY_TIMESTAMP))
    }

    /// Zero-copy view of a timespan vector as raw nanoseconds.
    pub fn timespan_nanos_slice(&self) -> Result<&[i64]> {
        self.raw_slice::<i64>(raw::type_id(sys::RAY_TIMESPAN))
    }

    /// Zero-copy slice of a vector whose element type tag equals `expected` and
    /// whose element width equals `size_of::<T>()`.
    fn raw_slice<T: Copy>(&self, expected: i8) -> Result<&[T]> {
        if !self.is_vec() {
            return Err(RayError::binding("slice: value is not a vector"));
        }
        if self.abs_type() != expected {
            return Err(RayError::binding(format!(
                "slice: vector element type {} != expected {}",
                self.abs_type(),
                expected
            )));
        }
        unsafe {
            let n = self.len();
            if n == 0 {
                return Ok(&[]);
            }
            let ptr = raw::data(self.as_ptr()) as *const T;
            Ok(std::slice::from_raw_parts(ptr, n))
        }
    }

    /// True if element `idx` is null.
    ///
    /// Nulls are in-band. For the sentinel-encoded types (`i16`/`i32`/`i64`,
    /// `f32`/`f64`, date/time/timestamp/timespan, GUID) the core first consults the
    /// vector's `HAS_NULLS` attribute — raised by [`Value::vec`] when the raw
    /// payload already holds a sentinel, and by [`Value::set_null`] — and only
    /// then compares the element against its sentinel (`i64::MIN`, `NaN`, the
    /// all-zero GUID, ...). Symbol and string vectors skip the gate: the empty
    /// symbol and the empty string *are* their nulls. `bool`/`u8` vectors are
    /// never null.
    ///
    /// Because of the gate, a numeric sentinel written later through
    /// [`Value::set`] or [`Value::push`] is not reported here; the boxed atom
    /// still answers [`Value::is_atom_null`], which is why
    /// `to_vec::<Option<T>>()` maps it to `None` either way. Use `set_null` to
    /// null an element.
    pub fn is_null_at(&self, idx: usize) -> bool {
        if !self.is_vec() || idx >= self.len() {
            return false;
        }
        unsafe { sys::ray_vec_is_null(self.as_ptr(), raw::to_i64(idx)) }
    }

    /// Box element `idx` as a [`Value`]. Bounds-checked.
    ///
    /// Null elements of the sentinel-encoded types (integers, floats,
    /// temporals, GUID) come back as the untyped null singleton
    /// ([`Value::is_null`]). Symbol and string vectors carry their null
    /// in-band, so an empty element comes back as the empty atom:
    /// [`Value::is_atom_null`] is true for it and `Option<String>` extraction
    /// yields `None`, while plain `String` extraction still succeeds.
    #[expect(
        clippy::cast_ptr_alignment,
        reason = "the core aligns a vector's data to its element width"
    )]
    pub fn get(&self, idx: usize) -> Result<Self> {
        if !self.is_vec() && self.type_code() != raw::type_id(sys::RAY_LIST) {
            return Err(RayError::binding(format!(
                "get: value is not a vector or list (type tag {})",
                self.type_code()
            )));
        }
        let n = self.len();
        if idx >= n {
            return Err(RayError::binding(format!(
                "index {idx} out of range for length {n}"
            )));
        }
        // Heterogeneous list: elements are boxed values (borrowed from the list).
        if self.type_code() == raw::type_id(sys::RAY_LIST) {
            unsafe {
                let e = sys::ray_list_get(self.as_ptr(), raw::to_i64(idx));
                return Ok(Self::from_borrowed(e));
            }
        }
        let t = u32::from(self.abs_type().unsigned_abs());
        // SYM/STR carry their null in-band (the empty symbol / empty string
        // *is* the null): box it, so callers get an atom `is_atom_null`
        // recognises. Every other nullable type has a sentinel that would
        // otherwise box as an ordinary value, so those collapse to the
        // untyped null singleton.
        if !matches!(t, sys::RAY_SYM | sys::RAY_STR) && self.is_null_at(idx) {
            return Ok(Self::null());
        }
        unsafe {
            let base = raw::data(self.as_ptr());
            let v = match t {
                sys::RAY_BOOL => Self::bool(*(base.add(idx)) != 0),
                sys::RAY_U8 => Self::u8(*base.add(idx)),
                sys::RAY_I16 => Self::i16(*(base.add(idx * 2) as *const i16)),
                sys::RAY_I32 => Self::i32(*(base.add(idx * 4) as *const i32)),
                sys::RAY_I64 => Self::i64(*(base.add(idx * 8) as *const i64)),
                sys::RAY_F32 => Self::f32(*(base.add(idx * 4) as *const f32)),
                sys::RAY_F64 => Self::f64(*(base.add(idx * 8) as *const f64)),
                sys::RAY_DATE => Self::date_days(*(base.add(idx * 4) as *const i32)),
                sys::RAY_TIME => Self::time_millis(*(base.add(idx * 4) as *const i32)),
                sys::RAY_TIMESTAMP => Self::timestamp_nanos(*(base.add(idx * 8) as *const i64)),
                sys::RAY_TIMESPAN => Self::timespan_nanos(*(base.add(idx * 8) as *const i64)),
                sys::RAY_GUID => Self::guid(&*(base.add(idx * 16) as *const [u8; 16])),
                sys::RAY_SYM => self.sym_at(idx)?,
                sys::RAY_STR => {
                    let mut len: usize = 0;
                    let p = sys::ray_str_vec_get(self.as_ptr(), raw::to_i64(idx), &raw mut len)
                        .cast::<u8>();
                    if p.is_null() {
                        Self::string("")
                    } else {
                        Self::string_bytes(std::slice::from_raw_parts(p, len))
                    }
                }
                other => {
                    return Err(RayError::binding(format!(
                        "get: unsupported vector element type {other}"
                    )))
                }
            };
            Ok(v)
        }
    }

    /// Box symbol element `idx`.
    ///
    /// # Safety
    /// `self` is a `RAY_SYM` vector and `idx` is below its length.
    unsafe fn sym_at(&self, idx: usize) -> Result<Self> {
        unsafe {
            // A cell is a *position* in the vector's symbol domain, not a
            // runtime intern id. For the runtime domain the LUT is NULL
            // and positions pass through; for FILE domains (loaded
            // splayed columns) the LUT maps position -> runtime id.
            let pos = sys::ray_vec_get_sym_id(self.as_ptr(), raw::to_i64(idx));
            let dom = raw::sym_domain(self.as_ptr());
            let lut = sys::ray_sym_domain_runtime_lut(dom);
            let id = if lut.is_null() {
                pos
            } else {
                // The LUT holds one id per position in the domain. The
                // loader refuses a column with a position outside it;
                // should one get through, it is corrupt, as the core
                // says for the same check, not a read past the LUT.
                if pos < 0 || pos >= sys::ray_sym_domain_count(dom) {
                    RayError::check_code(sys::ray_err_t_RAY_ERR_CORRUPT, || {
                        format!("symbol position {pos} is outside its domain")
                    })?;
                }
                *lut.add(raw::to_usize(pos))
            };
            Ok(Self::from_owned(crate::error::check(sys::ray_sym(id))?))
        }
    }

    /// Collect all elements, converting each via [`crate::FromValue`].
    pub fn to_vec<T: crate::FromValue>(&self) -> Result<Vec<T>> {
        let n = self.len();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(T::from_value(&self.get(i)?)?);
        }
        Ok(out)
    }

    /// Iterate over boxed elements.
    pub fn iter(&self) -> VecIter<'_> {
        VecIter {
            value: self,
            idx: 0,
            len: self.len(),
        }
    }

    // ---- mutation (copy-on-write move semantics) ----

    /// Overwrite element `idx` with a fixed-width value.
    pub fn set<T: VecElem>(&mut self, idx: usize, elem: T) -> Result<()> {
        if self.abs_type() != T::RAY_TYPE {
            return Err(RayError::binding("set: element type mismatch"));
        }
        // Bounds-check here, so the error names the index and the length.
        let n = self.len();
        if idx >= n {
            return Err(RayError::binding(format!(
                "set: index {idx} out of range for length {n}"
            )));
        }
        unsafe {
            let r = sys::ray_vec_set(
                self.as_ptr(),
                raw::to_i64(idx),
                (&raw const elem).cast::<c_void>(),
            );
            self.install_mutation(r, "set")
        }
    }

    /// Append a fixed-width value.
    pub fn push<T: VecElem>(&mut self, elem: T) -> Result<()> {
        if self.abs_type() != T::RAY_TYPE {
            return Err(RayError::binding("push: element type mismatch"));
        }
        unsafe {
            let r = sys::ray_vec_append(self.as_ptr(), (&raw const elem).cast::<c_void>());
            self.install_mutation(r, "push")
        }
    }

    /// Mark element `idx` as null: writes the type's sentinel into the payload
    /// (`i64::MIN`, `NaN`, symbol id 0, the empty string, the all-zero GUID)
    /// and raises `HAS_NULLS` so [`Value::is_null_at`] reports it. Rejected with
    /// `type` for an atom, a list or anything else that is not a vector, for
    /// `bool`/`u8` vectors and for slices, and with `range` for an index past
    /// the end.
    ///
    /// `is_null = false` is a no-op in the core — it cannot know the prior real
    /// value — so the sentinel stays and the element remains null until the
    /// caller overwrites it with [`Value::set`].
    ///
    /// A vector this value shares (a clone, a global from `get_global`) is
    /// copied first, so the write reaches this value alone. A call refused for
    /// a non-vector, a slice or an index past the end copies nothing; a
    /// `bool`/`u8` vector is copied before the core refuses it.
    pub fn set_null(&mut self, idx: usize, is_null: bool) -> Result<()> {
        let op = || format!("set_null({idx})");
        // The core's refusals up to its range check, in its order, so these
        // calls copy nothing; bool/u8 stay the core's. The core would also
        // read an atom's value as a length, and clear a quoted symbol's
        // attribute before its own type check.
        let refused = if !self.is_vec() || self.attrs() & raw::flag(sys::RAY_ATTR_SLICE) != 0 {
            sys::ray_err_t_RAY_ERR_TYPE
        } else if idx >= self.len() {
            sys::ray_err_t_RAY_ERR_RANGE
        } else {
            sys::ray_err_t_RAY_OK
        };
        RayError::check_code(refused, op)?;
        unsafe {
            // The core's setter writes in place and leaves the copy to us.
            self.install_mutation(sys::ray_cow(self.as_ptr()), "set_null")?;
            let e = sys::ray_vec_set_null_checked(self.as_ptr(), raw::to_i64(idx), is_null);
            RayError::check_code(e, op)
        }
    }

    /// A zero-copy sub-range view `[offset, offset+len)`.
    pub fn slice(&self, offset: i64, len: i64) -> Result<Self> {
        unsafe {
            let r = check(sys::ray_vec_slice(self.as_ptr(), offset, len))?;
            Ok(Self::from_owned(r))
        }
    }

    /// Concatenate two vectors into a new one.
    pub fn concat(&self, other: &Self) -> Result<Self> {
        unsafe {
            let r = check(sys::ray_vec_concat(self.as_ptr(), other.as_ptr()))?;
            Ok(Self::from_owned(r))
        }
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
            RayError::check_code(sys::ray_err_t_RAY_ERR_OOM, String::new)?;
        }
        let result = unsafe { check(result) }?;
        unsafe { self.replace_ptr_consumed(result) };
        Ok(())
    }

    /// [`Value::try_install`], naming `op` in the error's message.
    ///
    /// # Safety
    /// As for [`Value::try_install`].
    pub(crate) unsafe fn install_mutation(&mut self, result: Raw, op: &str) -> Result<()> {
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
        if let Err(e) = unsafe { self.try_install(result) } {
            panic!("rayforce: {op}: {e}");
        }
    }
}

/// Iterator over a vector's boxed elements.
#[derive(Debug)]
pub struct VecIter<'a> {
    value: &'a Value,
    idx: usize,
    len: usize,
}

impl Iterator for VecIter<'_> {
    type Item = Result<Value>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.len {
            return None;
        }
        let r = self.value.get(self.idx);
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
            let err = unsafe {
                let r = sys::ray_error(c"range".as_ptr(), std::ptr::null());
                out.install_mutation(r, "str_vector").unwrap_err()
            };
            assert_eq!(err.code, ErrorCode::Range, "{err}");
            assert_eq!(err.code_str, "range");
            assert!(err.message.starts_with("str_vector"), "{err}");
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
            let r = unsafe { v.try_install(std::ptr::null_mut()) };
            let kept = v.as_ptr() == held;
            if !kept {
                // Put the reference back before anything reads or drops `v`.
                unsafe { v.replace_ptr_consumed(held) };
            }
            let err = r.expect_err("try_install(NULL) answered Ok");
            assert!(kept, "try_install(NULL) replaced the value");
            assert_eq!(err.code, ErrorCode::Oom, "{err}");
            assert_eq!(err.code_str, "oom");
            assert!(err.message.is_empty(), "{err}");
            assert_eq!(v.as_slice::<i64>()?, &[1, 2, 3]);
            Ok(())
        })
        .unwrap();
    }
}
