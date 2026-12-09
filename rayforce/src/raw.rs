//! Thin, `unsafe` accessors over the bindgen-generated `ray_t` layout.
//!
//! The C header exposes the hot-path field reads as function-like macros
//! (`ray_type`, `ray_len`, `ray_data`, `RAY_IS_ERR`, …) which bindgen does not
//! emit. We reimplement them here against the generated union so the rest of the
//! safe crate never touches `__bindgen_anon_*` directly. Field access goes
//! through bindgen's `__BindgenUnionField`/real-union types, so these stay in
//! sync with the generated layout automatically.

use rayforce_sys as sys;
use std::sync::atomic::{AtomicU32, Ordering};

/// Raw, non-owning pointer to a core object.
pub(crate) type Raw = *mut sys::ray_t;

/// A type id the core defines, as the `i8` a header holds. bindgen emits the
/// core's `#define`s as `u32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the assertion bounds `id` to i8"
)]
pub(crate) const fn type_id(id: u32) -> i8 {
    assert!(id <= i8::MAX as u32, "not a type id");
    id as i8
}

/// An attribute or width flag the core defines, as the `u8` a header holds.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the assertion bounds `flag` to u8"
)]
pub(crate) const fn flag(flag: u32) -> u8 {
    assert!(flag <= u8::MAX as u32, "not a one-byte flag");
    flag as u8
}

