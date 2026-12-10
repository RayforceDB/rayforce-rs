//! Heterogeneous lists (`RAY_LIST`) — ordered sequences of boxed [`Value`]s.
//!
//! Element access is via [`Value::get`] / [`Value::iter`] (shared with vectors).
//! `ray_list_append` retains the appended item, so the source `Value` keeps its
//! own reference.

use crate::error::{owned_or_panic, Error, Result};
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use rayforce_sys as sys;

impl Value {
    /// Build a list from boxed values (each is retained by the list).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn list(items: &[Self]) -> Self {
        assert_on_runtime_thread("Value::list");
        // SAFETY: on the runtime's thread (asserted above); takes a plain
        // capacity, and answers an owned empty list or an owned error.
        let p = unsafe { sys::ray_list_new(crate::raw::to_i64(items.len())) };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let mut l = unsafe { owned_or_panic(p, "allocate list") };
        for item in items {
            // SAFETY: `l` and `item` are live on the runtime's thread. A growing
            // write: it takes `l`'s reference only on success, and retains
            // `item`, which keeps its own.
            let r = unsafe { sys::ray_list_append(l.as_ptr(), item.as_ptr()) };
            // SAFETY: `r` is what that growing write answered for `l`.
            unsafe { l.grow_or_panic(r, "Value::list") };
        }
        l
    }

    /// An empty list with the given capacity.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn empty_list(capacity: i64) -> Self {
        assert_on_runtime_thread("Value::empty_list");
        // SAFETY: on the runtime's thread (asserted above); takes a plain
        // capacity, and answers an owned empty list or an owned error.
        let p = unsafe { sys::ray_list_new(capacity) };
        // SAFETY: the constructor's owned answer, just made on this thread.
        unsafe { owned_or_panic(p, "allocate list") }
    }

    /// True if this value is a heterogeneous list.
    pub fn is_list(&self) -> bool {
        self.type_code() == crate::raw::type_id(sys::RAY_LIST)
    }

    /// Append a boxed value (the list retains it). Copy-on-write move semantics.
    pub fn list_push(&mut self, item: &Self) -> Result<()> {
        if !self.is_list() {
            return Err(Error::mismatch("LIST", self.type_code()));
        }
        // SAFETY: `self` (a list, checked above) and `item` are live on the
        // runtime's thread. A growing write: it takes `self`'s reference only
        // on success, and retains `item`, which keeps its own.
        let r = unsafe { sys::ray_list_append(self.as_ptr(), item.as_ptr()) };
        // SAFETY: `r` is what that growing write answered for `self`.
        unsafe { self.install_mutation(r, "list_push") }
    }
}
