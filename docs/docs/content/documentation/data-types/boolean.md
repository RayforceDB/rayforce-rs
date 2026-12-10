# :material-toggle-switch: Boolean

The `B8` type is a one-byte boolean. Atoms are built with `Value::bool`, vectors
with `Value::bool_vec`.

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
assert!(Value::bool(true).as_bool()?);
assert!(!Value::bool(false).as_bool()?);
# Ok(())
# }).unwrap();
```

## Vectors

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let b = Value::bool_vec(&[true, false, true]);
assert_eq!(b.len(), 3);
# Ok(())
# }).unwrap();
```

### Reading the buffer

Booleans are stored one per byte. `Value::bool_vec` returns a
`Value<Vector<B8>>`, whose `as_slice()` is the raw `&[u8]` backing store, where `1` is `true` and `0` is `false` — zero-copy, no allocation.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let b = Value::bool_vec(&[true, false, true]);
assert_eq!(b.as_slice(), &[1u8, 0, 1]);
# Ok(())
# }).unwrap();
```

To get a `Value` per element instead, use `get`:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let b = Value::bool_vec(&[true, false]);
assert!(b.get(0)?.as_bool()?);
assert!(!b.get(1)?.as_bool()?);
# Ok(())
# }).unwrap();
```

!!! tip "A `B8` slice is bytes, not `bool`s"
    `as_slice()` on a `Vector<B8>` returns `&[u8]` because that is the on-wire
    layout. A `Vector<U8>` reads as `&[u8]` too, but the two are different
    kinds: neither narrows into the other. Use it when you want to scan
    or memcpy a boolean column without boxing each element.

See [Vectors](vector.md) for indexing, slicing, and mutation that apply to every
vector type.
