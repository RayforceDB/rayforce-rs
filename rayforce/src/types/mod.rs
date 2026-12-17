//! What a [`Value`](crate::Value) holds: its kind, its element types, and
//! the engine's types by name.
//!
//! - The kinds a handle names in its type: [`Any`], [`Table`], [`Dict`],
//!   [`List`], [`Lambda`] and [`Vector<E>`](Vector), with the traits
//!   [`Kind`] and [`Typed`].
//! - The element types of a vector, the core's values with their null:
//!   [`B8`], [`U8`], [`I16`], [`I32`], [`I64`], [`F32`], [`F64`], [`Date`],
//!   [`Time`], [`Timestamp`], [`Timespan`] and [`Guid`], all [`FixedElem`],
//!   and the text markers [`Sym`] and [`Str`]; [`VecElem`] covers the
//!   fourteen. The text itself is in [`text`](crate::text).
//! - [`Type`] and [`Elem`], the engine's types, by name rather than by code.
//! - The iterators [`VectorIter`], [`ListIter`] and [`DictIter`], the
//!   arguments of a lambda call, [`IntoArgs`], and [`WithCapacity`].
//!
//! # Reading one element with `get`
//!
//! Every `get` answers `None` past the end, or for a key the dict lacks, as
//! [`slice::get`] does. A `Result` around it is there only where the core
//! can fail to make the answer, and a text vector's inner `Option` is its
//! null.
//!
//! | `get` on | answers | past the end | the other layers |
//! |---|---|---|---|
//! | `Value<Vector<E>>`, `E` fixed-width | `Option<E>` | `None` | none: a null element is `Some(I64::NULL)` and the like, which `I64::get` reads as `None` |
//! | `Value<Vector<Sym>>`, `Value<Vector<Str>>` | `Result<Option<Option<TextBuf>>>` | `Ok(None)` | `Err` when the core cannot make a symbol's text ([`Oom`](crate::ErrorCode::Oom)) or a string's bytes have no pool ([`Corrupt`](crate::ErrorCode::Corrupt)); `Ok(Some(None))` for the empty value, the core's null |
//! | `Value<List>` | `Option<Value>` | `None` | none: the list hands out its own item |
//! | `Value<Dict>`, by key | `Result<Option<Value>>` | `Ok(None)` for a missing key | `Err` when the core cannot make the value, such as [`Oom`](crate::ErrorCode::Oom) |

// Crate-visible only for what other modules implement or call and no
// public path gives: the sealed traits, `Lambdas` and `bulk!`.
pub(crate) mod convert;
mod dict;
mod elem;
pub(crate) mod kinds;
pub(crate) mod lambda;
mod list;
mod scalars;
pub(crate) mod table;
pub(crate) mod vector;

pub use crate::value::WithCapacity;
pub use dict::DictIter;
pub use kinds::{Any, Dict, Kind, Lambda, List, Table, Typed, Vector};
pub use lambda::IntoArgs;
pub use list::ListIter;
pub use vector::{
    CellsIter, Date, FixedElem, Guid, Str, Sym, Time, Timespan, Timestamp, VecElem, VectorIter, B8,
    F32, F64, I16, I32, I64, U8,
};

use crate::raw::type_id;
use rayforce_sys as sys;
use std::fmt;

/// The element type of an atom or a vector, by the core's name: `B8`, not
/// `Bool`.
///
/// It names the type where a function takes one, such as
/// [`Value::typed_null`](crate::Value::typed_null). The core adds types, so a
/// `match` on this outside the crate needs a `_` arm.
///
/// ```
/// use rayforce::types::{Elem, Type};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let missing = Value::typed_null(Elem::Date)?;
///     assert_eq!(missing.ty(), Type::Atom(Elem::Date));
///     assert_eq!(missing.to_string(), "0Nd");
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Elem {
    /// Boolean.
    B8,
    /// Unsigned byte.
    U8,
    /// 16-bit integer.
    I16,
    /// 32-bit integer.
    I32,
    /// 64-bit integer.
    I64,
    /// 32-bit float.
    F32,
    /// 64-bit float.
    F64,
    /// Days since 2000-01-01.
    Date,
    /// Milliseconds since midnight.
    Time,
    /// Nanoseconds since 2000-01-01.
    Timestamp,
    /// Signed nanosecond duration.
    Timespan,
    /// 16-byte GUID.
    Guid,
    /// Interned symbol.
    Sym,
    /// String.
    Str,
}

// `ALL` lists the element types in declaration order, so each once.
const _: () = {
    let mut i = 0;
    while i < Elem::ALL.len() {
        assert!(Elem::ALL[i] as usize == i);
        i += 1;
    }
};
assert_send_sync!(Elem, Type);

impl Elem {
    /// How many element types there are. The match is exhaustive, so a new
    /// one does not compile until it is named here, beside the count to raise
    /// with it; `ALL`'s length is this count. Named without the count raised,
    /// a type appended last would still be left out of `ALL`.
    const COUNT: usize = match Self::B8 {
        Self::B8
        | Self::U8
        | Self::I16
        | Self::I32
        | Self::I64
        | Self::F32
        | Self::F64
        | Self::Date
        | Self::Time
        | Self::Timestamp
        | Self::Timespan
        | Self::Guid
        | Self::Sym
        | Self::Str => 14,
    };

