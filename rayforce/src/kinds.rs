//! The kinds a [`Value`] carries in its type, and the conversions between
//! them.
//!
//! A kind is a zero-sized marker in `Value<K>`'s parameter: every handle is
//! the same one pointer, and the kind costs nothing at run time. [`TryFrom`]
//! narrows a [`Value`] of unknown kind to a typed one, checking the engine's
//! type once; [`Value::downcast_ref`] does the same for a borrow, answering
//! `None` on a miss; `From` and [`Value::as_any`] widen back.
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

use crate::error::{Error, ErrorCode, Result};
use crate::types::Type;
use crate::value::Value;
use crate::vector::VecElem;
use std::marker::PhantomData;

pub(crate) mod sealed {
    use crate::error::Error;
    use crate::value::Value;
    use std::fmt;

    pub trait Sealed {
        /// The handle's type as a user writes it, `Value<Table>`, for
        /// `Debug`.
        fn write_handle(f: &mut fmt::Formatter<'_>) -> fmt::Result;

        /// The kind's name where a narrowing that fails names what it
        /// expected, in the core's spelling.
        const NAME: &'static str;

        /// Whether `v` is an object of this kind.
        fn holds(v: &Value) -> bool;

        /// The error for a `v` that is not of this kind.
        fn refusal(v: &Value) -> Error {
            Error::mismatch(Self::NAME, v.ty())
        }
    }
}

/// A kind a [`Value`] can carry: [`Any`], or one of the [`Typed`] kinds.
/// Sealed: the crate defines every kind.
pub trait Kind: sealed::Sealed {}

/// Every [`Kind`] but [`Any`]: a kind a value is checked against once, when
/// it is narrowed. Sealed.
pub trait Typed: Kind {}

/// The kind of a value whose kind is not known: an eval result, an IPC
/// reply, a Native handler's arguments. `Value` alone is `Value<Any>`.
///
/// What is true of every engine object lives here: its [`Type`]
/// ([`Value::ty`]), [`Value::is_null`], printing and serializing. Narrow it
/// with [`TryFrom`], or try one kind with [`Value::downcast_ref`]. Nothing on
/// it can fail because of its kind, so it has no `len()`:
///
/// ```compile_fail
/// # rayforce::Runtime::scope(|rt| {
/// let n = rt.eval("[1 2 3]")?.len();
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control — `compile_fail` passes on *any* build failure:
/// ```
/// # use rayforce::{Value, Vector, I64};
/// # rayforce::Runtime::scope(|rt| {
/// let v: Value<Vector<I64>> = rt.eval("[1 2 3]")?.try_into()?;
/// let n = v.len();
/// # Ok(())
/// # }).unwrap();
/// ```
///
/// A kind marker has a private field, so only the crate makes one; markers
/// appear in type position alone:
///
/// ```compile_fail
/// let _ = rayforce::Table(());
/// ```
/// Control:
/// ```
/// let _: Option<rayforce::Table> = None;
/// ```
#[derive(Debug)]
pub struct Any(());

/// The kind of a table: `Value<Table>`. Its methods are on
/// [`Value<Table>`](Value#impl-Value%3CTable%3E), and only there:
///
/// ```compile_fail
/// # use rayforce::{Dict, Value};
/// # rayforce::Runtime::scope(|rt| {
/// let d: Value<Dict> = rt.eval("(dict [a] (list 1))")?.try_into()?;
/// let rows = d.nrows();
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control — `compile_fail` passes on *any* build failure:
/// ```
/// # use rayforce::{Table, Value};
/// # rayforce::Runtime::scope(|rt| {
/// let t: Value<Table> = rt.eval("(table [a] (list [1 2]))")?.try_into()?;
/// let rows = t.nrows();
/// # Ok(())
/// # }).unwrap();
/// ```
#[derive(Debug)]
pub struct Table(());

/// The kind of a dict: `Value<Dict>`. Its methods are on
/// [`Value<Dict>`](Value#impl-Value%3CDict%3E).
#[derive(Debug)]
pub struct Dict(());

/// The kind of a list of values of any types: `Value<List>`. Its methods are
/// on [`Value<List>`](Value#impl-Value%3CList%3E).
#[derive(Debug)]
pub struct List(());

/// The kind of a function written in Rayfall: `Value<Lambda>`. Its methods
/// are on [`Value<Lambda>`](Value#impl-Value%3CLambda%3E).
///
/// Its name leaves the prelude's `Fn` trait alone, and the crate has no
/// `Fn`:
///
/// ```compile_fail
/// use rayforce::Fn;
/// ```
/// Control — an `Fn` bound beside the import compiles:
/// ```
/// use rayforce::Lambda;
/// fn twice<F: Fn() -> i64>(f: F) -> i64 {
///     f() + f()
/// }
/// assert_eq!(twice(|| 1), 2);
/// let _: Option<Lambda> = None;
/// ```
#[derive(Debug)]
pub struct Lambda(());

/// The kind of a homogeneous vector of `E`s: `Value<Vector<I64>>`. Its
/// methods are on [`Value<Vector<E>>`](Value#impl-Value%3CVector%3CE%3E%3E).
#[derive(Debug)]
pub struct Vector<E>(PhantomData<fn() -> E>);

impl sealed::Sealed for Any {
    const NAME: &'static str = "any value";
    fn write_handle(f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Value")
    }
    fn holds(_: &Value) -> bool {
        true
    }
}
impl Kind for Any {}

/// A named kind whose check is its [`Type`].
macro_rules! kind_of_type {
    ($($kind:ty => $ty:expr),+ $(,)?) => {$(
        impl sealed::Sealed for $kind {
            const NAME: &'static str = $ty.name();
            fn write_handle(f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!("Value<", stringify!($kind), ">"))
            }
            fn holds(v: &Value) -> bool {
                v.ty() == $ty
            }
        }
        impl Kind for $kind {}
        impl Typed for $kind {}
    )+};
}
kind_of_type!(Table => Type::Table, Dict => Type::Dict, Lambda => Type::Lambda);

