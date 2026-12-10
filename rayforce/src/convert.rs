//! Conversions between native Rust types and [`Value`] — the Rust analogue of
//! the Python `python_to_ray` / `ray_to_python` helpers.
//!
//! [`ToValue`] builds a `Value` from a Rust value; [`FromValue`] extracts one.
//! Bare `&str`/`String` map to **symbols** (matching the Python bindings); wrap
//! in [`Str`] for a string atom. [`Guid`] carries 16 raw bytes. With the
//! `chrono` feature, date/time/timestamp types convert directly, and a
//! timespan converts to and from `chrono::Duration`.

// `Error` is only constructed by the chrono conversions below.
use crate::error::Result;
#[cfg(feature = "chrono")]
use crate::error::{Error, ErrorCode};
use crate::kinds::Kind;
use crate::value::Value;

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

// ---- chrono integration ----

#[cfg(feature = "chrono")]
mod chrono_impls {
    use super::{Error, ErrorCode, FromValue, Result, ToValue, Value};
    use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Timelike, Utc};

    /// Day 0 of the engine's dates, and midnight of it in UTC, its timestamps'.
    const DATE_EPOCH: NaiveDate = match NaiveDate::from_ymd_opt(2000, 1, 1) {
        Some(d) => d,
        None => unreachable!(),
    };
    const EPOCH: DateTime<Utc> = DATE_EPOCH.and_time(NaiveTime::MIN).and_utc();

    impl ToValue for NaiveDate {
        fn to_value(&self) -> Value {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "chrono's dates span under 2^31 days either side of the epoch"
            )]
            let days = self.signed_duration_since(DATE_EPOCH).num_days() as i32;
            Value::date_days(days)
        }
    }
    impl ToValue for NaiveTime {
        fn to_value(&self) -> Value {
            let ms = i64::from(self.num_seconds_from_midnight()) * 1000
                + (i64::from(self.nanosecond()) / 1_000_000);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a time of day, leap second included, is under 2^31 ms"
            )]
            let ms = ms as i32;
            Value::time_millis(ms)
        }
    }
    impl ToValue for DateTime<Utc> {
        fn to_value(&self) -> Value {
            let delta = self.signed_duration_since(EPOCH);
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
            Value::timestamp_nanos(ns)
        }
    }

    /// A timespan atom. The engine's timespan is i64 nanoseconds (±~292
    /// years), which a `chrono::Duration` can exceed; such a duration
    /// saturates toward the limit, never reaching `i64::MIN`, the null.
    impl ToValue for chrono::Duration {
        fn to_value(&self) -> Value {
            let ns = self.num_nanoseconds().unwrap_or(if *self < Self::zero() {
                i64::MIN + 1
            } else {
                i64::MAX
            });
            Value::timespan_nanos(ns)
        }
    }

    impl FromValue for NaiveDate {
        fn from_value(v: &Value) -> Result<Self> {
            let days = v.as_date_days()?;
            DATE_EPOCH
                .checked_add_signed(chrono::Duration::days(i64::from(days)))
                .ok_or_else(|| Error::msg(ErrorCode::Range, "date out of range"))
        }
    }
    impl FromValue for NaiveTime {
        fn from_value(v: &Value) -> Result<Self> {
            let ms = u32::try_from(v.as_time_millis()?)
                .map_err(|_| Error::msg(ErrorCode::Range, "time out of range"))?;
            Self::from_num_seconds_from_midnight_opt(ms / 1000, (ms % 1000) * 1_000_000)
                .ok_or_else(|| Error::msg(ErrorCode::Range, "time out of range"))
        }
    }
    impl FromValue for DateTime<Utc> {
        fn from_value(v: &Value) -> Result<Self> {
            let ns = v.as_timestamp_nanos()?;
            EPOCH
                .checked_add_signed(chrono::Duration::nanoseconds(ns))
                .ok_or_else(|| Error::msg(ErrorCode::Range, "timestamp out of range"))
        }
    }
    /// Every i64 nanosecond count fits a `chrono::Duration`. Extract a column
    /// that may hold nulls as `Option<chrono::Duration>`: a null element boxes
    /// as the untyped null, which is `None` there and an `Err` here.
    impl FromValue for chrono::Duration {
        fn from_value(v: &Value) -> Result<Self> {
            Ok(Self::nanoseconds(v.as_timespan_nanos()?))
        }
    }

    // Silence unused-import warnings when only some traits are exercised.
    #[allow(unused_imports)]
    use {Datelike as _, Timelike as _};
}
