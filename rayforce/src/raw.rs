//! Thin, `unsafe` accessors over the bindgen-generated `ray_t` layout.
//!
//! The C header exposes the hot-path field reads as function-like macros
//! (`ray_type`, `ray_len`, `ray_data`, `RAY_IS_ERR`, …) which bindgen does not
//! emit. We reimplement them here against the generated union so the rest of the
//! safe crate never touches `__bindgen_anon_*` directly. Field access goes
//! through bindgen's `__BindgenUnionField`/real-union types, so these stay in
//! sync with the generated layout automatically.
//!
//! # Safety
//!
//! Every `unsafe fn` here shares one contract. A `v` that is not null points at
//! a live core object, and the call runs on the runtime's thread. Live means a
//! block the caller holds a reference to (a [`Value`](crate::Value), or a
//! pointer the core lent out of one) or one of the core's statics
//! (`__ray_null`, `__ray_oom`). Such a block is mapped, and the core zeroed its
//! 32-byte header when it allocated it (`heap_alloc_impl` and its two siblings
//! in `src/mem/heap.c`), so every arm of the header's unions holds initialised
//! bytes of a type any bit pattern is valid for. Reading an arm that is not the
//! one the type code selects answers a meaningless number, not undefined
//! behaviour; a function that reads a type-specific arm names the types it is
//! meant for. Only [`is_err`], [`is_lazy`] and [`is_counted`] also take a null `v`.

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
    // SAFETY: `v` points at a live, mapped `ray_t` (the module's contract).
    let arm = unsafe { &(*v).__bindgen_anon_1 };
    // SAFETY: a live object is an allocated block, and an allocated block's
    // bytes are the header arm; the free-list arm overlays only a freed one.
    // Nothing writes the header of an object the caller holds while this
    // reference lives, `rc` aside: see `rc_atomic` for the one writer that can.
    unsafe { arm.as_ref() }
}

/// The value-payload union (bytes 24..32): scalar value, `obj`, SSO string, or
/// vector length.
#[inline]
unsafe fn val<'a>(v: Raw) -> &'a sys::ray_t__bindgen_ty_1__bindgen_ty_2 {
    // SAFETY: `v` is live (the module's contract), which is all `hdr` needs.
    unsafe { &hdr(v).__bindgen_anon_2 }
}

#[inline]
pub(crate) unsafe fn type_code(v: Raw) -> i8 {
    // SAFETY: `v` is live (the module's contract), which is all `hdr` needs.
    unsafe { hdr(v).type_ }
}

#[inline]
pub(crate) unsafe fn attrs(v: Raw) -> u8 {
    // SAFETY: `v` is live (the module's contract), which is all `hdr` needs.
    unsafe { hdr(v).attrs }
}

/// Overwrite the attribute byte. Used to turn a quoted symbol literal into a
/// name reference (clear `ATTR_QUOTED`) for the query compiler.
///
/// Besides the module's contract, the caller holds `v`'s only reference, so no
/// other handle sees the byte change.
#[inline]
pub(crate) unsafe fn set_attrs(v: Raw, a: u8) {
    // SAFETY: `v` points at a live, mapped `ray_t` (the module's contract).
    let arm = unsafe { &mut (*v).__bindgen_anon_1 };
    // SAFETY: an allocated block's bytes are the header arm, and with the only
    // reference to `v` the caller has no other borrow of it alive.
    unsafe { arm.as_mut() }.attrs = a;
}

