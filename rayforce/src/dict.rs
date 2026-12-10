//! Dictionaries (`RAY_DICT`) — a `[keys, values]` pair of parallel vectors/lists.

use crate::error::{owned, Error, Result};
use crate::raw;
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use rayforce_sys as sys;

impl Value {
    /// Build a dict from a keys vector/list and a values vector/list.
    ///
    /// Consumes both arguments (the core takes ownership of each).
    ///
    /// # Errors
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) when the two sides
    /// differ in length, or either is not a vector or a list; the core's `oom`
    /// when it cannot allocate the dict.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn dict(keys: Self, values: Self) -> Result<Self> {
        assert_on_runtime_thread("Value::dict");
        // SAFETY: on the runtime's thread (asserted above); `into_raw` hands
        // over each argument's owned reference, which `ray_dict_new` consumes,
        // and it answers an owned dict or an owned error.
        let d = unsafe { sys::ray_dict_new(keys.into_raw(), values.into_raw()) };
        // SAFETY: `ray_dict_new`'s answer, owned and not yet used, on this
        // thread: what `owned` takes.
        unsafe { owned(d) }
    }

    /// True if this value is a dictionary.
    pub fn is_dict(&self) -> bool {
        self.type_code() == raw::type_id(sys::RAY_DICT)
    }

    /// The keys collection (borrowed view).
    pub fn dict_keys(&self) -> Result<Self> {
        if !self.is_dict() {
            return Err(Error::mismatch("DICT", self.type_code()));
        }
        // SAFETY: `self` is a live dict (checked above) on the runtime's
        // thread; the keys are borrowed from it.
        let keys = unsafe { sys::ray_dict_keys(self.as_ptr()) };
        // SAFETY: never NULL for a live dict, whose producers all store both
        // slots (src/table/dict.c, src/store/serde.c); `keys` lives while
        // `self` does, and `from_borrowed` takes a reference of its own before
        // `self` can go, on the runtime's thread (`self` is a `Value`).
        Ok(unsafe { Self::from_borrowed(keys) })
    }

    /// The values collection (borrowed view).
    pub fn dict_values(&self) -> Result<Self> {
        if !self.is_dict() {
            return Err(Error::mismatch("DICT", self.type_code()));
        }
        // SAFETY: `self` is a live dict (checked above) on the runtime's
        // thread; the values are borrowed from it.
        let vals = unsafe { sys::ray_dict_vals(self.as_ptr()) };
        // SAFETY: never NULL for a live dict, whose producers all store both
        // slots (src/table/dict.c, src/store/serde.c); `vals` lives while
        // `self` does, and `from_borrowed` takes a reference of its own before
        // `self` can go, on the runtime's thread (`self` is a `Value`).
        Ok(unsafe { Self::from_borrowed(vals) })
    }

    /// Number of key/value pairs.
    pub fn dict_len(&self) -> Result<usize> {
        if !self.is_dict() {
            return Err(Error::mismatch("DICT", self.type_code()));
        }
        // SAFETY: `self` is a live dict (checked above) on the runtime's
        // thread; the core borrows it and reads its keys' length.
        Ok(raw::to_usize(unsafe { sys::ray_dict_len(self.as_ptr()) }))
    }

    /// Look up a key, returning the associated value if present.
    pub fn dict_get(&self, key: &Self) -> Result<Option<Self>> {
        if !self.is_dict() {
            return Err(Error::mismatch("DICT", self.type_code()));
        }
        // SAFETY: `self` (a dict, checked above) and `key` are live on the
        // runtime's thread; the core borrows both and answers an owned value,
        // an owned error, or NULL for a missing key.
        let r = unsafe { sys::ray_dict_get(self.as_ptr(), key.as_ptr()) };
        if r.is_null() {
            return Ok(None);
        }
        // SAFETY: `r` is not null, and owned, so live.
        if unsafe { raw::is_err(r) } {
            // SAFETY: an owned error, which `from_obj` takes over and frees.
            return Err(unsafe { Error::from_obj(r) });
        }
        // SAFETY: an owned, non-error value, whose reference the `Value` takes.
        Ok(Some(unsafe { Self::from_owned(r) }))
    }
}
