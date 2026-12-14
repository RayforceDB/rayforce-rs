//! Conversions between native Rust types, the element newtypes and
//! [`Value`], through the std traits: `From` and `TryFrom`, and their `Into`
//! and `TryInto` twins.
//!
//! Into a value: every element newtype ([`I64`], [`Date`], ...) with `From`,
//! its null included; `i64` and `f64` with `TryFrom`, refusing the bits the
//! core reads as its null; `bool` with `From`; a `Vec`, array or slice of
//! newtypes or of `bool` with `From`, and of `i64` or `f64` with `TryFrom`.
//! No bare `&str` or `String` converts: [`sym`](crate::text::sym) and
//! [`string`](crate::text::string) say which text type is meant, and their
//! conversions live with them. Out of a value: `TryFrom<&Value>` into each
//! newtype, null included, and into the native numbers and their `Option`s,
//! which never show a reserved value; `TryFrom<Value>` reads the same out of
//! an owned value.

use crate::error::{owned, Error, ErrorCode, Result};
use crate::runtime::assert_on_runtime_thread;
use crate::types::vector::sealed::Sealed;
use crate::types::Vector;
use crate::types::{
    Date, FixedElem, Guid, Time, Timespan, Timestamp, B8, F32, F64, I16, I32, I64, U8,
};
use crate::types::{Elem, Type};
use crate::value::Value;
use rayforce_sys as sys;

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
    pub(crate) fn try_atom<E: FixedElem>(e: E) -> Result<Self> {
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
/// ```
/// use rayforce::types::{Date, I64};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     assert_eq!(Value::from(Date::try_from(366)?).to_string(), "2001.01.01");
///     assert_eq!(Value::from(I64::NULL).to_string(), "0Nl");
///     Ok(())
/// })
/// # .unwrap();
/// ```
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

/// An `i64` atom. An unsuffixed integer literal is an `i64`, as the
/// engine's own `42` is. `Value::from(I64::NULL)` builds the null.
///
/// ```
/// use rayforce::{ErrorCode, Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     assert_eq!(i64::try_from(&Value::try_from(42)?)?, 42);
///     let refused = Value::try_from(i64::MIN).unwrap_err();
///     assert_eq!(refused.code(), ErrorCode::Range);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Errors
///
/// [`ErrorCode::Range`] for `i64::MIN`, the core's i64 null;
/// [`ErrorCode::Oom`] when the core cannot allocate the atom.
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

/// An `f64` atom. An unsuffixed float literal is an `f64`.
/// `Value::from(F64::NULL)` builds the null. An infinity is stored as it is.
///
/// ```
/// use rayforce::{ErrorCode, Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     assert_eq!(f64::try_from(&Value::try_from(4.5)?)?, 4.5);
///     let refused = Value::try_from(f64::NAN).unwrap_err();
///     assert_eq!(refused.code(), ErrorCode::Range);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Errors
///
/// [`ErrorCode::Range`] for NaN, the core's f64 null; [`ErrorCode::Oom`]
/// when the core cannot allocate the atom.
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
///
/// ```
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     assert!(bool::try_from(&Value::from(true))?);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
/// and when the core cannot allocate the atom, as `Box`'s does.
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
        /// A vector of the elements, after one scan for an element the core
        /// would read as its null.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Range`](crate::ErrorCode::Range) for such an element,
        /// naming its index and the `NULL` to write instead; the core's error,
        /// such as [`ErrorCode::Oom`](crate::ErrorCode::Oom), when it cannot
        /// build the vector.
        ///
        /// # Panics
        ///
        /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
        impl<$($g)*> TryFrom<$src> for Value<Vector<$m>> {
            type Error = Error;
            fn try_from($x: $src) -> Result<Self> {
                $build($slice)
            }
        }
        /// A vector of the elements as a value of unknown kind, as
        /// `Value<Vector<_>>::try_from` builds it.
        ///
        /// # Errors
        ///
        /// As `Value<Vector<_>>::try_from`.
        ///
        /// # Panics
        ///
        /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
        impl<$($g)*> TryFrom<$src> for Value {
            type Error = Error;
            fn try_from($x: $src) -> Result<Self> {
                $build($slice).map(Value::into_any)
            }
        }
    )+};
    (@forms From $t:ty => $m:ty, $build:expr; $([$($g:tt)*] $src:ty, |$x:ident| $slice:expr;)+) => {$(
        /// A vector of the elements, nulls included, in one copy.
        ///
        /// # Panics
        ///
        /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
        /// and when the core cannot allocate the vector, as `Vec`'s does.
        impl<$($g)*> From<$src> for Value<Vector<$m>> {
            fn from($x: $src) -> Self {
                $build($slice)
            }
        }
        /// A vector of the elements as a value of unknown kind.
        ///
        /// # Panics
        ///
        /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
        /// and when the core cannot allocate the vector, as `Vec`'s does.
        impl<$($g)*> From<$src> for Value {
            fn from($x: $src) -> Self {
                $build($slice).into_any()
            }
        }
    )+};
}
pub(crate) use bulk;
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
            return Err(Error::mismatch(
                const { &Type::Atom(E::ELEM).name() },
                self.ty(),
            ));
        }
        // SAFETY: a `Value` is live on the runtime's thread, and is an atom
        // of `E` (checked above).
        Ok(unsafe { E::read(self.as_ptr()) })
    }

    /// The value of an atom of `E` as a native, `None` for the untyped null
    /// or the atom's null: its reserved value, or for `B8` and `U8` the
    /// core's typed-null bit.
    pub(crate) fn atom_opt<E: FixedElem, T>(
        &self,
        get: impl FnOnce(E) -> Option<T>,
    ) -> Result<Option<T>> {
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
        /// The atom's value, null included.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Type`] for anything but an atom of this type.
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
        /// The atom's value, `None` for the untyped null or the atom's null.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Type`] for anything but the untyped null or an atom
        /// of this type, a null of another type included.
        impl TryFrom<&Value> for Option<$t> {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                v.atom_opt::<$e, $t>($e::get)
            }
        }
        /// The atom's value.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Type`] for a null, `expected i64, found null`, and for
        /// anything but an atom of this type.
        impl TryFrom<&Value> for $t {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                Option::<$t>::try_from(v)?
                    .ok_or_else(|| Error::mismatch(const { &Type::Atom(Elem::$e).name() }, Type::Null))
            }
        }
    )+};
}
native_reads!(bool => B8, u8 => U8, i16 => I16, i32 => I32, i64 => I64, f32 => F32, f64 => F64);