/// Resolution domain of a `RAY_SYM` vector (mirrors the engine's static-inline
/// `ray_sym_vec_domain`, which bindgen does not emit): follow a slice to its
/// parent, read the `sym_domain` aux field, and fall back to the runtime domain
/// when unset. A `RAY_SYM` cell is a *position* in this domain — for FILE
/// domains (e.g. a loaded splayed column) positions are not runtime intern ids
/// and must be mapped via `ray_sym_domain_runtime_lut`.
#[inline]
pub(crate) unsafe fn sym_domain(v: Raw) -> *mut sys::ray_sym_domain_s {
    // SAFETY: `v` is live (the module's contract), which is all `hdr` needs.
    let h = unsafe { hdr(v) };
    if h.attrs & flag(sys::RAY_ATTR_SLICE) != 0 {
        // SAFETY: the slice attribute says bytes 0-15 are the slice arm
        // (`ray_vec_slice` writes them); the bytes are initialised either way.
        let parent = unsafe { h.__bindgen_anon_1.__bindgen_anon_1.slice_parent };
        if !parent.is_null() {
            // SAFETY: a slice holds a reference to its parent (`ray_vec_slice`
            // retains it), so the parent lives while `v` does. The parent is
            // never a slice itself, so this recurses once.
            return unsafe { sym_domain(parent) };
        }
    }
    // SAFETY: bytes 8-15 of a non-slice `RAY_SYM` vector are its domain
    // pointer (the header's layout note); the bytes are initialised either way.
    let d = unsafe { h.__bindgen_anon_1.__bindgen_anon_3.sym_domain };
    if d.is_null() {
        // SAFETY: takes no argument; answers the runtime's immortal domain,
        // and a runtime exists while `v` is live.
        unsafe { sys::ray_sym_runtime_domain() }
    } else {
        d
    }
}

#[inline]
pub(crate) unsafe fn rc(v: Raw) -> u32 {
    // SAFETY: `v` is live (the module's contract), which is all `hdr` needs.
    unsafe { hdr(v).rc }
}

/// Overwrite the reference count. For a test that puts a count where no
/// number of handles could.
#[cfg(test)]
pub(crate) unsafe fn set_rc(v: Raw, rc: u32) {
    // SAFETY: `v` points at a live, mapped `ray_t` (the module's contract).
    let arm = unsafe { &mut (*v).__bindgen_anon_1 };
    // SAFETY: an allocated block's bytes are the header arm; the test holds
    // no other borrow of the header across the write.
    unsafe { arm.as_mut() }.rc = rc;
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
    // SAFETY: `v` points at a live, mapped `ray_t` (the module's contract);
    // `addr_of_mut!` makes no reference.
    let h =
        unsafe { std::ptr::addr_of_mut!((*v).__bindgen_anon_1) }.cast::<sys::ray_t__bindgen_ty_1>();
    // SAFETY: `h` is `v`'s header arm (bindgen's union field is a zero-sized
    // marker at offset 0), in bounds of the same live block.
    let rc = unsafe { std::ptr::addr_of_mut!((*h).rc) };
    // SAFETY: `rc` is a 4-aligned `u32` in a live block, valid for reads and
    // writes while `v` lives. The core's worker threads write it only through
    // atomics; the owning thread's plain writes are ordered before this load,
    // because this is that thread (the function's doc above).
    unsafe { AtomicU32::from_ptr(rc) }.load(Ordering::Relaxed)
}

/// True if `ray_retain` counts a reference on `v`: it skips a null pointer, an
/// error object and an arena object (`RAY_NULL_OBJ` among them).
#[inline]
pub(crate) unsafe fn is_counted(v: Raw) -> bool {
    if v.is_null() {
        return false;
    }
    // SAFETY: `v` is not null, so live by the module's contract.
    let err = unsafe { is_err(v) };
    // SAFETY: `v` is not null, so live by the module's contract, which is
    // all `attrs` needs.
    !err && unsafe { attrs(v) } & flag(sys::RAY_ATTR_ARENA) == 0
}

/// `|type|` — canonical type id (atoms are negative, vectors positive).
#[inline]
pub(crate) unsafe fn abs_type(v: Raw) -> i8 {
    // SAFETY: `v` is live (the module's contract), which is all `type_code` needs.
    let t = unsafe { type_code(v) };
    if t < 0 {
        -t
    } else {
        t
    }
}

