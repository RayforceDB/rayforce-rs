# :material-clock-outline: Temporal

Rayforce has three temporal types measured against a **2000-01-01** epoch, and
a timespan, a signed duration. Each is a Rust type of the same name, the core's
value with its null, whose `get()` answers the raw count:

| Type | `get()` answers | Null | Vector kind |
|------|-----------------|------|-------------|
| `Date` | `i32` days since 2000-01-01 | `i32::MIN` | `Vector<Date>` |
| `Time` | `i32` milliseconds since midnight | `i32::MIN` | `Vector<Time>` |
| `Timestamp` | `i64` nanoseconds since 2000-01-01 UTC | `i64::MIN` | `Vector<Timestamp>` |
| `Timespan` | `i64` nanoseconds, signed | `i64::MIN` | `Vector<Timespan>` |

/// note | Assume a live runtime
```rust
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## Raw counts

`TryFrom` builds each type from its count, refusing the null's reserved value,
and `get()` reads the count back, `None` for the null.

```rust
# use rayforce::{Date, Runtime, Time, Timespan, Timestamp, Value};
# Runtime::scope(|rt| {
let d = Value::from(Date::try_from(9000)?);
assert_eq!(Date::try_from(&d)?.get(), Some(9000));
let t = Value::from(Time::try_from(3_600_000)?);
assert_eq!(Time::try_from(&t)?.get(), Some(3_600_000));
let ts = Value::from(Timestamp::try_from(1_000_000_000)?);
assert_eq!(Timestamp::try_from(&ts)?.get(), Some(1_000_000_000));
let span = Value::from(Timespan::try_from(-1_500)?);
assert_eq!(Timespan::try_from(&span)?.get(), Some(-1_500));

assert_eq!(Timespan::try_from(&Value::from(Timespan::NULL))?.get(), None);
# Ok(())
# }).unwrap();
```

A timespan is what subtracting two timestamps yields, and what a q timespan
decodes to.

## Chrono conversions

With the `chrono` feature, which is off by default (`features = ["chrono"]`),
the temporal types convert to and from `chrono`'s,
with the epoch shift handled for you: `NaiveDate` and `Date`, `NaiveTime` and
`Time`, `DateTime<Utc>` and `Timestamp`, `chrono::Duration` and `Timespan`.
Into a temporal type is `TryFrom`, which refuses a value outside the type's
range, such as a duration past the ±292 years an `i64` of nanoseconds holds;
nothing saturates. Out is `TryFrom` into an `Option`, so the null comes out as
`None`.

```rust
# use rayforce::{Date, Runtime, Time, Timespan, Timestamp, Value};
# #[cfg(feature = "chrono")]
# Runtime::scope(|rt| {
use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone, Utc};

let d = NaiveDate::from_ymd_opt(2021, 6, 15).unwrap();
let atom = Value::from(Date::try_from(d)?);
assert_eq!(Option::<NaiveDate>::try_from(Date::try_from(&atom)?)?, Some(d));

let t = NaiveTime::from_hms_milli_opt(13, 30, 45, 250).unwrap();
assert_eq!(Option::<NaiveTime>::try_from(Time::try_from(t)?)?, Some(t));

let ts = Utc.with_ymd_and_hms(2021, 6, 15, 13, 30, 45).unwrap();
assert_eq!(Option::<DateTime<Utc>>::try_from(Timestamp::try_from(ts)?)?, Some(ts));

let span = chrono::Duration::milliseconds(-250);
assert_eq!(Option::<chrono::Duration>::try_from(Timespan::try_from(span)?)?, Some(span));

assert_eq!(Option::<NaiveDate>::try_from(Date::NULL)?, None);
assert!(Timespan::try_from(chrono::Duration::days(300 * 365)).is_err());
# Ok(())
# }).unwrap();
```

## Vectors

A temporal vector is a `Value<Vector<Date>>`, `Value<Vector<Time>>`,
`Value<Vector<Timestamp>>` or `Value<Vector<Timespan>>`, and its zero-copy
`as_slice()` is a slice of the type. A value of another kind is rejected when
it is narrowed to one:

```rust
# use rayforce::{Date, Runtime, Timestamp, Value, Vector};
# Runtime::scope(|rt| {
let mut days = Value::<Vector<Date>>::with_capacity(2);
days.push(Date::try_from(0)?)?; // 2000-01-01
days.push(Date::NULL)?;
assert_eq!(days.iter().map(Date::get).collect::<Vec<_>>(), [Some(0), None]);

let v: Value = Value::try_from([1i64, 2, 3])?;
assert!(Value::<Vector<Date>>::try_from(v.clone()).is_err());
assert!(Value::<Vector<Timestamp>>::try_from(v).is_err());
# Ok(())
# }).unwrap();
```

!!! tip "Everything is relative to 2000-01-01"
    Unlike Unix time (epoch 1970), Rayforce dates and timestamps count from
    2000-01-01. The `chrono` conversions adjust automatically; the raw counts
    do not — pass an already-relative offset.