/// The read out of an owned value, as `TryFrom<&Value>` reads it, for each
/// `$t` that has one, so `rt.eval(src)?.try_into()?` types an answer with
/// no `&`. The value is dropped after the read.
macro_rules! owned_reads {
    ($($t:ty),+ $(,)?) => {$(
        /// As the read out of a borrowed value.
        ///
        /// # Errors
        ///
        /// As `TryFrom<&Value>`'s.
        impl TryFrom<Value> for $t {
            type Error = Error;
            fn try_from(v: Value) -> Result<Self> {
                Self::try_from(&v)
            }
        }
    )+};
}
pub(crate) use owned_reads;

owned_reads!(B8, U8, I16, I32, I64, F32, F64, Date, Time, Timestamp, Timespan, Guid);
owned_reads!(bool, u8, i16, i32, i64, f32, f64);
owned_reads!(
    Option<bool>,
    Option<u8>,
    Option<i16>,
    Option<i32>,
    Option<i64>,
    Option<f32>,
    Option<f64>,
);

// ---- time ----

/// 2000-01-01 00:00 UTC, the core's epoch, in Unix seconds.
const EPOCH_UNIX_SECS: i64 = 946_684_800;

/// The refusal of a time value outside the range of the type it goes into.
fn out_of_range(what: &str) -> Error {
    Error::msg(ErrorCode::Range, format!("{what} out of range"))
}