#[inline]
pub(crate) unsafe fn is_atom(v: Raw) -> bool {
    // SAFETY: `v` is live (the module's contract), which is all `type_code` needs.
    let t = unsafe { type_code(v) };
    t < 0 || t >= type_id(sys::RAY_LAMBDA)
}

/// Mirrors the header's `ray_is_vec`.
#[inline]
pub(crate) unsafe fn is_vec(v: Raw) -> bool {
    // SAFETY: `v` is live (the module's contract), which is all `type_code` needs.
    is_vector_type(unsafe { type_code(v) })
}

/// Mirrors the header's inline `ray_is_vector_type`: the contiguous run of
/// vector types, plus `RAY_TIMESPAN` (16), which sits past the run. Negated,
/// these are the scalar atom types, the ones that have a typed null.
#[inline]
pub(crate) fn is_vector_type(t: i8) -> bool {
    (t >= type_id(sys::RAY_BOOL) && t <= type_id(sys::RAY_STR)) || t == type_id(sys::RAY_TIMESPAN)
}

/// The core's name for type code `t`, as `ray_type_name` (src/lang/format.c)
/// gives it: lower case for an atom, upper case for a vector. `None` for a
/// code it has no name of its own for.
///
/// A copy rather than a call: an error keeps the name as a `&'static str`,
/// and the core builds some names (a parted column's) in a thread-local
/// buffer. A test checks the copy against the core.
pub(crate) fn type_name(t: i8) -> Option<&'static str> {
    const SCALARS: [(u32, &str, &str); 15] = [
        (sys::RAY_BOOL, "b8", "B8"),
        (sys::RAY_U8, "u8", "U8"),
        (sys::RAY_I16, "i16", "I16"),
        (sys::RAY_I32, "i32", "I32"),
        (sys::RAY_I64, "i64", "I64"),
        (sys::RAY_F32, "f32", "F32"),
        (sys::RAY_F64, "f64", "F64"),
        (sys::RAY_DATE, "date", "DATE"),
        (sys::RAY_TIME, "time", "TIME"),
        (sys::RAY_TIMESPAN, "timespan", "TIMESPAN"),
        (sys::RAY_TIMESTAMP, "timestamp", "TIMESTAMP"),
        (sys::RAY_SYM, "sym", "SYM"),
        (sys::RAY_STR, "str", "STR"),
        (sys::RAY_GUID, "guid", "GUID"),
        (sys::RAY_LIST, "LIST", "LIST"),
    ];
    const COMPOUND: [(u32, &str); 7] = [
        (sys::RAY_TABLE, "TABLE"),
        (sys::RAY_DICT, "DICT"),
        (sys::RAY_INDEX, "INDEX"),
        (sys::RAY_LAMBDA, "LAMBDA"),
        (sys::RAY_UNARY, "UNARY"),
        (sys::RAY_BINARY, "BINARY"),
        (sys::RAY_VARY, "VARY"),
    ];
    let id = u32::from(t.unsigned_abs());
    if let Some(&(_, atom, vector)) = SCALARS.iter().find(|(s, ..)| *s == id) {
        return Some(if t < 0 { atom } else { vector });
    }
    COMPOUND
        .iter()
        .find(|(c, _)| *c == id)
        .map(|&(_, name)| name)
}

/// Vector / list element count (reads the `len` arm of the value union).
#[inline]
pub(crate) unsafe fn len(v: Raw) -> i64 {
    // SAFETY: `v` is live (the module's contract), and the `len` arm is
    // initialised for every type; it is the count for a vector or list, and
    // 2, its slot count, for a dict or table.
    unsafe { val(v).len }
}

