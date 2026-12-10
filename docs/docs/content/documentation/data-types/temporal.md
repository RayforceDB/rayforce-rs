# :material-clock-outline: Temporal

Rayforce has three temporal types measured against a **2000-01-01** epoch, and
a timespan, a signed duration:

| Type | Unit | Atom constructor | Reader | Vector kind |
|------|------|------------------|--------|--------------|
| `Date` | days since 2000-01-01 | `Value::date_days(i32)` | `as_date_days` | `Vector<Date>` |
| `Time` | milliseconds since midnight | `Value::time_millis(i32)` | `as_time_millis` | `Vector<Time>` |
| `Timestamp` | nanoseconds since 2000-01-01 UTC | `Value::timestamp_nanos(i64)` | `as_timestamp_nanos` | `Vector<Timestamp>` |
| `Timespan` | nanoseconds, signed | `Value::timespan_nanos(i64)` | `as_timespan_nanos` | `Vector<Timespan>` |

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

## Raw constructors and readers

The raw integer forms are the lowest-level interface. They store and read the
underlying offset directly.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::date_days(9000).as_date_days()?, 9000);
assert_eq!(Value::time_millis(3_600_000).as_time_millis()?, 3_600_000);
assert_eq!(
    Value::timestamp_nanos(1_000_000_000).as_timestamp_nanos()?,
    1_000_000_000,
);
assert_eq!(Value::timespan_nanos(-1_500).as_timespan_nanos()?, -1_500);
# Ok(())
# }).unwrap();
```

Note the widths: `Date` and `Time` carry an `i32` offset, while `Timestamp`
and `Timespan` carry an `i64` (nanoseconds need the extra range).

A timespan is what subtracting two timestamps yields, and what a q timespan
decodes to. Its null is `i64::MIN`, as for a timestamp.

## Chrono conversions

With the default `chrono` feature enabled the temporal types convert to and from
`chrono` calendar types, with the epoch shift handled for you.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};
use rayforce::{ToValue, FromValue};

let d = NaiveDate::from_ymd_opt(2021, 6, 15).unwrap();
assert_eq!(d.to_value().extract::<NaiveDate>()?, d);

let t = NaiveTime::from_hms_milli_opt(13, 30, 45, 250).unwrap();
assert_eq!(t.to_value().extract::<NaiveTime>()?, t);

let ts = Utc.with_ymd_and_hms(2021, 6, 15, 13, 30, 45).unwrap();
assert_eq!(ts.to_value().extract::<chrono::DateTime<Utc>>()?, ts);

let span = chrono::Duration::milliseconds(-250);
assert_eq!(span.to_value().extract::<chrono::Duration>()?, span);
# Ok(())
# }).unwrap();
```

The mapping is `NaiveDate` ↔ `Date`, `NaiveTime` ↔ `Time`,
`DateTime<Utc>` ↔ `Timestamp`, and `chrono::Duration` ↔ `Timespan`. A
`chrono::Duration` past the ±~292 years an i64 of nanoseconds holds
saturates to that limit.

## Vectors

A temporal vector is a `Value<Vector<Date>>`, `Value<Vector<Time>>`,
`Value<Vector<Timestamp>>` or `Value<Vector<Timespan>>`, and its zero-copy
`as_slice()` returns the raw offset buffer. A value of another kind is rejected
when it is narrowed to one:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value,
#     Date, Timestamp, Vector};
# Runtime::scope(|rt| {
let mut days = Value::<Vector<Date>>::with_capacity(2);
days.push(0)?; // 2000-01-01
days.push(1)?;
assert_eq!(days.as_slice(), &[0, 1]);

let v = Value::vec(&[1i64, 2, 3]).into_any();
assert!(Value::<Vector<Date>>::try_from(v.clone()).is_err());
assert!(Value::<Vector<Timestamp>>::try_from(v).is_err());
# Ok(())
# }).unwrap();
```

- `Vector<Date>` and `Vector<Time>` read as `&[i32]`.
- `Vector<Timestamp>` and `Vector<Timespan>` read as `&[i64]`.

!!! tip "Everything is relative to 2000-01-01"
    Unlike Unix time (epoch 1970), Rayforce dates and timestamps count from
    2000-01-01. The `chrono` conversions adjust automatically; the raw
    `*_days` / `*_nanos` constructors do not — pass an already-relative offset.