/// Conversions between the time types std has and the core's, with no
/// feature: `SystemTime` and [`Timestamp`], `Duration` and [`Timespan`]. Into
/// a time type with `TryFrom`, refusing a value outside the type's range or
/// its reserved value; out through `get()`, so a null comes out as `None`,
/// failing only for a value std cannot hold.
mod std_impls {
    use super::{out_of_range, Error, ErrorCode, Result, EPOCH_UNIX_SECS};
    use crate::types::{Timespan, Timestamp};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn epoch() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(EPOCH_UNIX_SECS.unsigned_abs())
    }

    /// A duration's nanoseconds, as a signed count: `Duration` holds at most
    /// `u64::MAX` seconds, far inside `i128`.
    fn nanos(d: Duration) -> Result<i128> {
        i128::try_from(d.as_nanos()).map_err(|_| out_of_range("duration"))
    }

    /// A timestamp, in nanoseconds since 2000-01-01 00:00 UTC.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the core's `i64` nanoseconds either side of
    /// 2000-01-01, about 292 years, and for the one instant the core
    /// reserves for its null.
    impl TryFrom<SystemTime> for Timestamp {
        type Error = Error;
        fn try_from(t: SystemTime) -> Result<Self> {
            let ns = match t.duration_since(epoch()) {
                Ok(after) => nanos(after)?,
                Err(before) => -nanos(before.duration())?,
            };
            let ns = i64::try_from(ns).map_err(|_| out_of_range("timestamp"))?;
            Self::try_from(ns)
        }
    }
    /// The timestamp, `None` for the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a timestamp the platform's `SystemTime`
    /// cannot hold.
    impl TryFrom<Timestamp> for Option<SystemTime> {
        type Error = Error;
        fn try_from(ts: Timestamp) -> Result<Self> {
            ts.get()
                .map(|ns| {
                    let span = Duration::from_nanos(ns.unsigned_abs());
                    if ns < 0 {
                        epoch().checked_sub(span)
                    } else {
                        epoch().checked_add(span)
                    }
                    .ok_or_else(|| out_of_range("timestamp"))
                })
                .transpose()
        }
    }

    /// A duration, in nanoseconds. A `Duration` is never negative, so it
    /// never lands on the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the core's `i64` nanoseconds, about 292
    /// years.
    impl TryFrom<Duration> for Timespan {
        type Error = Error;
        fn try_from(span: Duration) -> Result<Self> {
            let ns = i64::try_from(span.as_nanos()).map_err(|_| out_of_range("timespan"))?;
            Self::try_from(ns)
        }
    }
    /// The duration, `None` for the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a negative span, which a `Duration` cannot
    /// hold.
    impl TryFrom<Timespan> for Option<Duration> {
        type Error = Error;
        fn try_from(span: Timespan) -> Result<Self> {
            span.get()
                .map(|ns| {
                    u64::try_from(ns).map(Duration::from_nanos).map_err(|_| {
                        Error::msg(
                            ErrorCode::Range,
                            format!("timespan {ns}ns is negative, which a Duration cannot hold"),
                        )
                    })
                })
                .transpose()
        }
    }
}

// ---- chrono integration ----

/// Conversions between the time types and chrono's: into a time type with
/// `TryFrom`, refusing a value outside the type's range or its reserved
/// value; out through `get()`, so a null comes out as `None`, failing only
/// for a value outside chrono's range.
#[cfg(feature = "chrono")]
mod chrono_impls {
    use super::{out_of_range, Error, ErrorCode, Result};
    use crate::types::{Date, Time, Timespan, Timestamp};
    use chrono::{DateTime, NaiveDate, NaiveTime, Timelike, Utc};

