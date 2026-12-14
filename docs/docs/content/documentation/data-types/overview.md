# :octicons-database-16: Data Types

Rayforce exposes RayforceDB's value model to Rust through a single, uniform
handle: every piece of data — an integer atom, a float vector, a dictionary, a
whole table — is a [`Value`](values.md). A `Value` is a thin, reference-counted
handle onto memory owned by the engine, so cloning one is cheap and never copies
the payload. The API reference is on docs.rs:
[`Value`](https://docs.rs/rayforce/2/rayforce/struct.Value.html), whose page lists
every conversion, and each element type, such as
[`I64`](https://docs.rs/rayforce/2/rayforce/types/struct.I64.html).

/// note | Assume a live runtime
Every `Value` but `Value::null()` exists only inside `Runtime::scope`, on the
scope's thread. Every example below assumes you have already written:

```rust
use rayforce::types::{
    Date, Guid, Time, Timespan, Timestamp, Vector, B8, F32, F64, I16, I32, I64, U8,
};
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
  `Value::try_from(sym("AAPL"))?`. Their type is `Type::Atom(elem)`.
- **Vectors** — a homogeneous, contiguous buffer of one element type:
  `Value::<Vector<I64>>::try_from([1i64, 2, 3])?`. Their type is `Type::Vector(elem)`, with the
  same element type `elem` as the matching atom.
- **List** — a heterogeneous, ordered collection of `Value`s (`Type::List`).
- **Dict** — a keys-vector → values mapping (`Type::Dict`).
- **Table** — a columnar dict of named vectors (`Type::Table`). See
  [Table](../table/overview.md).
- **Function** — a user-defined lambda (`Type::Lambda`). See
  [Functions](functions.md).

A `Value` can carry its shape in its Rust type: `Value<Vector<I64>>`,
`Value<List>`, `Value<Dict>`, `Value<Table>`, `Value<Lambda>`. The constructors
return the typed handle, so `Value::<Vector<I64>>::try_from([1i64, 2, 3])?` is a
`Value<Vector<I64>>` and its methods (`with_slice`, `push`, …) check no kind
when called. Plain `Value` is `Value<Any>`, a value whose shape is not known yet, such
as what `eval` returns. `into_any()` (or `Value::from`) widens a typed handle to
`Value`; `try_into()` narrows a `Value` back and fails on a different shape;
`downcast_ref::<K>()` borrows it as `&Value<K>` when it is one.

`.ty()` answers a value's `Type`, which prints as the engine's `type` builtin
names it: `i64` for an `I64` atom, `I64` for an `I64` vector. Classify with
`.ty()`, or test a shape with `downcast_ref`.

## Type summary

Each fixed-width element type is a Rust type of the same name, the core's value
with its null: an atom builds with `Value::from(x)` and reads back with
`X::try_from(&value)`, and a vector builds from a `Vec`, array or slice of them
with `From`. `i64`, `f64` and `bool` also convert directly.

| Type | Atom | Vector | Read |
|------|------|--------|------|
| [B8 (bool)](boolean.md) | `Value::from(true)` | `Value::<Vector<B8>>::from([true, false])` | `bool::try_from(&v)` / `with_slice` |
| [U8](integers.md) | `Value::from(U8::from(x))` | `Value::<Vector<U8>>::from(xs)` | `u8::try_from(&v)` / `with_slice` |
| [I16](integers.md) | `Value::from(I16::try_from(x)?)` | `Value::<Vector<I16>>::from(xs)` | `i16::try_from(&v)` / `with_slice` |
| [I32](integers.md) | `Value::from(I32::try_from(x)?)` | `Value::<Vector<I32>>::from(xs)` | `i32::try_from(&v)` / `with_slice` |
| [I64](integers.md) | `Value::try_from(x)?` | `Value::<Vector<I64>>::try_from([1i64, 2])?` | `i64::try_from(&v)` / `with_slice` |
| [F32](float.md) | `Value::from(F32::try_from(x)?)` | `Value::<Vector<F32>>::from(xs)` | `f32::try_from(&v)` / `with_slice` |
| [F64](float.md) | `Value::try_from(x)?` | `Value::<Vector<F64>>::try_from([1.5, 2.5])?` | `f64::try_from(&v)` / `with_slice` |
| [Date](temporal.md) | `Value::from(Date::try_from(days)?)` | `Value::<Vector<Date>>::from(xs)` | `Date::try_from(&v)` / `with_slice` |
| [Time](temporal.md) | `Value::from(Time::try_from(ms)?)` | `Value::<Vector<Time>>::from(xs)` | `Time::try_from(&v)` / `with_slice` |
| [Timestamp](temporal.md) | `Value::from(Timestamp::try_from(ns)?)` | `Value::<Vector<Timestamp>>::from(xs)` | `Timestamp::try_from(&v)` / `with_slice` |
| [Timespan](temporal.md) | `Value::from(Timespan::try_from(ns)?)` | `Value::<Vector<Timespan>>::from(xs)` | `Timespan::try_from(&v)` / `with_slice` |
| [GUID](guid.md) | `Value::from(Guid::try_from(bytes)?)` | `Value::<Vector<Guid>>::from(xs)` | `Guid::try_from(&v)` / `with_slice` |
| [Symbol](symbol.md) | `Value::try_from(sym("x"))?` | `Value::<Vector<Sym>>::try_from([sym("x")])?` | `String::try_from(&v)` / `get` |
| [String](string.md) | `Value::try_from(string("x"))?` | `Value::<Vector<Str>>::try_from([string("x")])?` | `String::try_from(&v)` / `get` |
| [List](list.md) | `Value::<List>::try_from([..])?` | — | `get` |
| [Dict](dict.md) | `Value::dict(keys, values)?` | — | `get` |
| [Table](../table/overview.md) | `Value::table(..)?` | — | `column(..)` |
| [Function](functions.md) | `rt.eval("(fn …)")?.try_into()?` | — | `call` / `apply` |

!!! tip "An unsuffixed literal is an `i64` or an `f64`"
    Only `i64` and `f64` convert directly, so `Value::try_from(42)?` is an i64
    atom, as the engine's own `42` is. Other widths go through their type:
    `Value::from(I32::try_from(42)?)`.

## Null handling

Each type has a designated null, stored in-band: the type's minimum for the
signed integers and the temporal types, NaN for floats, sixteen zero bytes for
a GUID, the empty symbol or string. Each Rust type names its null, `I64::NULL`,
and `get()` answers `None` for it; `TryFrom` refuses the reserved value, so a
number meant as data never turns into a null.

```rust
# use rayforce::types::{F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(Value::from(I64::NULL).is_null());
assert!(Value::from(F64::NULL).is_null());
assert_eq!(Option::<i64>::try_from(&Value::from(I64::NULL))?, None);
assert!(Value::try_from(i64::MIN).is_err());
# Ok(())
# }).unwrap();
```

See [Values](values.md#nulls) for the full table of the core's null rules and
[Vectors](vector.md#nulls) for nulls in a vector.

Continue with [Values & Conversions](values.md) for how `Value` interoperates
with native Rust types.
