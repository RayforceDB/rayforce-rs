# :material-toggle-switch: Boolean

The `B8` type is the core's one-byte boolean. Atoms are built with
`Value::from(true)`, vectors with `Value::<Vector<B8>>::from([true, false])`.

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
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(bool::try_from(&Value::from(true))?);
assert!(!bool::try_from(&Value::from(false))?);
# Ok(())
# }).unwrap();
```

## Vectors

A `Value<Vector<B8>>` stores one byte per element. Its `with_slice` lends a
zero-copy `&[B8]`, and `B8::get()` reads a byte as `Some(true)` when it is not
zero, as the core reads it, so a byte a q peer sent as 2 is still `true`. A
boolean vector holds no null, so `get()` is always `Some`, and `B8` has no
`NULL`.

```rust
# use rayforce::types::{Vector, B8};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let b = Value::<Vector<B8>>::from([true, false, true]);
assert_eq!(b.len(), 3);
assert_eq!(b.iter().map(B8::get).collect::<Vec<_>>(), [Some(true), Some(false), Some(true)]);
assert_eq!(b.get(1), Some(B8::from(false)));
# Ok(())
# }).unwrap();
```

!!! tip "A `B8` is not a `U8`"
    A `Vector<U8>` is one byte per element too, but the two are different
    kinds: neither narrows into the other.

See [Vectors](vector.md) for indexing, slicing, and mutation that apply to every
vector type.
