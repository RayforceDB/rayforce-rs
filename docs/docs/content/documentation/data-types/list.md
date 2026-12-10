# :material-format-list-bulleted: List

A `List` is an ordered, **heterogeneous** collection of `Value`s (`Type::List`).
Where a [vector](vector.md) holds one element type in a packed buffer, a list can
mix atoms, vectors, dicts, or even nested lists.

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

## Construction

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::List;
# Runtime::scope(|rt| {
let items = [Value::try_from(42)?, Value::sym("x"), Value::try_from(3.5)?];
let l = Value::<List>::try_from(&items[..])?; // a Value<List>

assert_eq!(l.len(), 3);
# Ok(())
# }).unwrap();
```

`Value::<List>::try_from` *retains* each element, so the originals stay valid after the list
is built:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::List;
# Runtime::scope(|rt| {
let items = [Value::try_from(42)?, Value::sym("x")];
let l = Value::<List>::try_from(&items[..])?;
assert_eq!(items[0].as_i64()?, 42); // still usable
# Ok(())
# }).unwrap();
```

## Access

Use `get` to pull element `i` back out as a `Value`, then read it with the
appropriate typed reader:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::List;
# Runtime::scope(|rt| {
let l = Value::<List>::try_from([Value::try_from(42)?, Value::sym("x"), Value::try_from(3.5)?])?;
assert_eq!(l.get(0)?.as_i64()?, 42);
assert_eq!(l.get(1)?.as_sym()?, "x");
assert_eq!(l.get(2)?.as_f64()?, 3.5);
# Ok(())
# }).unwrap();
```

## Building incrementally

Start from `Value::<List>::with_capacity(capacity)` and append with `push`,
which takes any value or a reference to one:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value,
#     List};
# Runtime::scope(|rt| {
let mut l = Value::<List>::with_capacity(2);
l.push(&Value::try_from(1)?)?;
l.push(&Value::sym("two"))?;
assert_eq!(l.len(), 2);
assert_eq!(l.get(1)?.as_sym()?, "two");
# Ok(())
# }).unwrap();
```

!!! tip "List vs Vector"
    Reach for a [vector](vector.md) when every element is the same scalar type —
    it is packed, zero-copy, and far faster to scan. Reach for a list only when
    you genuinely need mixed types or nested structure.

A list of symbols paired with a list of values forms a [dict](dict.md).
