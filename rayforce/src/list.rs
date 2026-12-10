//! Heterogeneous lists (`RAY_LIST`): `Value<List>`, an ordered sequence of
//! values of any types.
//!
//! `ray_list_append` retains the appended item, so the source `Value` keeps its
//! own reference.

use crate::error::{owned, Error, Result};
use crate::kinds::List;
use crate::runtime::assert_on_runtime_thread;
use crate::value::Value;
use crate::vector::VecIter;
use rayforce_sys as sys;

impl Value<List> {
    /// Build a list from values (each is retained by the list), for the
    /// crate's own builders; `Value::<List>::try_from(items)` for a caller.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot grow the list.
    #[expect(
        clippy::panic,
        reason = "the crate's own expression and query builders have no Result to return; \
                  a failed append is an allocation failure"
    )]
    pub(crate) fn list(items: &[Value]) -> Self {
        Self::try_from(items).unwrap_or_else(|e| panic!("rayforce: {e}"))
    }

    /// An empty list with room for `capacity` values.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the room, as `Vec::with_capacity`
    /// panics.
    #[expect(
        clippy::panic,
        reason = "a constructor has no Result: failing to allocate panics, as Vec's does"
    )]
    pub fn with_capacity(capacity: usize) -> Self {
        Self::try_with_capacity(capacity)
            .unwrap_or_else(|e| panic!("rayforce: failed to allocate list: {e}"))
    }

    /// [`Value::with_capacity`], `Err` with
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom) where that panics: for a
    /// conversion, which answers a `Result`.
    fn try_with_capacity(capacity: usize) -> Result<Self> {
        assert_on_runtime_thread("Value::with_capacity");
        // SAFETY: on the runtime's thread (asserted above); takes a plain
        // capacity, and answers an owned empty list or an owned error.
        let p = unsafe { sys::ray_list_new(crate::raw::capacity_i64(capacity)) };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let l = unsafe { owned(p) }?;
        // SAFETY: not an error, so the list the core made.
        Ok(unsafe { l.into_kind() })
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
    ///
    /// # Errors
    /// The conversion's error, such as [`ErrorCode::Range`](crate::ErrorCode::Range)
    /// for a value the core would read as null; the list is left as it was.
    pub fn push(&mut self, item: impl TryInto<Value, Error: Into<Error>>) -> Result<()> {
        let item: Value = item.try_into().map_err(Into::into)?;
        // SAFETY: `self` (a list) and `item` are live on the runtime's thread.
        // A growing write: it takes `self`'s reference only on success, and
        // retains `item`, which keeps its own.
        let r = unsafe { sys::ray_list_append(self.as_ptr(), item.as_ptr()) };
        // SAFETY: `r` is what that growing write answered for `self`.
        unsafe { self.install_mutation(r, "push") }
    }
}

/// A list of `items`, each retained by the list; the source handles keep
/// their own references.
///
/// # Errors
/// The core's error when it cannot allocate or grow the list, such as
/// [`ErrorCode::Oom`](crate::ErrorCode::Oom).
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<&[Value]> for Value<List> {
    type Error = Error;
    fn try_from(items: &[Value]) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        let mut l = Self::try_with_capacity(items.len())?;
        for item in items {
            // SAFETY: `l` and `item` are live on the runtime's thread
            // (asserted above). A growing write: it takes `l`'s
            // reference only on success, and retains `item`, which keeps its
            // own.
            let r = unsafe { sys::ray_list_append(l.as_ptr(), item.as_ptr()) };
            // SAFETY: `r` is what that growing write answered for `l`.
            unsafe { l.install_mutation(r, "Value<List>::try_from") }?;
        }
        Ok(l)
    }
}

/// A list of `items`, as from a slice of them.
impl TryFrom<Vec<Value>> for Value<List> {
    type Error = Error;
    fn try_from(items: Vec<Value>) -> Result<Self> {
        Self::try_from(items.as_slice())
    }
}

/// A list of `items`, as from a slice of them.
impl<const N: usize> TryFrom<[Value; N]> for Value<List> {
    type Error = Error;
    fn try_from(items: [Value; N]) -> Result<Self> {
        Self::try_from(items.as_slice())
    }
}
