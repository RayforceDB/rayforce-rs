//! Conversions between native Rust types and [`Value`] — the Rust analogue of
//! the Python `python_to_ray` / `ray_to_python` helpers.
//!
//! [`ToValue`] builds a `Value` from a Rust value; [`FromValue`] extracts one.
//! Bare `&str`/`String` map to **symbols** (matching the Python bindings); wrap
//! in [`Str`] for a string atom. [`Guid`] carries 16 raw bytes. With the
//! `chrono` feature, date/time/timestamp types convert directly, and a
//! timespan converts to and from `chrono::Duration`.

use crate::error::{Error, ErrorCode, Result};
use crate::kinds::{Kind, Vector};
use crate::types::{Elem, Type};
use crate::value::Value;
use crate::vector::sealed::Native;
use crate::vector::{B8, F64, I64};

/// Build a [`Value`] from a Rust value.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
pub trait ToValue {
    fn to_value(&self) -> Value;
}

/// Extract a Rust value from a [`Value`].
pub trait FromValue: Sized {
    fn from_value(v: &Value) -> Result<Self>;
}

/// Wrapper that maps a string to a **string atom** (`-RAY_STR`) rather than the
/// default symbol mapping of bare `&str`.
///
/// `Str` alone, `Str<String>`, is also the element marker of a string
/// vector: `Value<Vector<Str>>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Str<S: AsRef<str> = String>(pub S);

/// Wrapper carrying 16 raw GUID bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guid(pub [u8; 16]);

// ---- ToValue ----

impl<K: Kind> ToValue for Value<K> {
    fn to_value(&self) -> Value {
        self.into()
    }
}
impl ToValue for bool {
    fn to_value(&self) -> Value {
        Value::bool(*self)
    }
}
impl ToValue for u8 {
    fn to_value(&self) -> Value {
        Value::u8(*self)
    }
}
impl ToValue for i16 {
    fn to_value(&self) -> Value {
        Value::i16(*self)
    }
}
impl ToValue for i32 {
    fn to_value(&self) -> Value {
        Value::i32(*self)
    }
}
impl ToValue for i64 {
    fn to_value(&self) -> Value {
        Value::i64(*self)
    }
}
impl ToValue for f32 {
    fn to_value(&self) -> Value {
        Value::f32(*self)
    }
}
impl ToValue for f64 {
    fn to_value(&self) -> Value {
        Value::f64(*self)
    }
}
impl ToValue for str {
    fn to_value(&self) -> Value {
        Value::sym(self)
    }
}
impl ToValue for &str {
    fn to_value(&self) -> Value {
        Value::sym(self)
    }
}
impl ToValue for String {
    fn to_value(&self) -> Value {
        Value::sym(self)
    }
}
impl<S: AsRef<str>> ToValue for Str<S> {
    fn to_value(&self) -> Value {
        Value::string(self.0.as_ref())
    }
}
impl ToValue for Guid {
    fn to_value(&self) -> Value {
        Value::guid(&self.0)
    }
}
impl<T: ToValue> ToValue for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}
impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        match self {
            Some(v) => v.to_value(),
            None => Value::null(),
        }
    }
}

// ---- FromValue ----

impl FromValue for Value {
    fn from_value(v: &Value) -> Result<Self> {
        Ok(v.clone())
    }
}
impl FromValue for bool {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_bool()
    }
}
impl FromValue for u8 {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_u8()
    }
}
impl FromValue for i16 {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_i16()
    }
}
impl FromValue for i32 {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_i32()
    }
}
impl FromValue for i64 {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_i64()
    }
}
impl FromValue for f32 {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_f32()
    }
}
impl FromValue for f64 {
    fn from_value(v: &Value) -> Result<Self> {
        v.as_f64()
    }
}
impl FromValue for String {
    /// Accepts a symbol or a string atom.
    fn from_value(v: &Value) -> Result<Self> {
        match v.as_sym() {
            Ok(s) => Ok(s),
            Err(_) => v.as_string(),
        }
    }
}
impl FromValue for Guid {
    fn from_value(v: &Value) -> Result<Self> {
        Ok(Self(v.as_guid()?))
    }
}
impl<T: FromValue> FromValue for Option<T> {
    fn from_value(v: &Value) -> Result<Self> {
        if v.is_null() {
            Ok(None)
        } else {
            Ok(Some(T::from_value(v)?))
        }
    }
}

impl Value {
    /// Convenience: build a `Value` from any [`ToValue`].
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn new<T: ToValue>(v: T) -> Self {
        v.to_value()
    }

    /// Convenience: extract any [`FromValue`] from this value.
    pub fn extract<T: FromValue>(&self) -> Result<T> {
        T::from_value(self)
    }
}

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
/// read as null. One scan, then one copy.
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
    Ok(Value::vec(xs))
}

/// An `i64` atom. Refuses `i64::MIN`, the core's i64 null, with
/// [`ErrorCode::Range`]; [`Value::typed_null`] builds the null.
impl TryFrom<i64> for Value {
    type Error = Error;
    fn try_from(x: i64) -> Result<Self> {
        refuse_atom(x).map(Self::i64)
    }
}

/// An `f64` atom. Refuses NaN, the core's f64 null, with
/// [`ErrorCode::Range`]; [`Value::typed_null`] builds the null.
impl TryFrom<f64> for Value {
    type Error = Error;
    fn try_from(x: f64) -> Result<Self> {
        refuse_atom(x).map(Self::f64)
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
    use super::{read_opt, Elem, Error, ErrorCode, FromValue, Result, ToValue, Value};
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

    impl ToValue for NaiveDate {
        fn to_value(&self) -> Value {
            Value::from(*self)
        }
    }
    impl ToValue for NaiveTime {
        fn to_value(&self) -> Value {
            Value::from(*self)
        }
    }
    impl ToValue for DateTime<Utc> {
        fn to_value(&self) -> Value {
            Value::from(*self)
        }
    }
    impl ToValue for chrono::Duration {
        fn to_value(&self) -> Value {
            Value::from(*self)
        }
    }
    impl FromValue for NaiveDate {
        fn from_value(v: &Value) -> Result<Self> {
            Self::try_from(v)
        }
    }
    impl FromValue for NaiveTime {
        fn from_value(v: &Value) -> Result<Self> {
            Self::try_from(v)
        }
    }
    impl FromValue for DateTime<Utc> {
        fn from_value(v: &Value) -> Result<Self> {
            Self::try_from(v)
        }
    }
    impl FromValue for chrono::Duration {
        fn from_value(v: &Value) -> Result<Self> {
            Self::try_from(v)
        }
    }
}
