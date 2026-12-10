//! Conversions between native Rust types, the element newtypes and
//! [`Value`], through the std traits: `From` and `TryFrom`, and their `Into`
//! and `TryInto` twins.
//!
//! Into a value: every element newtype ([`I64`], [`Date`], ...) with `From`,
//! its null included; `i64` and `f64` with `TryFrom`, refusing the bits the
//! core reads as its null; `bool` and [`Str`] (a string atom) with `From`; a
//! `Vec`, array or slice of newtypes or of `bool` with `From`, and of `i64`
//! or `f64` with `TryFrom`. No bare `&str` or `String` converts:
//! [`Value::sym`] and [`Value::string`] say which text type is meant. Out of
//! a value: `TryFrom<&Value>` into each newtype, null included, and into the
//! native numbers and their `Option`s, which never show a reserved value.

use crate::error::{owned, Error, ErrorCode, Result};
use crate::kinds::Vector;
use crate::runtime::assert_on_runtime_thread;
use crate::types::{Elem, Type};
use crate::value::Value;
use crate::vector::sealed::Sealed;
use crate::vector::{
    Date, FixedElem, Guid, Time, Timespan, Timestamp, B8, F32, F64, I16, I32, I64, U8,
};
use rayforce_sys as sys;

/// Wrapper that converts a string into a **string atom** (`-RAY_STR`) with
/// `From`, where no bare `&str` converts.
///
/// `Str` alone, `Str<String>`, is also the element marker of a string
/// vector: `Value<Vector<Str>>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Str<S: AsRef<str> = String>(pub S);

// ---- std conversions ----

/// A native number with a reserved value the core reads as its null, and the
/// element newtype it converts into.
trait Native: Copy {
    /// The newtype, laid out as this native (`#[repr(transparent)]`).
    type Elem: FixedElem;
    /// The reserved value as the refusal names it.
    const VALUE: &'static str;
    fn is_reserved(self) -> bool;
}
impl Native for i64 {
    type Elem = I64;
    const VALUE: &'static str = "i64::MIN";
    fn is_reserved(self) -> bool {
        self == Self::MIN
    }
}
impl Native for f64 {
    type Elem = F64;
    const VALUE: &'static str = "NaN";
    fn is_reserved(self) -> bool {
        self.is_nan()
    }
}

/// A vector of `xs`, or the refusal naming the first element the core would
/// read as null. One scan, then one copy; `Err` with [`ErrorCode::Oom`] when
/// the core cannot allocate it.
fn checked_vec<T: Native>(xs: &[T]) -> Result<Value<Vector<T::Elem>>> {
    assert_on_runtime_thread("Value::try_from");
    if let Some(i) = xs.iter().position(|x| x.is_reserved()) {
        let ty = <T::Elem as Sealed>::MARKER;
        return Err(Error::msg(
            ErrorCode::Range,
            format!(
                "{} at index {i} is the core's {ty} null; write {ty}::NULL to store a null",
                T::VALUE,
            ),
        ));
    }
    // SAFETY: `T::Elem` is `#[repr(transparent)]` over `T`, so the same
    // memory is `xs.len()` valid elements, borrowed for as long as `xs`.
    let elems = unsafe { std::slice::from_raw_parts(xs.as_ptr().cast::<T::Elem>(), xs.len()) };
    Value::<Vector<T::Elem>>::try_from_elems(elems)
}

/// A vector of `xs`, each `true` or `false` as the core's byte.
fn bool_vec(xs: &[bool]) -> Value<Vector<B8>> {
    // SAFETY: a `bool` is one byte holding 0 or 1, and `B8` is
    // `#[repr(transparent)]` over a byte that takes any value, so the same
    // memory is `xs.len()` valid elements, borrowed for as long as `xs`.
    let elems = unsafe { std::slice::from_raw_parts(xs.as_ptr().cast::<B8>(), xs.len()) };
    Value::<Vector<B8>>::from_elems(elems)
}