/// A list, but not a q keyed table, which is a list of its own kind.
impl sealed::Sealed for List {
    const NAME: &'static str = Type::List.name();
    fn write_handle(f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Value<List>")
    }
    fn holds(v: &Value) -> bool {
        v.ty() == Type::List && !crate::q::is_keyed_table(v)
    }
    fn refusal(v: &Value) -> Error {
        if crate::q::is_keyed_table(v) {
            // A literal, not `Self::NAME` formatted in: a refusal allocates
            // nothing (tests/mismatch_alloc.rs).
            return Error::msg(ErrorCode::Type, "expected LIST, found keyed table");
        }
        Error::mismatch(Self::NAME, v.ty())
    }
}
impl Kind for List {}
impl Typed for List {}

impl<E: VecElem> sealed::Sealed for Vector<E> {
    const NAME: &'static str = Type::Vector(E::ELEM).name();
    fn write_handle(f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Value<Vector<{}>>", E::MARKER)
    }
    fn holds(v: &Value) -> bool {
        v.ty() == Type::Vector(E::ELEM)
    }
}
impl<E: VecElem> Kind for Vector<E> {}
impl<E: VecElem> Typed for Vector<E> {}

// Every handle is the one pointer `Value` is.
const _: () = {
    use std::mem::size_of;
    let one = size_of::<*mut ()>();
    assert!(size_of::<Value>() == one);
    assert!(size_of::<Value<Table>>() == one);
    assert!(size_of::<Value<Dict>>() == one);
    assert!(size_of::<Value<List>>() == one);
    assert!(size_of::<Value<Lambda>>() == one);
    assert!(size_of::<Value<Vector<crate::I64>>>() == one);
    assert!(size_of::<Value<Vector<crate::Sym>>>() == one);
    assert!(size_of::<Value<crate::q::KeyedTable>>() == one);
};

