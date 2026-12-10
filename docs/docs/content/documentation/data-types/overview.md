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

- **Atoms** — a single scalar: `Value::try_from(42)?`, `Value::try_from(3.5)?`,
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

A `Value` can carry its shape in its Rust type: `Value<Vector<I64>>`,
`Value<List>`, `Value<Dict>`, `Value<Table>`, `Value<Lambda>`. The constructors
return the typed handle, so `Value::vec(&[1i64, 2, 3])` is a
`Value<Vector<I64>>` and its methods (`as_slice`, `push`, …) need no runtime
check. Plain `Value` is `Value<Any>`, a value whose shape is not known yet, such
as what `eval` returns. `into_any()` (or `Value::from`) widens a typed handle to
`Value`; `try_into()` narrows a `Value` back and fails on a different shape;
`downcast_ref::<K>()` borrows it as `&Value<K>` when it is one.

`.ty()` answers a value's `Type`, which prints as the engine's `type` builtin
names it: `i64` for an `I64` atom, `I64` for an `I64` vector. Classify with
`.ty()`, or test a shape with `downcast_ref`.

## Type summary

| Type | `Elem` | Atom constructor | Vector constructor | Reader |
|------|--------|------------------|--------------------|--------|
| [B8 (bool)](boolean.md) | `B8` | `Value::from(b)` | `Value::bool_vec(&[..])` | `as_bool` / `as_slice` |
| [U8](integers.md) | `U8` | `Value::u8(x)` | `Value::vec(&[..u8])` | `as_u8` / `as_slice` |
| [I16](integers.md) | `I16` | `Value::i16(x)` | `Value::vec(&[..i16])` | `as_i16` / `as_slice` |
| [I32](integers.md) | `I32` | `Value::i32(x)` | `Value::vec(&[..i32])` | `as_i32` / `as_slice` |
| [I64](integers.md) | `I64` | `Value::try_from(x)?` | `Value::vec(&[..i64])` | `as_i64` / `as_slice` |
| [F32](float.md) | `F32` | `Value::f32(x)` | `Value::vec(&[..f32])` | `as_f32` / `as_slice` |
| [F64](float.md) | `F64` | `Value::try_from(x)?` | `Value::vec(&[..f64])` | `as_f64` / `as_slice` |
| [Date](temporal.md) | `Date` | `Value::date_days(i32)` | `Value::<Vector<Date>>::with_capacity(n)` | `as_date_days` / `as_slice` |
| [Time](temporal.md) | `Time` | `Value::time_millis(i32)` | `Value::<Vector<Time>>::with_capacity(n)` | `as_time_millis` / `as_slice` |
| [Timestamp](temporal.md) | `Timestamp` | `Value::timestamp_nanos(i64)` | `Value::<Vector<Timestamp>>::with_capacity(n)` | `as_timestamp_nanos` / `as_slice` |
| [GUID](guid.md) | `Guid` | `Value::guid(&[u8;16])` | `Value::guid_vec(&[..])` | `as_guid` / `as_slice` |
| [Symbol](symbol.md) | `Sym` | `Value::sym(&str)` | `Value::sym_vec(&[..])` | `as_sym` |
| [String](string.md) | `Str` | `Value::string(&str)` | `Value::str_vec(&[..])` | `as_string` |
| [Timespan](temporal.md) | `Timespan` | `Value::timespan_nanos(i64)` | `Value::<Vector<Timespan>>::with_capacity(n)` | `as_timespan_nanos` / `as_slice` |
| [List](list.md) | — | `Value::<List>::try_from([..])?` | — | `get` |
| [Dict](dict.md) | — | `Value::dict(keys, values)` | — | `get` |
| [Table](../table/overview.md) | — | `Value::table(..)` | — | `column(..)` |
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
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::Elem;
# Runtime::scope(|rt| {
assert!(Value::typed_null(Elem::I64)?.is_null());
assert!(Value::typed_null(Elem::F64)?.is_null());
# Ok(())
# }).unwrap();
```

In Rust a null atom reads as `None` through an `Option<T>` of its own type, and
`Value::typed_null` builds one; `Value::try_from(i64::MIN)` is refused, so a
number meant as data never turns into a null.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::Elem;
# Runtime::scope(|rt| {
assert_eq!(Option::<i64>::try_from(&Value::typed_null(Elem::I64)?)?, None);
assert!(Value::try_from(i64::MIN).is_err());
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