#[inline]
pub(crate) unsafe fn as_i64(v: Raw) -> i64 {
    // SAFETY: `v` is live (the module's contract); the arm is initialised for
    // every type, and is the atom's value for the types that store an i64.
    unsafe { val(v).i64_ }
}
#[inline]
pub(crate) unsafe fn as_i32(v: Raw) -> i32 {
    // SAFETY: `v` is live (the module's contract); the arm is initialised for
    // every type, and is the atom's value for the types that store an i32.
    unsafe { val(v).i32_ }
}
#[inline]
pub(crate) unsafe fn as_i16(v: Raw) -> i16 {
    // SAFETY: `v` is live (the module's contract); the arm is initialised for
    // every type, and is the atom's value for the types that store an i16.
    unsafe { val(v).i16_ }
}
#[inline]
pub(crate) unsafe fn as_u8(v: Raw) -> u8 {
    // SAFETY: `v` is live (the module's contract); the arm is initialised for
    // every type, and is the atom's value for the types that store a u8.
    unsafe { val(v).u8_ }
}
#[inline]
pub(crate) unsafe fn as_b8(v: Raw) -> bool {
    // SAFETY: `v` is live (the module's contract); the byte is initialised for
    // every type, and is a bool atom's value.
    unsafe { val(v).b8 != 0 }
}
#[inline]
pub(crate) unsafe fn as_f64(v: Raw) -> f64 {
    // SAFETY: `v` is live (the module's contract); the arm is initialised for
    // every type, and is the atom's value for the types that store an f64.
    unsafe { val(v).f64_ }
}
/// Child object pointer (long strings / GUID payload).
#[inline]
pub(crate) unsafe fn child_obj(v: Raw) -> Raw {
    // SAFETY: `v` is live (the module's contract); the arm is initialised for
    // every type, and is the owned child of a long string or GUID atom.
    unsafe { val(v).obj }
}