    /// Day 0 of the engine's dates, and midnight of it in UTC, its timestamps'.
    const DATE_EPOCH: NaiveDate = match NaiveDate::from_ymd_opt(2000, 1, 1) {
        Some(d) => d,
        None => unreachable!(),
    };
    const EPOCH: DateTime<Utc> = DATE_EPOCH.and_time(NaiveTime::MIN).and_utc();

    /// A date.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the core's `i32` days either side of
    /// 2000-01-01.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
    impl TryFrom<NaiveDate> for Date {
        type Error = Error;
        fn try_from(d: NaiveDate) -> Result<Self> {
            let days = d.signed_duration_since(DATE_EPOCH).num_days();
            let days = i32::try_from(days).map_err(|_| out_of_range("date"))?;
            Self::try_from(days)
        }
    }
    /// The date, `None` for the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a date past chrono's range.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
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

    /// A time of day, in whole milliseconds since midnight: what is below a
    /// millisecond is truncated toward zero, never rounded, so 13:30:45.999999
    /// becomes 13:30:45.999.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a leap second, which chrono writes as a
    /// nanosecond count of a billion or more: the core has none, and would
    /// hold 23:59:60.500 as 24:00:00.500, past the day's last millisecond.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
    impl TryFrom<NaiveTime> for Time {
        type Error = Error;
        fn try_from(t: NaiveTime) -> Result<Self> {
            if t.nanosecond() >= 1_000_000_000 {
                return Err(Error::msg(
                    ErrorCode::Range,
                    format!("time {t} is a leap second, which the core cannot hold"),
                ));
            }
            let ms = i64::from(t.num_seconds_from_midnight()) * 1000
                + i64::from(t.nanosecond()) / 1_000_000;
            let ms = i32::try_from(ms).map_err(|_| out_of_range("time"))?;
            Self::try_from(ms)
        }
    }
    /// The time of day, `None` for the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a time outside one day, which the core
    /// holds and chrono does not.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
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

    /// A timestamp, in nanoseconds since 2000-01-01 00:00 UTC.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the core's `i64` nanoseconds either side of
    /// 2000-01-01, about 292 years, and for the one instant the core
    /// reserves for its null.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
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
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a timestamp past chrono's range.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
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

    /// A duration, in nanoseconds.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the core's `i64` nanoseconds, about 292
    /// years either way, and for the one span the core reserves for its
    /// null.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
    impl TryFrom<chrono::Duration> for Timespan {
        type Error = Error;
        fn try_from(span: chrono::Duration) -> Result<Self> {
            let ns = span
                .num_nanoseconds()
                .ok_or_else(|| out_of_range("timespan"))?;
            Self::try_from(ns)
        }
    }
    /// The duration, `None` for the core's null. Never fails: every other
    /// `i64` nanosecond count fits a `chrono::Duration`.
    #[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
    impl TryFrom<Timespan> for Option<chrono::Duration> {
        type Error = Error;
        fn try_from(span: Timespan) -> Result<Self> {
            Ok(span.get().map(chrono::Duration::nanoseconds))
        }
    }
}

// ---- jiff integration ----

/// Conversions between the time types and jiff's, with the opt-in `jiff`
/// feature: into a time type with `TryFrom`, refusing a value outside the type's range or
/// its reserved value; out through `get()`, so a null comes out as `None`,
/// failing only for a value outside jiff's range.
#[cfg(feature = "jiff")]
mod jiff_impls {
    use super::{out_of_range, Error, Result, EPOCH_UNIX_SECS};
    use crate::types::{Date, Time, Timespan, Timestamp};
    use jiff::civil;
    use jiff::SignedDuration;

    /// Day 0 of the engine's dates, and midnight of it in UTC, its
    /// timestamps'.
    const DATE_EPOCH: civil::Date = civil::Date::constant(2000, 1, 1);
    const EPOCH: jiff::Timestamp = jiff::Timestamp::constant(EPOCH_UNIX_SECS, 0);

