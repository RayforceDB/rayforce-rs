# :octicons-database-16: Data Types

Rayforce exposes RayforceDB's value model to Rust through a single, uniform
handle: every piece of data — an integer atom, a float vector, a dictionary, a
whole table — is a [`Value`](values.md). A `Value` is a thin, reference-counted
handle onto memory owned by the engine, so cloning one is cheap and never copies
the payload.

/// note | Assume a live runtime
A single `Runtime` must be alive for the whole process before you touch any
`Value`. Every example below assumes you have already written:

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

## The value model

Values fall into a few shapes:

- **Atoms** — a single scalar: `Value::i64(42)`, `Value::f64(3.5)`,
  `Value::sym("AAPL")`. Their type is `Type::Atom(elem)`.
- **Vectors** — a homogeneous, contiguous buffer of one element type:
  `Value::vec(&[1i64, 2, 3])`. Their type is `Type::Vector(elem)`, with the
  same element type `elem` as the matching atom.
- **List** — a heterogeneous, ordered collection of `Value`s (`Type::List`).
- **Dict** — a keys-vector → values mapping (`Type::Dict`).
- **Table** — a columnar dict of named vectors (`Type::Table`). See
  [Table](../table/overview.md).
- **Function** — a user-defined lambda (`Type::Lambda`). See
  [Functions](functions.md).

`.ty()` answers a value's `Type`, which prints as the engine's `type` builtin
names it: `i64` for an `I64` atom, `I64` for an `I64` vector. Classify with
`.ty()`, or with `.is_atom()`, `.is_vec()`, `.is_list()`, `.is_dict()`,
`.is_table()`.

## Type summary

| Type | `Elem` | Atom constructor | Vector constructor | Reader |
|------|--------|------------------|--------------------|--------|
| [B8 (bool)](boolean.md) | `B8` | `Value::bool(b)` | `Value::bool_vec(&[..])` | `as_bool` / `bool_slice` |
| [U8](integers.md) | `U8` | `Value::u8(x)` | `Value::vec(&[..u8])` | `as_u8` / `as_slice::<u8>` |
| [I16](integers.md) | `I16` | `Value::i16(x)` | `Value::vec(&[..i16])` | `as_i16` / `as_slice::<i16>` |
| [I32](integers.md) | `I32` | `Value::i32(x)` | `Value::vec(&[..i32])` | `as_i32` / `as_slice::<i32>` |
| [I64](integers.md) | `I64` | `Value::i64(x)` | `Value::vec(&[..i64])` | `as_i64` / `as_slice::<i64>` |
| [F32](float.md) | `F32` | `Value::f32(x)` | `Value::vec(&[..f32])` | `as_f32` / `as_slice::<f32>` |
| [F64](float.md) | `F64` | `Value::f64(x)` | `Value::vec(&[..f64])` | `as_f64` / `as_slice::<f64>` |
| [Date](temporal.md) | `Date` | `Value::date_days(i32)` | — | `as_date_days` / `date_days_slice` |
| [Time](temporal.md) | `Time` | `Value::time_millis(i32)` | — | `as_time_millis` / `time_millis_slice` |
| [Timestamp](temporal.md) | `Timestamp` | `Value::timestamp_nanos(i64)` | — | `as_timestamp_nanos` / `timestamp_nanos_slice` |
| [GUID](guid.md) | `Guid` | `Value::guid(&[u8;16])` | — | `as_guid` |
| [Symbol](symbol.md) | `Sym` | `Value::sym(&str)` | `Value::sym_vec(&[..])` | `as_sym` |
| [String](string.md) | `Str` | `Value::string(&str)` | `Value::str_vec(&[..])` | `as_string` |
| [Timespan](temporal.md) | `Timespan` | `Value::timespan_nanos(i64)` | — | `as_timespan_nanos` / `timespan_nanos_slice` |
| [List](list.md) | — | `Value::list(&[..])` | — | `get` |
| [Dict](dict.md) | — | `Value::dict(keys, values)` | — | `dict_get` |
| [Table](../table/overview.md) | — | `Table::new(..)` | — | `column(..)` |
| [Function](functions.md) | — | `Fn::new("(fn …)")` | — | `call` / `apply` |

!!! tip "Integer literals default to `i32`"
    A bare literal like `42` is `i32` in Rust. Annotate the element type when you
    build non-`i32` vectors: `Value::vec(&[1i64, 2, 3])`, not `Value::vec(&[1, 2, 3])`
    if you want `I64`.

## Null handling

Each type has a designated null. For the signed integers and floats the null is
the type's sentinel: `i16::MIN`, `i32::MIN`, `i64::MIN`, and `NaN` for floats.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert!(Value::i64(i64::MIN).is_null());
assert!(Value::f64(f64::NAN).is_null());
# Ok(())
# }).unwrap();
```

In Rust these map cleanly onto `Option<T>`: a `None` becomes a typed null and a
null `Value` extracts back to `None`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let none: Option<i64> = None;
assert!(none.to_value().is_null());
assert_eq!(Value::i64(i64::MIN).extract::<Option<i64>>()?, None);
# Ok(())
# }).unwrap();
```

Vector nulls are in-band too: an element is null when it holds its type's
sentinel, so a buffer handed to `Value::vec` that already contains one is null
from construction, and the empty symbol / empty string is the symbol / string
null. See [Vectors](vector.md#nulls) for how `is_null_at`, `get` and `set_null`
behave.

Continue with [Values & Conversions](values.md) for how `Value` interoperates
with native Rust types.