/// Pointer to the element data of a vector, transparently following slices.
#[inline]
pub(crate) unsafe fn data(v: Raw) -> *mut u8 {
    // SAFETY: `v` is live (the module's contract), which is all `attrs` needs.
    if unsafe { attrs(v) } & flag(sys::RAY_ATTR_SLICE) != 0 {
        // SAFETY: `v` is a live slice; the core borrows it and answers its
        // parent's payload, which the slice's reference keeps alive.
        unsafe { sys::ray_data_slice_path(v).cast::<u8>() }
    } else {
        // SAFETY: `v` points at a live, mapped `ray_t` (the module's
        // contract). `addr_of_mut!` makes no reference, so the pointer keeps
        // `v`'s provenance over the whole block, payload included, where a
        // pointer taken through `hdr`'s `&` would cover the header only.
        let h = unsafe { std::ptr::addr_of_mut!((*v).__bindgen_anon_1) }
            .cast::<sys::ray_t__bindgen_ty_1>();
        // SAFETY: `h` is `v`'s header arm at offset 0, in bounds of the same
        // live block; `data` is the payload's start right after the header.
        unsafe { std::ptr::addr_of_mut!((*h).data) }.cast::<u8>()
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
    // SAFETY: past the null and small-value tests `v` is a real pointer, live
    // by the module's contract.
    !v.is_null() && (v as usize) > 31 && unsafe { type_code(v) } == type_id(sys::RAY_ERROR)
}

/// True if `v` is a lazy DAG handle. Mirrors the header's static-inline `ray_is_lazy`.
#[inline]
pub(crate) unsafe fn is_lazy(v: Raw) -> bool {
    !v.is_null()
        // SAFETY: `is_err` takes any `v` the module's contract allows.
        && !unsafe { is_err(v) }
        // SAFETY: `v` is not null here, so live by the module's contract.
        && i64::from(unsafe { type_code(v) }) == i64::from(sys::RAY_LAZY)
}

/// SSO string length byte (valid only for `-RAY_STR` atoms).
#[inline]
unsafe fn sso_len(v: Raw) -> u8 {
    // SAFETY: `v` is live (the module's contract); the byte is initialised for
    // every type, and is a short string atom's length.
    unsafe { val(v).__bindgen_anon_1.slen }
}

/// Copy the 16-byte GUID payload of a `-RAY_GUID` atom, if present.
///
/// Returns by value (not a borrow) so the bytes can't outlive the owning
/// object: the payload lives in a child block that is reclaimed when the last
/// reference drops.
#[inline]
pub(crate) unsafe fn guid_bytes(v: Raw) -> Option<[u8; 16]> {
    // SAFETY: `v` is live (the module's contract), which is all `child_obj` needs.
    let obj = unsafe { child_obj(v) };
    if obj.is_null() {
        return None;
    }
    // SAFETY: a GUID atom owns its child, a `RAY_U8` vector (`ray_guid`), so
    // `obj` lives while `v` does.
    let bytes = unsafe { data(obj) }.cast_const().cast::<[u8; 16]>();
    // SAFETY: that vector holds the 16 bytes `ray_guid` and `ray_typed_null`
    // copy in, and `[u8; 16]` needs no alignment.
    Some(unsafe { *bytes })
}

/// Atom null predicate. Reimplements the header's inline `ray_atom_is_null_fn`
/// against the per-type sentinel encoding.
#[inline]
pub(crate) unsafe fn atom_is_null(v: Raw) -> bool {
    if is_null_singleton(v) {
        return true;
    }
    // SAFETY: `v` is not the null singleton, and live by the module's contract.
    let t = unsafe { type_code(v) };
    if t >= 0 {
        return false;
    }
    // Each arm reads the payload arm the type code selects, of a live `v`.
    match u32::from(t.unsigned_abs()) {
        // The core keeps an f32 atom widened in the f64 slot, NaN included.
        // SAFETY: `v` is live; an f64 or f32 atom's value is the f64 arm.
        sys::RAY_F64 | sys::RAY_F32 => unsafe { as_f64(v).is_nan() },
        // SAFETY: `v` is live; these atoms store an i64.
        sys::RAY_I64 | sys::RAY_TIMESTAMP | sys::RAY_TIMESPAN => unsafe { as_i64(v) == i64::MIN },
        // SAFETY: `v` is live; these atoms' null sentinel is in the low i32.
        sys::RAY_I32 | sys::RAY_DATE | sys::RAY_TIME => unsafe { as_i32(v) == i32::MIN },
        // SAFETY: `v` is live; an i16 atom stores an i16.
        sys::RAY_I16 => unsafe { as_i16(v) == i16::MIN },
        // SAFETY: `v` is live; a symbol atom stores its id as an i64.
        sys::RAY_SYM => unsafe { as_i64(v) == 0 },
        sys::RAY_STR => {
            // SAFETY: `v` is live; a short string atom's length byte.
            let short = unsafe { sso_len(v) };
            // SAFETY: `v` is live; a long string atom's child pointer.
            short == 0 && unsafe { child_obj(v) }.is_null()
        }
        // SAFETY: `v` is a live GUID atom, what `guid_bytes` is for.
        sys::RAY_GUID => match unsafe { guid_bytes(v) } {
            None => true,
            Some(b) => b.iter().all(|&x| x == 0),
        },
        // BOOL/U8 and anything else: the aux[0] low bit set by ray_typed_null.
        _ => {
            // SAFETY: `v` is live (the module's contract), all `hdr` needs.
            let h = unsafe { hdr(v) };
            // SAFETY: an atom's bytes 0-15 are its `aux` bytes, initialised.
            (unsafe { h.__bindgen_anon_1.aux[0] }) & 1 != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn type_name_is_the_cores() {
        let parted = type_id(32)..=type_id(64);
        for t in i8::MIN..=i8::MAX {
            if parted.contains(&t) || parted.contains(&t.saturating_neg()) {
                continue; // named by the core per column, not a type of their own
            }
            // SAFETY: takes any code, and answers a NUL-terminated name.
            let name = unsafe { sys::ray_type_name(t) };
            // SAFETY: outside the parted range above, a static name.
            let core = unsafe { CStr::from_ptr(name) }.to_str().unwrap();
            assert_eq!(type_name(t).unwrap_or("?"), core, "type {t}");
        }
    }
}