    /// A date, in days since 2000-01-01. Never fails: every jiff date,
    /// years -9999 to 9999, fits the core's `i32` days.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<civil::Date> for Date {
        type Error = Error;
        fn try_from(d: civil::Date) -> Result<Self> {
            let days = d.duration_since(DATE_EPOCH).as_hours() / 24;
            let days = i32::try_from(days).map_err(|_| out_of_range("date"))?;
            Self::try_from(days)
        }
    }
    /// The date, `None` for the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) for a date past jiff's
    /// years -9999 to 9999, which the core's `i32` days reach.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<Date> for Option<civil::Date> {
        type Error = Error;
        fn try_from(d: Date) -> Result<Self> {
            d.get()
                .map(|days| {
                    DATE_EPOCH
                        .checked_add(SignedDuration::from_hours(i64::from(days) * 24))
                        .map_err(|_| out_of_range("date"))
                })
                .transpose()
        }
    }

    /// A time of day, in whole milliseconds since midnight: what is below a
    /// millisecond is truncated toward zero, never rounded, so 13:30:45.999999
    /// becomes 13:30:45.999. Never fails: every `civil::Time` fits the core's
    /// `i32` milliseconds.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<civil::Time> for Time {
        type Error = Error;
        fn try_from(t: civil::Time) -> Result<Self> {
            let ms = t.duration_since(civil::Time::midnight()).as_millis();
            let ms = i32::try_from(ms).map_err(|_| out_of_range("time"))?;
            Self::try_from(ms)
        }
    }
    /// The time of day, `None` for the core's null.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) for a time outside one
    /// day, which the core holds and jiff does not.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<Time> for Option<civil::Time> {
        type Error = Error;
        fn try_from(t: Time) -> Result<Self> {
            t.get()
                .map(|ms| {
                    civil::Time::midnight()
                        .checked_add(SignedDuration::from_millis(i64::from(ms)))
                        .map_err(|_| out_of_range("time"))
                })
                .transpose()
        }
    }

    /// A timestamp, in nanoseconds since 2000-01-01 00:00 UTC.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) past the core's `i64`
    /// nanoseconds either side of 2000-01-01, about 292 years, and for the
    /// one instant the core reserves for its null.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<jiff::Timestamp> for Timestamp {
        type Error = Error;
        fn try_from(ts: jiff::Timestamp) -> Result<Self> {
            let ns = ts.duration_since(EPOCH).as_nanos();
            let ns = i64::try_from(ns).map_err(|_| out_of_range("timestamp"))?;
            Self::try_from(ns)
        }
    }
    /// The timestamp, `None` for the core's null. Never fails: the core's
    /// 292 years either side of 2000 lie within jiff's years -9999 to 9999.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<Timestamp> for Option<jiff::Timestamp> {
        type Error = Error;
        fn try_from(ts: Timestamp) -> Result<Self> {
            ts.get()
                .map(|ns| {
                    EPOCH
                        .checked_add(SignedDuration::from_nanos(ns))
                        .map_err(|_| out_of_range("timestamp"))
                })
                .transpose()
        }
    }

    /// A duration, in nanoseconds.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) past the core's `i64`
    /// nanoseconds, about 292 years either way, and for the one span the
    /// core reserves for its null.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<SignedDuration> for Timespan {
        type Error = Error;
        fn try_from(span: SignedDuration) -> Result<Self> {
            let ns = i64::try_from(span.as_nanos()).map_err(|_| out_of_range("timespan"))?;
            Self::try_from(ns)
        }
    }
    /// The duration, `None` for the core's null. Never fails: every `i64`
    /// nanosecond count fits a `SignedDuration`.
    #[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
    impl TryFrom<Timespan> for Option<SignedDuration> {
        type Error = Error;
        fn try_from(span: Timespan) -> Result<Self> {
            Ok(span.get().map(SignedDuration::from_nanos))
        }
    }
}