impl Value {
    /// This value as a `&Value<K>` when it is of kind `K`, `None` when it is
    /// not: the borrowed form of narrowing, for trying kinds in an `if let`
    /// ladder over a value whose kind is unknown, as `std::any::Any`'s
    /// `downcast_ref` is. The untyped null is of no kind.
    ///
    /// ```
    /// use rayforce::{Dict, List, Runtime};
    ///
    /// Runtime::scope(|rt| {
    ///     let reply = rt.eval("(list 1 2)")?;
    ///     if let Some(d) = reply.downcast_ref::<Dict>() {
    ///         println!("{} keys", d.len());
    ///     } else if let Some(l) = reply.downcast_ref::<List>() {
    ///         println!("{} items", l.len());
    ///     }
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// It exists on a value of unknown kind alone; a typed handle widens
    /// first, with [`as_any`](Value::as_any):
    ///
    /// ```compile_fail
    /// # use rayforce::{Dict, List, Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let d: Value<Dict> = rt.eval("(dict [a] (list 1))")?.try_into()?;
    /// let _ = d.downcast_ref::<List>();
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// # use rayforce::{Dict, List, Runtime, Value};
    /// # Runtime::scope(|rt| {
    /// let d: Value<Dict> = rt.eval("(dict [a] (list 1))")?.try_into()?;
    /// let _ = d.as_any().downcast_ref::<List>();
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    #[must_use]
    pub fn downcast_ref<K: Typed>(&self) -> Option<&Value<K>> {
        // SAFETY: `K::holds` checked the object is of kind `K`.
        K::holds(self).then(|| unsafe { self.cast_ref() })
    }

    /// The length `Debug` shows: a vector's or list's element count, a dict's
    /// entry count, a table's row count; none for anything else.
    pub(crate) fn debug_len(&self) -> Option<usize> {
        match self.ty() {
            Type::Vector(_) | Type::List => Some(self.count()),
            Type::Dict => self.downcast_ref::<Dict>().map(Value::<Dict>::len),
            Type::Table => self.downcast_ref::<Table>().map(Value::<Table>::len),
            _ => None,
        }
    }

    /// Narrow to `K`: this handle, or `K`'s refusal.
    fn narrow<K: Typed>(self) -> Result<Value<K>> {
        if K::holds(&self) {
            // SAFETY: `K::holds` checked the object is of kind `K`.
            Ok(unsafe { self.into_kind() })
        } else {
            Err(K::refusal(&self))
        }
    }

    /// [`Value::narrow`] for a borrow.
    fn narrow_ref<K: Typed>(&self) -> Result<&Value<K>> {
        self.downcast_ref().ok_or_else(|| K::refusal(self))
    }
}

impl<K: Typed> Value<K> {
    /// Widen to a value of unknown kind, for a function that takes any value.
    /// `Value::from(typed)` does the same where the compiler can infer `K`,
    /// which it cannot in expression position. The handle is passed on, with
    /// no reference-count change.
    ///
    /// ```
    /// use rayforce::{Runtime, Value, Vector, I64};
    ///
    /// Runtime::scope(|_rt| {
    ///     let xs = Value::<Vector<I64>>::try_from([1i64, 2])?;
    ///     let row: Vec<Value> = vec![xs.into_any(), Value::try_from(3)?];
    ///     assert_eq!(row[0].to_string(), "[1 2]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn into_any(self) -> Value {
        // SAFETY: every object is of kind `Any`.
        unsafe { self.into_kind() }
    }
}

/// Widen a typed handle to a value of unknown kind.
impl<K: Typed> From<Value<K>> for Value {
    fn from(v: Value<K>) -> Self {
        v.into_any()
    }
}

/// A new handle to the same object, of unknown kind: one reference-count
/// increment.
impl<K: Kind> From<&Value<K>> for Value {
    fn from(v: &Value<K>) -> Self {
        v.as_any().clone()
    }
}

/// Narrowing into each named kind: `Value<Dict>::try_from(value)` and its
/// borrowed form, checking the engine's type once.
///
/// One impl per kind, not a blanket `impl<K: Typed>`: Rust 1.83, the minimum,
/// rejects the blanket impl (E0119); 1.96.1 accepts it. The rust-version
/// checklist (docs/specs/v2/rust-version-checklist.md) collapses this macro
/// into it once the minimum moves.
macro_rules! narrowing {
    ($($kind:ty),+ $(,)?) => {$(
        /// The handle, narrowed after one check of the engine's type.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Type`] when the value is of another kind, naming
        /// what was expected and what was found: `expected TABLE, found DICT`.
        impl TryFrom<Value> for Value<$kind> {
            type Error = Error;
            fn try_from(v: Value) -> Result<Self> {
                v.narrow()
            }
        }
        /// The borrow, narrowed after one check of the engine's type.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Type`] when the value is of another kind, naming
        /// what was expected and what was found.
        impl<'a> TryFrom<&'a Value> for &'a Value<$kind> {
            type Error = Error;
            fn try_from(v: &'a Value) -> Result<Self> {
                v.narrow_ref()
            }
        }
    )+};
}
narrowing!(Table, Dict, List, Lambda, crate::q::KeyedTable);

