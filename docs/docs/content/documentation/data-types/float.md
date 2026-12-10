# :material-decimal: Float

Rayforce provides two IEEE-754 floating-point types: single-precision `F32` and
double-precision `F64`.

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
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let a = Value::f32(1.25);
let b = Value::try_from(3.5)?;

assert_eq!(a.as_f32()?, 1.25);
assert_eq!(b.as_f64()?, 3.5);
# Ok(())
# }).unwrap();
```

Readers are type-checked: an `F64` will not read back as an `F32` or an `I64`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
assert!(Value::try_from(5.0)?.as_i64().is_err());
# Ok(())
# }).unwrap();
```

## NaN is null

The float null is `NaN`, so `Value::try_from(f64::NAN)` is refused with a
`range` error. `Value::typed_null(Elem::F64)` builds the null, which reads as
`None` through `Option<f64>`:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::Elem;
# Runtime::scope(|rt| {
let null = Value::typed_null(Elem::F64)?;
assert!(null.is_null());
assert_eq!(Option::<f64>::try_from(&null)?, None);
assert!(Value::try_from(f64::NAN).is_err());
# Ok(())
# }).unwrap();
```

!!! note "Comparisons follow IEEE semantics"
    Because the null *is* `NaN`, it is never equal to itself. Use
    `is_null()` (atoms) or `is_null_at(idx)` (vectors) to test for nulls
    rather than an equality check.

## Vectors

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let f = Value::vec(&[1.0f64, 2.0, 3.0]);
assert_eq!(f.as_slice(), &[1.0, 2.0, 3.0]);

let g = Value::vec(&[1.5f32, 2.5]);
assert_eq!(g.as_slice(), &[1.5, 2.5]);
# Ok(())
# }).unwrap();
```

`as_slice()` is zero-copy and its element type comes from the vector's kind:
`f` is a `Value<Vector<F64>>` and reads as `&[f64]`, so an `F64` vector cannot
be read as `F32`. A literal like `1.0` defaults to `f64`; write `1.0f32`
for single precision.

See [Vectors](vector.md) for the full set of vector operations.
