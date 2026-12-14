# :material-decimal: Float

Rayforce provides two IEEE-754 floating-point types: single-precision `F32` and
double-precision `F64`. Each is a Rust type of the same name, the core's value
with its null.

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

An `f64` converts into a value directly; an `f32` goes through its type,
`F32::try_from(x)?`.

```rust
# use rayforce::types::F32;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let a = Value::from(F32::try_from(1.25)?);
let b = Value::try_from(3.5)?;

assert_eq!(f32::try_from(&a)?, 1.25);
assert_eq!(f64::try_from(&b)?, 3.5);
# Ok(())
# }).unwrap();
```

Reads are type-checked: an `F64` will not read back as an `F32` or an `I64`.

```rust
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(i64::try_from(&Value::try_from(5.0)?).is_err());
# Ok(())
# }).unwrap();
```

## NaN is null

The float null is NaN — every NaN — so `Value::try_from(f64::NAN)` and
`F64::try_from(f64::NAN)` are refused with a `range` error. `F64::NULL` names
the null, which reads as `None` through `get()` and `Option<f64>`:

```rust
# use rayforce::types::F64;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let null = Value::from(F64::NULL);
assert!(null.is_null());
assert_eq!(Option::<f64>::try_from(&null)?, None);
assert_eq!(F64::try_from(&null)?.get(), None);
assert!(Value::try_from(f64::NAN).is_err());
# Ok(())
# }).unwrap();
```

!!! note "Two nulls are equal"
    `F64` compares what `get()` answers, so `F64::NULL == F64::NULL` holds,
    where `f64::NAN == f64::NAN` does not. `F32` and `F64` are `PartialEq` and
    `PartialOrd` only.

## Vectors

```rust
# use rayforce::types::{Vector, F32, F64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let f = Value::<Vector<F64>>::try_from([1.0f64, 2.0, 3.0])?;
assert_eq!(f.iter().map(F64::get).collect::<Vec<_>>(), [Some(1.0), Some(2.0), Some(3.0)]);

let g = Value::<Vector<F32>>::from([F32::try_from(1.5)?, F32::NULL]);
assert_eq!(g.iter().map(F32::get).collect::<Vec<_>>(), [Some(1.5), None]);
# Ok(())
# }).unwrap();
```

`with_slice` is zero-copy and its element type comes from the vector's kind:
`f` is a `Value<Vector<F64>>` and lends `&[F64]`, so an `F64` vector cannot be
read as `F32`.

See [Vectors](vector.md) for the full set of vector operations.
