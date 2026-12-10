//! Conversions between native Rust types and [`Value`], through the std
//! traits: `From` and `TryFrom`, and their `Into` and `TryInto` twins.
//!
//! Into a value: `i64` and `f64` with `TryFrom`, refusing the bits the core
//! reads as its null; `bool`, [`Str`] (a string atom) and [`Guid`] with
//! `From`; a `Vec`, array or slice of `i64`, `f64` or `bool` into a vector.
//! No bare `&str` or `String` converts: [`Value::sym`] and [`Value::string`]
//! say which text type is meant. Out of a value: `TryFrom<&Value>` into each
//! native atom type, `String`, `Guid` and their `Option`s. With the `chrono`
//! feature, the date, time, timestamp and timespan types convert both ways.

use crate::error::{owned, Error, ErrorCode, Result};
use crate::kinds::Vector;
use crate::runtime::assert_on_runtime_thread;
use crate::types::{Elem, Type};
use crate::value::Value;
use crate::vector::sealed::Native;
use crate::vector::{B8, F64, I64};
use rayforce_sys as sys;

/// Wrapper that converts a string into a **string atom** (`-RAY_STR`) with
/// `From`, where no bare `&str` converts.
///
/// `Str` alone, `Str<String>`, is also the element marker of a string
/// vector: `Value<Vector<Str>>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Str<S: AsRef<str> = String>(pub S);

/// Wrapper carrying 16 raw GUID bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guid(pub [u8; 16]);

// ---- std conversions ----

/// A native number whose bits the core reads as its null: `i64::MIN`, NaN.
trait Reserved: Copy {
    /// The value as the refusal names it.
    const VALUE: &'static str;
    /// The core type it is the null of, as [`Elem`] names it.
    const ELEM: &'static str;
    fn is_reserved(self) -> bool;
}
impl Reserved for i64 {
    const VALUE: &'static str = "i64::MIN";
    const ELEM: &'static str = "I64";
    fn is_reserved(self) -> bool {
        self == Self::MIN
    }
}
impl Reserved for f64 {
    const VALUE: &'static str = "NaN";
    const ELEM: &'static str = "F64";
    fn is_reserved(self) -> bool {
        self.is_nan()
    }
}

/// `x`, or the refusal of an atom the core would read as null.
fn refuse_atom<T: Reserved>(x: T) -> Result<T> {
    if x.is_reserved() {
        return Err(Error::msg(
            ErrorCode::Range,
            format!(
                "{} is the core's {} null; build a null atom with Value::typed_null(Elem::{})",
                T::VALUE,
                T::ELEM,
                T::ELEM
            ),
        ));
    }
    Ok(x)
}

/// A vector of `xs`, or the refusal naming the first element the core would
/// read as null. One scan, then one copy; `Err` with [`ErrorCode::Oom`] when
/// the core cannot allocate it.
fn checked_vec<T: Reserved + Native>(xs: &[T]) -> Result<Value<Vector<T::Elem>>> {
    if let Some(i) = xs.iter().position(|x| x.is_reserved()) {
        return Err(Error::msg(
            ErrorCode::Range,
            format!(
                "{} at index {i} is the core's {} null; mark a null element with set_null",
                T::VALUE,
                T::ELEM
            ),
        ));
    }
    Value::try_vec(xs)
}

/// An `i64` atom. Refuses `i64::MIN`, the core's i64 null, with
/// [`ErrorCode::Range`]; [`Value::typed_null`] builds the null. `Err` with
/// [`ErrorCode::Oom`] when the core cannot allocate the atom.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<i64> for Value {
    type Error = Error;
    fn try_from(x: i64) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        let x = refuse_atom(x)?;
        // SAFETY: on the runtime's thread (asserted above); takes a plain
        // value, and answers an owned atom or an owned error.
        let p = unsafe { sys::ray_i64(x) };
        // SAFETY: the constructor's owned answer, not yet used, on this
        // thread: what `owned` takes.
        unsafe { owned(p) }
    }
}

/// An `f64` atom. Refuses NaN, the core's f64 null, with
/// [`ErrorCode::Range`]; [`Value::typed_null`] builds the null. `Err` with
/// [`ErrorCode::Oom`] when the core cannot allocate the atom.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<f64> for Value {
    type Error = Error;
    fn try_from(x: f64) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        let x = refuse_atom(x)?;
        // SAFETY: on the runtime's thread (asserted above); takes a plain
        // value, and answers an owned atom or an owned error.
        let p = unsafe { sys::ray_f64(x) };
        // SAFETY: the constructor's owned answer, not yet used, on this
        // thread: what `owned` takes.
        unsafe { owned(p) }
    }
}

/// A boolean atom.
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Self::bool(b)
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
bulk!(From bool => B8, Value::bool_vec);

/// `None` for the null singleton or a null atom of one of `elems`, else
/// what `read` answers, a mismatch for an atom of another type included.
fn read_opt<T>(
    v: &Value,
    elems: &[Elem],
    read: impl FnOnce(&Value) -> Result<T>,
) -> Result<Option<T>> {
    let null = match v.ty() {
        Type::Null => true,
        Type::Atom(e) => elems.contains(&e) && v.is_null(),
        _ => false,
    };
    if null {
        Ok(None)
    } else {
        read(v).map(Some)
    }
}