// ---- ISO 8601 text ----

/// The time types as ISO 8601 text, in the forms RFC 3339 writes, for the
/// `serde` feature, which offers a time cell as text: `None` for the null.
#[cfg(feature = "serde")]
mod iso8601 {
    use super::{out_of_range, Result, EPOCH_UNIX_SECS};
    use crate::types::{Date, Time, Timestamp};
    use std::fmt;

    const SECS_PER_DAY: i64 = 86_400;
    const MS_PER_SEC: i64 = 1000;
    const NS_PER_SEC: i64 = 1_000_000_000;
    const MS_PER_DAY: i64 = SECS_PER_DAY * MS_PER_SEC;
    const NS_PER_DAY: i64 = SECS_PER_DAY * NS_PER_SEC;

    impl Date {
        /// `YYYY-MM-DD`, and past the years 0 to 9999 ISO 8601's expanded
        /// form, a sign and at least six digits: `+010000-01-01`.
        pub(crate) fn to_iso8601(self) -> Option<String> {
            self.get().map(|days| Day(i64::from(days)).to_string())
        }
    }

    impl Time {
        /// `HH:MM:SS.mmm`.
        ///
        /// # Errors
        ///
        /// [`ErrorCode::Range`](crate::ErrorCode::Range) for a time outside
        /// one day, which the core holds and ISO 8601 has no form for.
        pub(crate) fn to_iso8601(self) -> Result<Option<String>> {
            self.get()
                .map(|ms| {
                    let ms = i64::from(ms);
                    if !(0..MS_PER_DAY).contains(&ms) {
                        return Err(out_of_range("time"));
                    }
                    let time = TimeOfDay {
                        secs: ms / MS_PER_SEC,
                        frac: ms % MS_PER_SEC,
                        digits: 3,
                    };
                    Ok(time.to_string())
                })
                .transpose()
        }
    }

    impl Timestamp {
        /// `YYYY-MM-DDTHH:MM:SS.nnnnnnnnnZ`, in UTC.
        pub(crate) fn to_iso8601(self) -> Option<String> {
            self.get().map(|ns| {
                let (days, ns) = (ns.div_euclid(NS_PER_DAY), ns.rem_euclid(NS_PER_DAY));
                let time = TimeOfDay {
                    secs: ns / NS_PER_SEC,
                    frac: ns % NS_PER_SEC,
                    digits: 9,
                };
                format!("{}T{time}Z", Day(days))
            })
        }
    }

    /// A time of day as `HH:MM:SS.fff`, as [`Time::to_iso8601`] writes it
    /// and a timestamp after its `T`.
    struct TimeOfDay {
        /// Whole seconds since midnight, under a day's.
        secs: i64,
        /// The fraction of the second, in `digits` decimal digits.
        frac: i64,
        digits: usize,
    }

    impl fmt::Display for TimeOfDay {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let &Self { secs, frac, digits } = self;
            let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
            write!(f, "{h:02}:{m:02}:{s:02}.{frac:0digits$}")
        }
    }

    /// A day, counted from 2000-01-01, as the date [`Date::to_iso8601`]
    /// writes.
    struct Day(i64);

    impl fmt::Display for Day {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            // Howard Hinnant's `civil_from_days`: a proleptic Gregorian date
            // of days since 1970-01-01, counted in 400-year eras of 146_097
            // days that start on 0000-03-01, so a leap day ends its year.
            let z = self.0 + EPOCH_UNIX_SECS / SECS_PER_DAY + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let day = doy - (153 * mp + 2) / 5 + 1;
            let month = if mp < 10 { mp + 3 } else { mp - 9 };
            let year = yoe + era * 400 + i64::from(month <= 2);
            if (0..=9999).contains(&year) {
                write!(f, "{year:04}-{month:02}-{day:02}")
            } else {
                write!(f, "{year:+07}-{month:02}-{day:02}")
            }
        }
    }
}
