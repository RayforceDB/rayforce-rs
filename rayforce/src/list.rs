//! Heterogeneous lists (`RAY_LIST`): `Value<List>`, an ordered sequence of
//! values of any types.
//!
//! `ray_list_append` retains the appended item, so the source `Value` keeps its
//! own reference.

use crate::error::{owned_kind_or_panic, Result};
use crate::kinds::List;
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use crate::vector::VecIter;
use rayforce_sys as sys;

impl Value<List> {
    /// Build a list from values (each is retained by the list).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn list(items: &[Value]) -> Self {
        let mut l = Self::with_capacity(items.len());
        for item in items {
            // SAFETY: `l` and `item` are live on the runtime's thread
            // (`with_capacity` asserted it). A growing write: it takes `l`'s
            // reference only on success, and retains `item`, which keeps its
            // own.
            let r = unsafe { sys::ray_list_append(l.as_ptr(), item.as_ptr()) };
            // SAFETY: `r` is what that growing write answered for `l`.
            unsafe { l.grow_or_panic(r, "Value::list") };
        }
        l
    }

    /// An empty list with room for `capacity` values.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the room, as `Vec::with_capacity`
    /// panics.
    pub fn with_capacity(capacity: usize) -> Self {
        assert_on_runtime_thread("Value::with_capacity");
        // SAFETY: on the runtime's thread (asserted above); takes a plain
        // capacity, and answers an owned empty list or an owned error.
        let p = unsafe { sys::ray_list_new(crate::raw::capacity_i64(capacity)) };
        // SAFETY: the constructor's owned answer, just made on this thread, a
        // list.
        unsafe { owned_kind_or_panic(p, "allocate list") }
    }

    /// Item count.
    pub fn len(&self) -> usize {
        self.count()
    }

    /// True if the list has no items.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Item `idx`, a new reference to it. Bounds-checked.
    pub fn get(&self, idx: usize) -> Result<Value> {
        self.as_any().element(idx)
    }

    /// Iterate over the items.
    pub fn iter(&self) -> VecIter<'_> {
        VecIter::new(self.as_any(), self.len())
    }

    /// Append a value (the list retains it). Copy-on-write move semantics.
    pub fn push(&mut self, item: impl Into<Value>) -> Result<()> {
        let item = item.into();
        // SAFETY: `self` (a list) and `item` are live on the runtime's thread.
        // A growing write: it takes `self`'s reference only on success, and
        // retains `item`, which keeps its own.
        let r = unsafe { sys::ray_list_append(self.as_ptr(), item.as_ptr()) };
        // SAFETY: `r` is what that growing write answered for `self`.
        unsafe { self.install_mutation(r, "push") }
    }
}
