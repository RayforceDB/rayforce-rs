//! Dictionaries (`RAY_DICT`): `Value<Dict>`, a `[keys, values]` pair of
//! parallel vectors or lists.

use crate::error::{owned, Error, Result};
use crate::kinds::Dict;
use crate::raw;
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use rayforce_sys as sys;

impl Value<Dict> {
    /// Build a dict from a keys vector or list and a values vector or list,
    /// handles of any kind.
    ///
    /// Consumes both arguments (the core takes ownership of each); a borrowed
    /// handle is cloned first, one reference-count increment.
    ///
    /// # Errors
    /// The conversion's error, such as [`ErrorCode::Range`](crate::ErrorCode::Range)
    /// for a value the core would read as null;
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) when the two sides
    /// differ in length, or either is not a vector or a list; the core's `oom`
    /// when it cannot allocate the dict.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn dict(
        keys: impl TryInto<Value, Error: Into<Error>>,
        values: impl TryInto<Value, Error: Into<Error>>,
    ) -> Result<Self> {
        assert_on_runtime_thread("Value::dict");
        let keys: Value = keys.try_into().map_err(Into::into)?;
        let values: Value = values.try_into().map_err(Into::into)?;
        // SAFETY: on the runtime's thread (asserted above); `into_raw` hands
        // over each argument's owned reference, which `ray_dict_new` consumes,
        // and it answers an owned dict or an owned error.
        let d = unsafe { sys::ray_dict_new(keys.into_raw(), values.into_raw()) };
        // SAFETY: `ray_dict_new`'s answer, owned and not yet used, on this
        // thread: what `owned` takes.
        let d = unsafe { owned(d) }?;
        // SAFETY: past its error, `ray_dict_new` answers a dict.
        Ok(unsafe { d.into_kind() })
    }

    /// The keys, a new reference to the vector or list the dict holds.
    pub fn keys(&self) -> Value {
        // SAFETY: `self` is a live dict on the runtime's thread; the keys are
        // borrowed from it.
        let keys = unsafe { sys::ray_dict_keys(self.as_ptr()) };
        // SAFETY: never NULL for a live dict, whose producers all store both
        // slots (src/table/dict.c, src/store/serde.c); `keys` lives while
        // `self` does, and `from_borrowed` takes a reference of its own before
        // `self` can go, on the runtime's thread (`self` is a `Value`).
        unsafe { Value::from_borrowed(keys) }
    }

    /// The values, a new reference to the vector or list the dict holds.
    pub fn values(&self) -> Value {
        // SAFETY: `self` is a live dict on the runtime's thread; the values
        // are borrowed from it.
        let vals = unsafe { sys::ray_dict_vals(self.as_ptr()) };
        // SAFETY: never NULL for a live dict, whose producers all store both
        // slots (src/table/dict.c, src/store/serde.c); `vals` lives while
        // `self` does, and `from_borrowed` takes a reference of its own before
        // `self` can go, on the runtime's thread (`self` is a `Value`).
        unsafe { Value::from_borrowed(vals) }
    }

    /// Number of key/value pairs.
    pub fn len(&self) -> usize {
        // SAFETY: `self` is a live dict on the runtime's thread; the core
        // borrows it and reads its keys' length.
        raw::to_usize(unsafe { sys::ray_dict_len(self.as_ptr()) })
    }

    /// True if the dict has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value at `key`: `Ok(None)` for a key the dict does not hold, and
    /// an error when the core fails to produce the value.
    pub fn get(&self, key: &Value) -> Result<Option<Value>> {
        // SAFETY: `self` (a dict) and `key` are live on the runtime's thread;
        // the core borrows both and answers an owned value, an owned error, or
        // NULL for a missing key.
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
        Ok(Some(unsafe { Value::from_owned(r) }))
    }
}