/// Narrowing into a vector. The core answers an empty untyped list where a
/// typed vector is expected, so an empty list narrows into an empty vector
/// of `E`s, a new one; the borrowed form cannot, as no typed object exists,
/// and refuses it. Unlike every other narrowing, which keeps the handle, this
/// one answers a different object: `Value::ptr_eq` with the list is false,
/// and a write to the vector does not reach another holder of the list.
///
/// ```
/// use rayforce::{Runtime, Value, Vector, I64};
///
/// Runtime::scope(|rt| {
///     let xs: Value<Vector<I64>> = rt.eval("[1 2 3]")?.try_into()?;
///     assert_eq!(xs.len(), 3);
///     let none: Value<Vector<I64>> = rt.eval("(list)")?.try_into()?;
///     assert!(none.is_empty());
///     assert!(Value::<Vector<I64>>::try_from(rt.eval("1.5")?).is_err());
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Errors
///
/// [`ErrorCode::Type`] when the value is not a vector of `E`s nor an empty
/// list, naming what was expected and what was found: `expected I64, found
/// f64`. [`ErrorCode::Oom`] when the empty vector cannot be allocated.
impl<E: VecElem> TryFrom<Value> for Value<Vector<E>> {
    type Error = Error;
    fn try_from(v: Value) -> Result<Self> {
        if v.ty() == Type::List && v.len_raw() == 0 {
            return Self::try_empty();
        }
        v.narrow()
    }
}

/// The borrow, narrowed after one check of the engine's type. An empty list
/// is refused, as no vector of `E`s exists to lend.
///
/// # Errors
///
/// [`ErrorCode::Type`] when the value is not a vector of `E`s.
impl<'a, E: VecElem> TryFrom<&'a Value> for &'a Value<Vector<E>> {
    type Error = Error;
    fn try_from(v: &'a Value) -> Result<Self> {
        v.narrow_ref()
    }
}

// Miri cannot run the core, so the reference casts run over an object header
// boxed here. The handle is never dropped, so the core never releases it; the
// test frees the box itself.
#[cfg(all(test, miri))]
mod miri {
    use super::*;
    use rayforce_sys as sys;
    use std::mem::ManuallyDrop;

    /// A zeroed header of type `t`, as the core's allocator leaves one.
    fn fake(t: u32) -> *mut sys::ray_t {
        // SAFETY: `ray_t` is a union of integers and pointers, for which all
        // zero bytes are valid.
        let p = Box::into_raw(Box::new(unsafe { std::mem::zeroed::<sys::ray_t>() }));
        // SAFETY: `p` is a live allocation this test alone holds.
        unsafe { crate::raw::set_type(p, crate::raw::type_id(t)) };
        p
    }

    #[test]
    fn downcast_ref_and_as_any_cast_a_borrowed_handle() {
        let p = fake(sys::RAY_DICT);
        // SAFETY: `from_owned` wants a core object carrying a reference. `p`
        // is only a header, which serves: the handle is never dropped, so no
        // release reaches the core, and the test reads the header alone (its
        // type), through no core call.
        let v = ManuallyDrop::new(unsafe { Value::from_owned(p) });
        let d: &Value<Dict> = v.downcast_ref().expect("a dict");
        assert!(v.downcast_ref::<List>().is_none());
        assert!(Value::ptr_eq(d.as_any(), &v));
        assert_eq!(d.as_any().ty(), Type::Dict);
        let narrowed: &Value<Dict> = (&*v).try_into().expect("a dict");
        assert!(Value::ptr_eq(narrowed.as_any(), &v));
        // SAFETY: `p` came from `Box::into_raw`, and the handle, not used
        // again and never dropped, does not free it, so it is freed once.
        drop(unsafe { Box::from_raw(p) });
    }
}