impl Value {
    /// An atom of `e`, its null as the core's typed null; `Err` with
    /// [`ErrorCode::Oom`] when the core cannot allocate it.
    fn try_atom<E: FixedElem>(e: E) -> Result<Self> {
        assert_on_runtime_thread("Value::from");
        let p = if e.is_null() {
            // The core takes the atom's own tag, the negated vector code.
            // SAFETY: on the runtime's thread (asserted above); takes a plain
            // tag, and answers an owned atom or an owned error.
            unsafe { sys::ray_typed_null(-E::ELEM.code()) }
        } else {
            // SAFETY: on the runtime's thread (asserted above).
            unsafe { e.atom() }
        };
        // SAFETY: the constructor's owned answer, not yet used, on this
        // thread: what `owned` takes.
        unsafe { owned(p) }
    }
}

/// An atom of `e`, its null as the core's typed null.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
/// and when the core cannot allocate the atom, as `Box`'s does.
impl<E: FixedElem> From<E> for Value {
    #[expect(
        clippy::panic,
        reason = "From has no Result: failing to allocate panics, as Box's does"
    )]
    fn from(e: E) -> Self {
        Self::try_atom(e).unwrap_or_else(|err| panic!("rayforce: failed to construct atom: {err}"))
    }
}

/// An `i64` atom. Refuses `i64::MIN`, the core's i64 null, with
/// [`ErrorCode::Range`]; `Value::from(I64::NULL)` builds the null.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<i64> for Value {
    type Error = Error;
    fn try_from(x: i64) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        Self::try_atom(I64::try_from(x)?)
    }
}

/// An `f64` atom. Refuses NaN, the core's f64 null, with
/// [`ErrorCode::Range`]; `Value::from(F64::NULL)` builds the null.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<f64> for Value {
    type Error = Error;
    fn try_from(x: f64) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        Self::try_atom(F64::try_from(x)?)
    }
}

/// A boolean atom.
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Self::from(B8::from(b))
    }
}

/// A run of natives, in each form it arrives in (slice, `Vec`, `&Vec`, array,
/// `&array`), into a typed vector and into a value of unknown kind, built by
/// `$build` from the slice.
macro_rules! bulk {
    ($conv:ident $t:ty => $m:ty, $build:expr) => {
        bulk!(@forms $conv $t => $m, $build;
            [] &[$t], |x| x;
            [] Vec<$t>, |x| &x;
            [] &Vec<$t>, |x| x;
            [const N: usize] [$t; N], |x| &x;
            [const N: usize] &[$t; N], |x| x;
        );
    };
    (@forms TryFrom $t:ty => $m:ty, $build:expr; $([$($g:tt)*] $src:ty, |$x:ident| $slice:expr;)+) => {$(
        impl<$($g)*> TryFrom<$src> for Value<Vector<$m>> {
            type Error = Error;
            fn try_from($x: $src) -> Result<Self> {
                $build($slice)
            }
        }
        impl<$($g)*> TryFrom<$src> for Value {
            type Error = Error;
            fn try_from($x: $src) -> Result<Self> {
                $build($slice).map(Value::into_any)
            }
        }
    )+};
    (@forms From $t:ty => $m:ty, $build:expr; $([$($g:tt)*] $src:ty, |$x:ident| $slice:expr;)+) => {$(
        impl<$($g)*> From<$src> for Value<Vector<$m>> {
            fn from($x: $src) -> Self {
                $build($slice)
            }
        }
        impl<$($g)*> From<$src> for Value {
            fn from($x: $src) -> Self {
                $build($slice).into_any()
            }
        }
    )+};
}
bulk!(TryFrom i64 => I64, checked_vec);
bulk!(TryFrom f64 => F64, checked_vec);
bulk!(From bool => B8, bool_vec);
bulk!(@forms From E => E, Value::<Vector<E>>::from_elems;
    [E: FixedElem] &[E], |x| x;
    [E: FixedElem] Vec<E>, |x| &x;
    [E: FixedElem] &Vec<E>, |x| x;
    [E: FixedElem, const N: usize] [E; N], |x| &x;
    [E: FixedElem, const N: usize] &[E; N], |x| x;
);

