# :material-numeric: Integers

Rayforce has four integer types: the unsigned byte `U8` plus three signed widths
`I16`, `I32`, and `I64`. Each is a Rust type of the same name, the core's value
with its null, and each has an atom and a contiguous vector form.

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

An `i64` converts into a value directly. Every other width goes through its
type: `U8::from(x)`, which cannot fail, or `I32::try_from(x)?`, which refuses
the width's null. A value reads back into the native type with `TryFrom`.

```rust
# use rayforce::types::{I16, I32, U8};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let a = Value::from(U8::from(255));
let b = Value::from(I16::try_from(-12345)?);
let c = Value::from(I32::try_from(2_000_000_000)?);
let d = Value::try_from(i64::MAX)?;

assert_eq!(u8::try_from(&a)?, 255);
assert_eq!(i16::try_from(&b)?, -12345);
assert_eq!(i32::try_from(&c)?, 2_000_000_000);
assert_eq!(i64::try_from(&d)?, i64::MAX);
# Ok(())
# }).unwrap();
```

Reads are type-checked; asking for the wrong width is an error rather than a
silent cast:

```rust
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(i32::try_from(&Value::try_from(5)?).is_err());
# Ok(())
# }).unwrap();
```

## Nulls

The null of each signed integer is its `MIN` value, named `I16::NULL`,
`I32::NULL` and `I64::NULL`. `TryFrom` refuses the `MIN` value, so a number
meant as data never turns into a null. `U8` has no `NULL`, as a u8 vector
holds no null.

```rust
# use rayforce::types::{Vector, I16, I32, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(Value::from(I16::NULL).is_null());
assert!(Value::from(I32::NULL).is_null());
assert_eq!(
    Value::try_from(i64::MIN).unwrap_err().to_string(),
    "range: i64::MIN is the core's I64 null; write I64::NULL to store a null"
);

let null = Value::from(I64::NULL);
assert_eq!(I64::try_from(&null)?.get(), None);
assert_eq!(Option::<i64>::try_from(&null)?, None);
assert!(i64::try_from(&null).is_err()); // "expected i64, found null"
# Ok(())
# }).unwrap();
```

## Vectors

`Value::<Vector<I64>>::try_from(xs)?` builds an i64 vector from `i64`s with a
single bulk copy. The other widths build from their own type with `From`.

```rust
# use rayforce::types::{Vector, I16, I32, I64, U8};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(2), Some(3), Some(4), Some(5)]);

let bytes = Value::<Vector<U8>>::from([U8::from(1), U8::from(2), U8::from(3)]);
let shorts = Value::<Vector<I16>>::from([I16::try_from(-1)?, I16::NULL, I16::try_from(1)?]);
let words: Value<Vector<I32>> = (1..=3).map(I32::try_from).collect::<rayforce::Result<_>>()?;
assert_eq!(shorts.iter().map(I16::get).collect::<Vec<_>>(), [Some(-1), None, Some(1)]);
assert_eq!((bytes.len(), words.len()), (3, 3));
# Ok(())
# }).unwrap();
```

The element type is part of the vector's kind, so reading a value of unknown
kind narrows it first, and a mismatched element type is rejected there:

```rust
# use rayforce::types::{Vector, I32};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v: Value = Value::try_from([1i64, 2, 3])?;
assert!(Value::<Vector<I32>>::try_from(v).is_err());
# Ok(())
# }).unwrap();
```

See [Vectors](vector.md) for indexing, mutation, slicing, and nulls.
