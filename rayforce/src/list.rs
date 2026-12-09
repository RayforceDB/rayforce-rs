//! Heterogeneous lists (`RAY_LIST`) — ordered sequences of boxed [`Value`]s.
//!
//! Element access is via [`Value::get`] / [`Value::iter`] (shared with vectors).
//! `ray_list_append` retains the appended item, so the source `Value` keeps its
//! own reference.

use crate::error::{check, RayError, Result};
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use rayforce_sys as sys;

impl Value {
    /// Build a list from boxed values (each is retained by the list).
    #[expect(
        clippy::panic,
        reason = "allocation failure is unrecoverable: a constructor panics rather than return a null"
    )]
    pub fn list(items: &[Self]) -> Self {
        assert_on_runtime_thread("Value::list");
        unsafe {
            let mut l = match check(sys::ray_list_new(crate::raw::to_i64(items.len()))) {
                Ok(p) => Self::from_owned(p),
                Err(e) => panic!("rayforce: failed to allocate list: {e}"),
            };
            for item in items {
                let r = sys::ray_list_append(l.as_ptr(), item.as_ptr());
                l.grow_or_panic(r, "Value::list");
            }
            l
        }
    }

    /// An empty list with the given capacity.
    #[expect(
        clippy::panic,
        reason = "with no Result to return, a capacity the core refuses, or a failed allocation, panics"
    )]
    pub fn empty_list(capacity: i64) -> Self {
        assert_on_runtime_thread("Value::empty_list");
        unsafe {
            match check(sys::ray_list_new(capacity)) {
                Ok(p) => Self::from_owned(p),
                Err(e) => panic!("rayforce: failed to allocate list: {e}"),
            }
        }
    }

    /// True if this value is a heterogeneous list.
    pub fn is_list(&self) -> bool {
        self.type_code() == crate::raw::type_id(sys::RAY_LIST)
    }

    /// Append a boxed value (the list retains it). Copy-on-write move semantics.
    pub fn list_push(&mut self, item: &Self) -> Result<()> {
        if !self.is_list() {
            return Err(RayError::binding("list_push: value is not a list"));
        }
        unsafe {
            let r = sys::ray_list_append(self.as_ptr(), item.as_ptr());
            self.install_mutation(r, "list_push")
        }
    }
}