    /// Every element type, in declaration order: the check before this impl
    /// holds each entry to its place, so none is listed twice or left out.
    const ALL: [Self; Self::COUNT] = [
        Self::B8,
        Self::U8,
        Self::I16,
        Self::I32,
        Self::I64,
        Self::F32,
        Self::F64,
        Self::Date,
        Self::Time,
        Self::Timestamp,
        Self::Timespan,
        Self::Guid,
        Self::Sym,
        Self::Str,
    ];

    /// The core's code for a vector of this type; an atom's is its negation.
    pub(crate) const fn code(self) -> i8 {
        type_id(match self {
            Self::B8 => sys::RAY_BOOL,
            Self::U8 => sys::RAY_U8,
            Self::I16 => sys::RAY_I16,
            Self::I32 => sys::RAY_I32,
            Self::I64 => sys::RAY_I64,
            Self::F32 => sys::RAY_F32,
            Self::F64 => sys::RAY_F64,
            Self::Date => sys::RAY_DATE,
            Self::Time => sys::RAY_TIME,
            Self::Timestamp => sys::RAY_TIMESTAMP,
            Self::Timespan => sys::RAY_TIMESPAN,
            Self::Guid => sys::RAY_GUID,
            Self::Sym => sys::RAY_SYM,
            Self::Str => sys::RAY_STR,
        })
    }

    /// The element type whose vector code is `code`.
    fn of_vector_code(code: i8) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    /// The core's names for an atom and a vector of this type.
    const fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::B8 => ("b8", "B8"),
            Self::U8 => ("u8", "U8"),
            Self::I16 => ("i16", "I16"),
            Self::I32 => ("i32", "I32"),
            Self::I64 => ("i64", "I64"),
            Self::F32 => ("f32", "F32"),
            Self::F64 => ("f64", "F64"),
            Self::Date => ("date", "DATE"),
            Self::Time => ("time", "TIME"),
            Self::Timestamp => ("timestamp", "TIMESTAMP"),
            Self::Timespan => ("timespan", "TIMESPAN"),
            Self::Guid => ("guid", "GUID"),
            Self::Sym => ("sym", "SYM"),
            Self::Str => ("str", "STR"),
        }
    }
}

/// The engine's type of a value, as [`Value::ty`](crate::Value::ty) answers
/// it. An atom and a vector of one element type are different answers.
///
/// It prints in the core's own spelling, the name the core's `type` builtin
/// reports: lower case for an atom (`i64`), upper case for a vector (`I64`).
///
/// ```
/// use rayforce::types::{Elem, Type};
/// use rayforce::Runtime;
///
/// Runtime::scope(|rt| {
///     let xs = rt.eval("[1 2 3]")?;
///     assert_eq!(xs.ty(), Type::Vector(Elem::I64));
///     assert_eq!(xs.ty().to_string(), "I64");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// The core adds types, so a `match` on this outside the crate needs a `_`
/// arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Type {
    /// A single value of an element type.
    Atom(Elem),
    /// A homogeneous vector of an element type.
    Vector(Elem),
    /// A list of values of any types.
    List,
    /// A dict.
    Dict,
    /// A table.
    Table,
    /// A user-defined function.
    Lambda,
    /// The untyped null singleton, which the core returns for a missing value
    /// whose type it does not know. Prints as `null`.
    Null,
    /// A type the crate does not model: a builtin, a lazy value, a parted
    /// column, the accelerator index, or one the core adds later. Prints as
    /// `?`, the core's name for a type it does not know.
    Other,
}

impl Type {
    /// The type the core's type code `code` names.
    pub(crate) fn of_code(code: i8) -> Self {
        match u32::try_from(code) {
            Ok(sys::RAY_LIST) => Self::List,
            Ok(sys::RAY_DICT) => Self::Dict,
            Ok(sys::RAY_TABLE) => Self::Table,
            Ok(sys::RAY_LAMBDA) => Self::Lambda,
            Ok(sys::RAY_NULL) => Self::Null,
            Ok(_) => Elem::of_vector_code(code).map_or(Self::Other, Self::Vector),
            Err(_) => code
                .checked_neg()
                .and_then(Elem::of_vector_code)
                .map_or(Self::Other, Self::Atom),
        }
    }

    /// The core's spelling of this type, as its `type` builtin reports it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Atom(e) => e.names().0,
            Self::Vector(e) => e.names().1,
            Self::List => "LIST",
            Self::Dict => "DICT",
            Self::Table => "TABLE",
            Self::Lambda => "LAMBDA",
            Self::Null => "null",
            Self::Other => "?",
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    // The names are copies of the core's, so a test holds them to it: every
    // code `Type` models prints as `ray_type_name` (src/lang/format.c) names
    // it. The null singleton's `null` is the `type` builtin's, which
    // tests/it/types/mod.rs checks.
    #[test]
    fn type_names_are_the_cores() {
        for t in i8::MIN..=i8::MAX {
            let ty = Type::of_code(t);
            if matches!(ty, Type::Null | Type::Other) {
                continue;
            }
            // SAFETY: takes any code, and answers a NUL-terminated name.
            let name = unsafe { sys::unstable::ray_type_name(t) };
            // SAFETY: a code `Type` models is no parted column's, so the name
            // is static.
            let core = unsafe { CStr::from_ptr(name) }.to_str().unwrap();
            assert_eq!(ty.name(), core, "type {t}");
        }
    }
}
