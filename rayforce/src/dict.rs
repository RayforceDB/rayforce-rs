//! Dictionaries (`RAY_DICT`) — a `[keys, values]` pair of parallel vectors/lists.

use crate::error::{check, RayError, Result};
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
    pub fn dict(keys: Self, values: Self) -> Result<Self> {
        assert_on_runtime_thread("Value::dict");
        unsafe {
            let d = sys::ray_dict_new(keys.into_raw(), values.into_raw());
            Ok(Self::from_owned(check(d)?))
        }
    }

    /// True if this value is a dictionary.
    pub fn is_dict(&self) -> bool {
        self.type_code() == raw::type_id(sys::RAY_DICT)
    }

    /// The keys collection (borrowed view).
    pub fn dict_keys(&self) -> Result<Self> {
        if !self.is_dict() {
            return Err(RayError::binding("dict_keys: value is not a dict"));
        }
        unsafe { Ok(Self::from_borrowed(sys::ray_dict_keys(self.as_ptr()))) }
    }

    /// The values collection (borrowed view).
    pub fn dict_values(&self) -> Result<Self> {
        if !self.is_dict() {
            return Err(RayError::binding("dict_values: value is not a dict"));
        }
        unsafe { Ok(Self::from_borrowed(sys::ray_dict_vals(self.as_ptr()))) }
    }

    /// Number of key/value pairs.
    pub fn dict_len(&self) -> Result<usize> {
        if !self.is_dict() {
            return Err(RayError::binding("dict_len: value is not a dict"));
        }
        Ok(unsafe { raw::to_usize(sys::ray_dict_len(self.as_ptr())) })
    }

    /// Look up a key, returning the associated value if present.
    pub fn dict_get(&self, key: &Self) -> Result<Option<Self>> {
        if !self.is_dict() {
            return Err(RayError::binding("dict_get: value is not a dict"));
        }
        unsafe {
            let r = sys::ray_dict_get(self.as_ptr(), key.as_ptr());
            if r.is_null() {
                return Ok(None);
            }
            if raw::is_err(r) {
                return Err(RayError::from_obj(r));
            }
            Ok(Some(Self::from_owned(r)))
        }
    }
}
