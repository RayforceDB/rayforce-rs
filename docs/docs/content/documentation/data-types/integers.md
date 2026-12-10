# :material-numeric: Integers

Rayforce has four integer types: the unsigned byte `U8` plus three signed widths
`I16`, `I32`, and `I64`. Each has an atom constructor, a typed reader, and a
contiguous vector form.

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

## Atoms

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let a = Value::u8(255);
let b = Value::i16(-12345);
let c = Value::i32(2_000_000_000);
let d = Value::i64(i64::MAX);

assert_eq!(a.as_u8()?, 255);
assert_eq!(b.as_i16()?, -12345);
assert_eq!(c.as_i32()?, 2_000_000_000);
assert_eq!(d.as_i64()?, i64::MAX);
# Ok(())
# }).unwrap();
```

Readers are type-checked and return `rayforce::Result<T>`; asking for the wrong
width is an error rather than a silent cast:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert!(Value::i64(5).as_i32().is_err());
# Ok(())
# }).unwrap();
```

## Null sentinels

The null of each signed integer is its `MIN` value. There is no unsigned null.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert!(Value::i16(i16::MIN).is_null());
assert!(Value::i32(i32::MIN).is_null());
assert!(Value::i64(i64::MIN).is_null());
assert!(!Value::i64(0).is_null());
# Ok(())
# }).unwrap();
```

Pair this with `Option<T>` for ergonomic null handling (see
[Values & Conversions](values.md)):

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::i64(i64::MIN).extract::<Option<i64>>()?, None);
# Ok(())
# }).unwrap();
```

## Vectors

`Value::vec(&[T])` builds a homogeneous integer vector with a single bulk copy.
Annotate the element type — a bare literal defaults to `i32`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let v = Value::vec(&[1i64, 2, 3, 4, 5]);
assert_eq!(v.len(), 5);
assert_eq!(v.as_slice(), &[1, 2, 3, 4, 5]);

let bytes = Value::vec(&[1u8, 2, 3]);
let shorts = Value::vec(&[-1i16, 0, 1]);
let words = Value::vec(&[10i32, 20]);
# Ok(())
# }).unwrap();
```

`as_slice()` is zero-copy. The element type is part of the vector's kind, so
reading a value of unknown kind narrows it first, and a mismatched element type
is rejected there:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value,
#     Vector, I32};
# Runtime::scope(|rt| {
let v = Value::vec(&[1i64, 2, 3]).into_any();
assert!(Value::<Vector<I32>>::try_from(v).is_err());
# Ok(())
# }).unwrap();
```

!!! tip "Annotate non-`i32` vectors"
    `Value::vec(&[1, 2, 3])` is an `I32` vector. For `I64` write
    `Value::vec(&[1i64, 2, 3])`; for `I16` write `Value::vec(&[1i16, 2, 3])`.

See [Vectors](vector.md) for indexing, mutation, slicing, and nulls.