/// A Rust length or index as the core's `i64`. Lossless: neither exceeds
/// `isize::MAX`. One past `i64::MAX` would be a bug here, so a debug build
/// panics on it; a release build saturates to `i64::MAX`.
pub(crate) fn to_i64(n: usize) -> i64 {
    debug_assert!(i64::try_from(n).is_ok(), "{n} does not fit the core's i64");
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// A length or position the core reports, as a `usize`. The core reports
/// none below 0, so a negative one is a core bug: a debug build panics on it,
/// and a release build reads it as 0.
pub(crate) fn to_usize(n: i64) -> usize {
    debug_assert!(
        n >= 0,
        "the core reported a negative length or position, {n}"
    );
    usize::try_from(n).unwrap_or(0)
}

/// The 32-byte allocated-object header view (`ray_t`'s first union arm).
#[inline]
pub(crate) unsafe fn hdr<'a>(v: Raw) -> &'a sys::ray_t__bindgen_ty_1 {
    unsafe { (*v).__bindgen_anon_1.as_ref() }
}

/// The value-payload union (bytes 24..32): scalar value, `obj`, SSO string, or
/// vector length.
#[inline]
unsafe fn val<'a>(v: Raw) -> &'a sys::ray_t__bindgen_ty_1__bindgen_ty_2 {
    unsafe { &hdr(v).__bindgen_anon_2 }
}

#[inline]
pub(crate) unsafe fn type_code(v: Raw) -> i8 {
    unsafe { hdr(v).type_ }
}

#[inline]
pub(crate) unsafe fn attrs(v: Raw) -> u8 {
    unsafe { hdr(v).attrs }
}

/// Overwrite the attribute byte. Used to turn a quoted symbol literal into a
/// name reference (clear `ATTR_QUOTED`) for the query compiler.
#[inline]
pub(crate) unsafe fn set_attrs(v: Raw, a: u8) {
    unsafe { (*v).__bindgen_anon_1.as_mut().attrs = a };
}

/// Resolution domain of a `RAY_SYM` vector (mirrors the engine's static-inline
/// `ray_sym_vec_domain`, which bindgen does not emit): follow a slice to its
/// parent, read the `sym_domain` aux field, and fall back to the runtime domain
/// when unset. A `RAY_SYM` cell is a *position* in this domain — for FILE
/// domains (e.g. a loaded splayed column) positions are not runtime intern ids
/// and must be mapped via `ray_sym_domain_runtime_lut`.
#[inline]
pub(crate) unsafe fn sym_domain(v: Raw) -> *mut sys::ray_sym_domain_s {
    let h = unsafe { hdr(v) };
    if h.attrs & flag(sys::RAY_ATTR_SLICE) != 0 {
        let parent = unsafe { h.__bindgen_anon_1.__bindgen_anon_1.slice_parent };
        if !parent.is_null() {
            return unsafe { sym_domain(parent) };
        }
    }
    let d = unsafe { h.__bindgen_anon_1.__bindgen_anon_3.sym_domain };
    if d.is_null() {
        unsafe { sys::ray_sym_runtime_domain() }
    } else {
        d
    }
}

#[inline]
pub(crate) unsafe fn rc(v: Raw) -> u32 {
    unsafe { hdr(v).rc }
}

/// Overwrite the reference count. For a test that puts a count where no
/// number of handles could.
#[cfg(test)]
pub(crate) unsafe fn set_rc(v: Raw, rc: u32) {
    unsafe { (*v).__bindgen_anon_1.as_mut().rc = rc };
}

/// The reference count, read as one atomic load. While `ray_rc_sync` is set
/// the core's worker threads retain and release through atomic operations, and
/// a plain read beside them would be a data race. It reaches the field by raw
/// pointer, not through [`hdr`], whose `&` would assert nobody writes it.
///
/// Call it only on the thread that owns `v`. That thread retains and releases
/// with plain writes when `ray_rc_sync` is clear, and an atomic load on
/// another thread would race them; a `Value` is `!Send`, so its reads stay on
/// that thread.
#[inline]
pub(crate) unsafe fn rc_atomic(v: Raw) -> u32 {
    let h =
        unsafe { std::ptr::addr_of_mut!((*v).__bindgen_anon_1) }.cast::<sys::ray_t__bindgen_ty_1>();
    unsafe { AtomicU32::from_ptr(std::ptr::addr_of_mut!((*h).rc)) }.load(Ordering::Relaxed)
}

/// True if `ray_retain` counts a reference on `v`: it skips a null pointer, an
/// error object and an arena object (`RAY_NULL_OBJ` among them).
#[inline]
pub(crate) unsafe fn is_counted(v: Raw) -> bool {
    !v.is_null() && !unsafe { is_err(v) } && unsafe { attrs(v) } & flag(sys::RAY_ATTR_ARENA) == 0
}

/// `|type|` — canonical type id (atoms are negative, vectors positive).
#[inline]
pub(crate) unsafe fn abs_type(v: Raw) -> i8 {
    let t = unsafe { type_code(v) };
    if t < 0 {
        -t
    } else {
        t
    }
}

#[inline]
pub(crate) unsafe fn is_atom(v: Raw) -> bool {
    let t = unsafe { type_code(v) };
    t < 0 || t >= type_id(sys::RAY_LAMBDA)
}

/// Mirrors the header's `ray_is_vec`.
#[inline]
pub(crate) unsafe fn is_vec(v: Raw) -> bool {
    is_vector_type(unsafe { type_code(v) })
}

/// Mirrors the header's inline `ray_is_vector_type`: the contiguous run of
/// vector types, plus `RAY_TIMESPAN` (16), which sits past the run. Negated,
/// these are the scalar atom types, the ones that have a typed null.
#[inline]
pub(crate) fn is_vector_type(t: i8) -> bool {
    (t >= type_id(sys::RAY_BOOL) && t <= type_id(sys::RAY_STR)) || t == type_id(sys::RAY_TIMESPAN)
}

/// Vector / list element count (reads the `len` arm of the value union).
#[inline]
pub(crate) unsafe fn len(v: Raw) -> i64 {
    unsafe { val(v).len }
}

#[inline]
pub(crate) unsafe fn as_i64(v: Raw) -> i64 {
    unsafe { val(v).i64_ }
}
#[inline]
pub(crate) unsafe fn as_i32(v: Raw) -> i32 {
    unsafe { val(v).i32_ }
}
#[inline]
pub(crate) unsafe fn as_i16(v: Raw) -> i16 {
    unsafe { val(v).i16_ }
}
#[inline]
pub(crate) unsafe fn as_u8(v: Raw) -> u8 {
    unsafe { val(v).u8_ }
}
#[inline]
pub(crate) unsafe fn as_b8(v: Raw) -> bool {
    unsafe { val(v).b8 != 0 }
}
#[inline]
pub(crate) unsafe fn as_f64(v: Raw) -> f64 {
    unsafe { val(v).f64_ }
}
/// Child object pointer (long strings / GUID payload).
#[inline]
pub(crate) unsafe fn child_obj(v: Raw) -> Raw {
    unsafe { val(v).obj }
}

/// Pointer to the element data of a vector, transparently following slices.
#[inline]
pub(crate) unsafe fn data(v: Raw) -> *mut u8 {
    if unsafe { attrs(v) } & flag(sys::RAY_ATTR_SLICE) != 0 {
        unsafe { sys::ray_data_slice_path(v).cast::<u8>() }
    } else {
        unsafe { hdr(v).data.as_ptr().cast_mut() }
    }
}

/// The untyped null singleton (`RAY_NULL_OBJ`).
#[inline]
pub(crate) fn null_obj() -> Raw {
    std::ptr::addr_of_mut!(sys::__ray_null)
}

#[inline]
pub(crate) fn is_null_singleton(v: Raw) -> bool {
    v == null_obj()
}

/// True if `v` is a `RAY_ERROR` object. Mirrors the header's `RAY_IS_ERR`.
#[inline]
pub(crate) unsafe fn is_err(v: Raw) -> bool {
    !v.is_null() && (v as usize) > 31 && unsafe { type_code(v) } == type_id(sys::RAY_ERROR)
}

/// True if `v` is a lazy DAG handle. Mirrors the header's static-inline `ray_is_lazy`.
#[inline]
pub(crate) unsafe fn is_lazy(v: Raw) -> bool {
    !v.is_null()
        && !unsafe { is_err(v) }
        && i64::from(unsafe { type_code(v) }) == i64::from(sys::RAY_LAZY)
}

/// SSO string length byte (valid only for `-RAY_STR` atoms).
#[inline]
unsafe fn sso_len(v: Raw) -> u8 {
    unsafe { val(v).__bindgen_anon_1.slen }
}

/// Copy the 16-byte GUID payload of a `-RAY_GUID` atom, if present.
///
/// Returns by value (not a borrow) so the bytes can't outlive the owning
/// object: the payload lives in a child block that is reclaimed when the last
/// reference drops.
#[inline]
pub(crate) unsafe fn guid_bytes(v: Raw) -> Option<[u8; 16]> {
    let obj = unsafe { child_obj(v) };
    if obj.is_null() {
        return None;
    }
    Some(unsafe { *(data(obj) as *const [u8; 16]) })
}

/// Atom null predicate. Reimplements the header's inline `ray_atom_is_null_fn`
/// against the per-type sentinel encoding.
#[inline]
pub(crate) unsafe fn atom_is_null(v: Raw) -> bool {
    if is_null_singleton(v) {
        return true;
    }
    let t = unsafe { type_code(v) };
    if t >= 0 {
        return false;
    }
    match u32::from(t.unsigned_abs()) {
        // The core keeps an f32 atom widened in the f64 slot, NaN included.
        sys::RAY_F64 | sys::RAY_F32 => unsafe { as_f64(v).is_nan() },
        sys::RAY_I64 | sys::RAY_TIMESTAMP | sys::RAY_TIMESPAN => unsafe { as_i64(v) == i64::MIN },
        sys::RAY_I32 | sys::RAY_DATE | sys::RAY_TIME => unsafe { as_i32(v) == i32::MIN },
        sys::RAY_I16 => unsafe { as_i16(v) == i16::MIN },
        sys::RAY_SYM => unsafe { as_i64(v) == 0 },
        sys::RAY_STR => unsafe { sso_len(v) == 0 && child_obj(v).is_null() },
        sys::RAY_GUID => match unsafe { guid_bytes(v) } {
            None => true,
            Some(b) => b.iter().all(|&x| x == 0),
        },
        // BOOL/U8 and anything else: the aux[0] low bit set by ray_typed_null.
        _ => unsafe { hdr(v).__bindgen_anon_1.aux[0] & 1 != 0 },
    }
}