impl Value {
    /// The value of an atom of `E`, null included; a mismatch for anything
    /// else.
    fn atom<E: FixedElem>(&self) -> Result<E> {
        let want = Type::Atom(E::ELEM);
        if self.ty() != want {
            return Err(Error::mismatch(want.name(), self.ty()));
        }
        // SAFETY: a `Value` is live on the runtime's thread, and is an atom
        // of `E` (checked above).
        Ok(unsafe { E::read(self.as_ptr()) })
    }

    /// The value of an atom of `E` as a native, `None` for the untyped null
    /// or the atom's null: its reserved value, or for `B8` and `U8` the
    /// core's typed-null bit.
    fn atom_opt<E: FixedElem, T>(&self, get: impl FnOnce(E) -> Option<T>) -> Result<Option<T>> {
        if self.ty() == Type::Null {
            return Ok(None);
        }
        let e = self.atom::<E>()?;
        Ok(if self.is_null() { None } else { get(e) })
    }
}

/// Atom reads into each element newtype, null included: they fail only on an
/// atom of another type.
macro_rules! newtype_reads {
    ($($t:ty),+) => {$(
        impl TryFrom<&Value> for $t {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                v.atom()
            }
        }
    )+};
}
newtype_reads!(B8, U8, I16, I32, I64, F32, F64, Date, Time, Timestamp, Timespan, Guid);

/// Atom reads into a native and its `Option`, through the newtype `$e`. The
/// `Option` reads a null as `None`; the native refuses it with "expected
/// i64, found null". Neither ever answers the reserved value as a number.
macro_rules! native_reads {
    ($($t:ty => $e:ident),+ $(,)?) => {$(
        impl TryFrom<&Value> for Option<$t> {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                v.atom_opt::<$e, $t>($e::get)
            }
        }
        impl TryFrom<&Value> for $t {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                Option::<$t>::try_from(v)?
                    .ok_or_else(|| Error::mismatch(Type::Atom(Elem::$e).name(), Type::Null))
            }
        }
    )+};
}
native_reads!(bool => B8, u8 => U8, i16 => I16, i32 => I32, i64 => I64, f32 => F32, f64 => F64);

impl Value {
    /// Whether this is the null singleton or a null atom of one of
    /// `elems`: what an `Option` read answers `None` for.
    fn is_null_of(&self, elems: &[Elem]) -> bool {
        match self.ty() {
            Type::Null => true,
            Type::Atom(e) => elems.contains(&e) && self.is_null(),
            _ => false,
        }
    }
}

/// A symbol or a string atom, read as text: either reads.
impl TryFrom<&Value> for String {
    type Error = Error;
    fn try_from(v: &Value) -> Result<Self> {
        v.as_sym().or_else(|_| v.as_string())
    }
}

/// A symbol or a string atom read as text, `None` for the null singleton or
/// the empty symbol or string, the core's text null.
impl TryFrom<&Value> for Option<String> {
    type Error = Error;
    fn try_from(v: &Value) -> Result<Self> {
        if v.is_null_of(&[Elem::Sym, Elem::Str]) {
            Ok(None)
        } else {
            String::try_from(v).map(Some)
        }
    }
}

/// A string atom.
impl<S: AsRef<str>> From<Str<S>> for Value {
    fn from(s: Str<S>) -> Self {
        Self::string(s.0.as_ref())
    }
}

// ---- chrono integration ----

/// Conversions between the time types and chrono's: into a time type with
/// `TryFrom`, refusing a value outside the type's range or its reserved
/// value; out through `get()`, so a null comes out as `None`, failing only
/// for a value outside chrono's range.
#[cfg(feature = "chrono")]
mod chrono_impls {
    use super::{Error, ErrorCode, Result};
    use crate::vector::{Date, Time, Timespan, Timestamp};
    use chrono::{DateTime, NaiveDate, NaiveTime, Timelike, Utc};