/// Atom reads into `$t` by `$read`, and into `Option<$t>`, which reads the
/// null singleton or a null atom of `$elem` as `None`.
macro_rules! atom_reads {
    ($($t:ty => $read:expr, [$($elem:ident),+]);+ $(;)?) => {$(
        impl TryFrom<&Value> for $t {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                $read(v)
            }
        }
        impl TryFrom<&Value> for Option<$t> {
            type Error = Error;
            fn try_from(v: &Value) -> Result<Self> {
                read_opt(v, &[$(Elem::$elem),+], $read)
            }
        }
    )+};
}
atom_reads!(
    bool => Value::as_bool, [B8];
    u8 => Value::as_u8, [U8];
    i16 => Value::as_i16, [I16];
    i32 => Value::as_i32, [I32];
    i64 => Value::as_i64, [I64];
    f32 => Value::as_f32, [F32];
    f64 => Value::as_f64, [F64];
    Guid => |v: &Value| v.as_guid().map(Guid), [Guid];
    // A symbol or a string atom, read as text: either reads.
    String => |v: &Value| v.as_sym().or_else(|_| v.as_string()), [Sym, Str];
);

/// A string atom.
impl<S: AsRef<str>> From<Str<S>> for Value {
    fn from(s: Str<S>) -> Self {
        Self::string(s.0.as_ref())
    }
}

/// A GUID atom.
impl From<Guid> for Value {
    fn from(g: Guid) -> Self {
        Self::guid(&g.0)
    }
}

// ---- chrono integration ----

#[cfg(feature = "chrono")]
mod chrono_impls {
    use super::{read_opt, Elem, Error, ErrorCode, Result, Value};
    use chrono::{DateTime, NaiveDate, NaiveTime, Timelike, Utc};

    /// Day 0 of the engine's dates, and midnight of it in UTC, its timestamps'.
    const DATE_EPOCH: NaiveDate = match NaiveDate::from_ymd_opt(2000, 1, 1) {
        Some(d) => d,
        None => unreachable!(),
    };
    const EPOCH: DateTime<Utc> = DATE_EPOCH.and_time(NaiveTime::MIN).and_utc();

    /// A date atom.
    impl From<NaiveDate> for Value {
        fn from(d: NaiveDate) -> Self {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "chrono's dates span under 2^31 days either side of the epoch"
            )]
            let days = d.signed_duration_since(DATE_EPOCH).num_days() as i32;
            Self::date_days(days)
        }
    }
    /// A time atom, in whole milliseconds.
    impl From<NaiveTime> for Value {
        fn from(t: NaiveTime) -> Self {
            let ms = i64::from(t.num_seconds_from_midnight()) * 1000
                + (i64::from(t.nanosecond()) / 1_000_000);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a time of day, leap second included, is under 2^31 ms"
            )]
            let ms = ms as i32;
            Self::time_millis(ms)
        }
    }
    /// A timestamp atom.
    impl From<DateTime<Utc>> for Value {
        fn from(ts: DateTime<Utc>) -> Self {
            let delta = ts.signed_duration_since(EPOCH);
            // The engine timestamp is i64 nanoseconds (±~292 years from the
            // epoch). Dates outside that range can't be represented; saturate
            // toward the limit rather than silently collapsing to the epoch.
            // Avoid i64::MIN, which is the null sentinel.
            let ns = delta
                .num_nanoseconds()
                .unwrap_or(if delta.num_seconds() < 0 {
                    i64::MIN + 1
                } else {
                    i64::MAX
                });
            Self::timestamp_nanos(ns)
        }
    }

    /// A timespan atom. The engine's timespan is i64 nanoseconds (±~292
    /// years), which a `chrono::Duration` can exceed; such a duration
    /// saturates toward the limit, never reaching `i64::MIN`, the null.
    impl From<chrono::Duration> for Value {
        fn from(span: chrono::Duration) -> Self {
            let ns = span
                .num_nanoseconds()
                .unwrap_or(if span < chrono::Duration::zero() {
                    i64::MIN + 1
                } else {
                    i64::MAX
                });
            Self::timespan_nanos(ns)
        }
    }

    fn date(v: &Value) -> Result<NaiveDate> {
        let days = v.as_date_days()?;
        DATE_EPOCH
            .checked_add_signed(chrono::Duration::days(i64::from(days)))
            .ok_or_else(|| Error::msg(ErrorCode::Range, "date out of range"))
    }
    fn time(v: &Value) -> Result<NaiveTime> {
        let ms = u32::try_from(v.as_time_millis()?)
            .map_err(|_| Error::msg(ErrorCode::Range, "time out of range"))?;
        NaiveTime::from_num_seconds_from_midnight_opt(ms / 1000, (ms % 1000) * 1_000_000)
            .ok_or_else(|| Error::msg(ErrorCode::Range, "time out of range"))
    }
    fn timestamp(v: &Value) -> Result<DateTime<Utc>> {
        let ns = v.as_timestamp_nanos()?;
        EPOCH
            .checked_add_signed(chrono::Duration::nanoseconds(ns))
            .ok_or_else(|| Error::msg(ErrorCode::Range, "timestamp out of range"))
    }
    /// Every i64 nanosecond count fits a `chrono::Duration`, the null's
    /// included; read a timespan that may be null as `Option<chrono::Duration>`.
    fn timespan(v: &Value) -> Result<chrono::Duration> {
        Ok(chrono::Duration::nanoseconds(v.as_timespan_nanos()?))
    }

    atom_reads!(
        NaiveDate => date, [Date];
        NaiveTime => time, [Time];
        DateTime<Utc> => timestamp, [Timestamp];
        chrono::Duration => timespan, [Timespan];
    );
}
