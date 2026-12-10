//! Heterogeneous lists (`RAY_LIST`): `Value<List>`, an ordered sequence of
//! values of any types.
//!
//! `ray_list_append` retains the appended item, so the source `Value` keeps its
//! own reference.
#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "S12 (documentation audit and 2.0 release): this module's audit \
              re-enables what lib.rs allows; the release removes both"
)]

use crate::error::{owned, Error, Result};
use crate::raw;
use crate::runtime::assert_on_runtime_thread;
use crate::types::kinds::List;
use crate::value::{Value, WithCapacity};
use rayforce_sys as sys;
use std::iter::FusedIterator;

impl Value<List> {
    /// Build a list from values (each is retained by the list), for the
    /// crate's own builders: `Value::<List>::try_from(items)`, shorter.
    ///
    /// # Errors
    /// The core's error, such as [`ErrorCode::Oom`](crate::ErrorCode::Oom),
    /// when it cannot allocate or grow the list.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub(crate) fn list(items: &[Value]) -> Result<Self> {
        Self::try_from(items)
    }

    /// [`WithCapacity::with_capacity`], `Err` with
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

    /// Item count. A nested list counts as one item.
    ///
    /// ```
    /// use rayforce::types::List;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let l: Value<List> = rt.eval("(list 1 (list 2 3))")?.try_into()?;
    ///     assert_eq!(l.len(), 2);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.count()
    }

    /// True if the list has no items.
    ///
    /// ```
    /// use rayforce::types::{List, WithCapacity};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     assert!(Value::<List>::with_capacity(8).is_empty());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Item `idx`, a new handle to it, of unknown kind: the list's own
    /// object, not a copy.
    ///
    /// ```
    /// use rayforce::types::List;
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let l: Value<List> = rt.eval("(list 1 'a)")?.try_into()?;
    ///     assert_eq!(i64::try_from(&l.get(0)?)?, 1);
    ///     assert_eq!(l.get(2).unwrap_err().code(), ErrorCode::Range);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) past the end.
    pub fn get(&self, idx: usize) -> Result<Value> {
        self.as_any().element(idx)
    }

    /// Item `idx`, a new reference to it.
    ///
    /// # Panics
    ///
    /// Past the end; the crate's iterator never asks for one.
    fn item(&self, idx: usize) -> Value {
        assert!(idx < self.len(), "list item {idx} past the end");
        // SAFETY: `self` is a live list, which the core borrows; `idx` is
        // below its length (asserted above), so the answer is not NULL.
        let e = unsafe { sys::ray_list_get(self.as_ptr(), raw::to_i64(idx)) };
        // SAFETY: `e` is the list's own reference to a live item, valid while
        // `self` holds it; the new `Value` takes one of its own, on the
        // runtime's thread (`self` is a `Value`).
        unsafe { Value::from_borrowed(e) }
    }

    /// The items, each a new handle, front to back or back to front.
    ///
    /// ```
    /// use rayforce::types::List;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let l: Value<List> = rt.eval("(list 1 2.5 'a)")?.try_into()?;
    ///     let shown: Vec<String> = l.iter().map(|v| v.to_string()).collect();
    ///     assert_eq!(shown, ["1", "2.5", "a"]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn iter(&self) -> ListIter<'_> {
        ListIter {
            list: self,
            front: 0,
            back: self.len(),
        }
    }

    /// Append anything that converts into a value, by [the argument
    /// rule](Value#the-argument-rule). The list takes a reference of its own,
    /// so a handle passed by reference stays valid. A list another handle
    /// shares is copied first, so the write reaches this value alone.
    ///
    /// ```
    /// use rayforce::text::string;
    /// use rayforce::types::{List, Vector, WithCapacity, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let mut l = Value::<List>::with_capacity(3);
    ///     let xs = Value::<Vector<I64>>::try_from([1i64, 2])?;
    ///     l.push(&xs)?;
    ///     l.push(string("note"))?;
    ///     l.push(true)?;
    ///     assert_eq!(l.len(), 3);
    ///     assert_eq!(xs.len(), 2);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The conversion's error, such as [`ErrorCode::Range`](crate::ErrorCode::Range)
    /// for a value the core would read as null; the core's error, such as
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom), when it cannot grow the
    /// list. Either way the list is left as it was.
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

/// An empty list with room for `capacity` values.
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::{List, WithCapacity};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let mut row = Value::<List>::with_capacity(2);
///     row.push(1)?;
///     row.push(sym("AAPL"))?;
///     assert_eq!(row.to_string(), "(1 AAPL)");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
/// and when the core cannot allocate the room, as `Vec::with_capacity`
/// panics.
impl WithCapacity for Value<List> {
    #[expect(
        clippy::panic,
        reason = "a constructor has no Result: failing to allocate panics, as Vec's does"
    )]
    fn with_capacity(capacity: usize) -> Self {
        Self::try_with_capacity(capacity)
            .unwrap_or_else(|e| panic!("rayforce: failed to allocate list: {e}"))
    }
}

/// A list of `items`, each retained by the list; the source handles keep
/// their own references.
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::List;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let items = [Value::try_from(1)?, Value::try_from(sym("a"))?];
///     let l = Value::<List>::try_from(&items[..])?;
///     assert_eq!(l.to_string(), "(1 a)");
///     Ok(())
/// })
/// # .unwrap();
/// ```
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
///
/// # Errors
///
/// As from a slice, `Value::<List>::try_from(&items[..])`.
///
/// # Panics
///
/// As from a slice, `Value::<List>::try_from(&items[..])`.
impl TryFrom<Vec<Value>> for Value<List> {
    type Error = Error;
    fn try_from(items: Vec<Value>) -> Result<Self> {
        Self::try_from(items.as_slice())
    }
}

/// A list of `items`, as from a slice of them.
///
/// # Errors
///
/// As from a slice, `Value::<List>::try_from(&items[..])`.
///
/// # Panics
///
/// As from a slice, `Value::<List>::try_from(&items[..])`.
impl<const N: usize> TryFrom<[Value; N]> for Value<List> {
    type Error = Error;
    fn try_from(items: [Value; N]) -> Result<Self> {
        Self::try_from(items.as_slice())
    }
}

/// The items of a [`Value<List>`], each a new reference: `for item in &list`.
#[derive(Debug, Clone)]
pub struct ListIter<'a> {
    list: &'a Value<List>,
    front: usize,
    back: usize,
}

impl Iterator for ListIter<'_> {
    type Item = Value;
    fn next(&mut self) -> Option<Value> {
        if self.front == self.back {
            return None;
        }
        let item = self.list.item(self.front);
        self.front += 1;
        Some(item)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.back - self.front;
        (n, Some(n))
    }
}

impl DoubleEndedIterator for ListIter<'_> {
    fn next_back(&mut self) -> Option<Value> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some(self.list.item(self.back))
    }
}

impl ExactSizeIterator for ListIter<'_> {}
impl FusedIterator for ListIter<'_> {}

impl<'a> IntoIterator for &'a Value<List> {
    type Item = Value;
    type IntoIter = ListIter<'a>;
    fn into_iter(self) -> ListIter<'a> {
        self.iter()
    }
}