    /// Day 0 of the engine's dates, and midnight of it in UTC, its timestamps'.
    const DATE_EPOCH: NaiveDate = match NaiveDate::from_ymd_opt(2000, 1, 1) {
        Some(d) => d,
        None => unreachable!(),
    };
    const EPOCH: DateTime<Utc> = DATE_EPOCH.and_time(NaiveTime::MIN).and_utc();

    fn out_of_range(what: &str) -> Error {
        Error::msg(ErrorCode::Range, format!("{what} out of range"))
    }

    /// A date, refused past the core's `i32` days either side of 2000-01-01.
    impl TryFrom<NaiveDate> for Date {
        type Error = Error;
        fn try_from(d: NaiveDate) -> Result<Self> {
            let days = d.signed_duration_since(DATE_EPOCH).num_days();
            let days = i32::try_from(days).map_err(|_| out_of_range("date"))?;
            Self::try_from(days)
        }
    }
    /// The date, `None` for the core's null.
    impl TryFrom<Date> for Option<NaiveDate> {
        type Error = Error;
        fn try_from(d: Date) -> Result<Self> {
            d.get()
                .map(|days| {
                    DATE_EPOCH
                        .checked_add_signed(chrono::Duration::days(i64::from(days)))
                        .ok_or_else(|| out_of_range("date"))
                })
                .transpose()
        }
    }

    /// A time of day, in whole milliseconds; a leap second reads as the
    /// second's last millisecond plus its fraction, as chrono counts it.
    impl TryFrom<NaiveTime> for Time {
        type Error = Error;
        fn try_from(t: NaiveTime) -> Result<Self> {
            let ms = i64::from(t.num_seconds_from_midnight()) * 1000
                + i64::from(t.nanosecond()) / 1_000_000;
            let ms = i32::try_from(ms).map_err(|_| out_of_range("time"))?;
            Self::try_from(ms)
        }
    }
    /// The time of day, `None` for the core's null; a time outside one day
    /// is out of chrono's range.
    impl TryFrom<Time> for Option<NaiveTime> {
        type Error = Error;
        fn try_from(t: Time) -> Result<Self> {
            t.get()
                .map(|ms| {
                    let ms = u32::try_from(ms).map_err(|_| out_of_range("time"))?;
                    NaiveTime::from_num_seconds_from_midnight_opt(
                        ms / 1000,
                        (ms % 1000) * 1_000_000,
                    )
                    .ok_or_else(|| out_of_range("time"))
                })
                .transpose()
        }
    }

    /// A timestamp, refused past the core's `i64` nanoseconds either side of
    /// 2000-01-01, about 292 years.
    impl TryFrom<DateTime<Utc>> for Timestamp {
        type Error = Error;
        fn try_from(ts: DateTime<Utc>) -> Result<Self> {
            let ns = ts
                .signed_duration_since(EPOCH)
                .num_nanoseconds()
                .ok_or_else(|| out_of_range("timestamp"))?;
            Self::try_from(ns)
        }
    }
    /// The timestamp, `None` for the core's null.
    impl TryFrom<Timestamp> for Option<DateTime<Utc>> {
        type Error = Error;
        fn try_from(ts: Timestamp) -> Result<Self> {
            ts.get()
                .map(|ns| {
                    EPOCH
                        .checked_add_signed(chrono::Duration::nanoseconds(ns))
                        .ok_or_else(|| out_of_range("timestamp"))
                })
                .transpose()
        }
    }

    /// A duration, refused past the core's `i64` nanoseconds, about 292
    /// years either way.
    impl TryFrom<chrono::Duration> for Timespan {
        type Error = Error;
        fn try_from(span: chrono::Duration) -> Result<Self> {
            let ns = span
                .num_nanoseconds()
                .ok_or_else(|| out_of_range("timespan"))?;
            Self::try_from(ns)
        }
    }
    /// The duration, `None` for the core's null. Every other `i64`
    /// nanosecond count fits a `chrono::Duration`.
    impl TryFrom<Timespan> for Option<chrono::Duration> {
        type Error = Error;
        fn try_from(span: Timespan) -> Result<Self> {
            Ok(span.get().map(chrono::Duration::nanoseconds))
        }
    }
}
