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
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
# use rayforce::types::List;
# Runtime::scope(|rt| {
let items = [Value::try_from(42)?, Value::try_from(sym("x"))?, Value::try_from(3.5)?];
let l = Value::<List>::try_from(&items[..])?; // a Value<List>

assert_eq!(l.len(), 3);
# Ok(())
# }).unwrap();
```

`Value::<List>::try_from` *retains* each element, so the originals stay valid after the list
is built:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
# use rayforce::types::List;
# Runtime::scope(|rt| {
let items = [Value::try_from(42)?, Value::try_from(sym("x"))?];
let l = Value::<List>::try_from(&items[..])?;
assert_eq!(i64::try_from(&items[0])?, 42); // still usable
# Ok(())
# }).unwrap();
```

## Access

Use `get` to pull element `i` back out as a `Value`, then read it with the
appropriate typed reader:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{sym, Text};
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
# use rayforce::types::List;
# Runtime::scope(|rt| {
let l = Value::<List>::try_from([Value::try_from(42)?, Value::try_from(sym("x"))?, Value::try_from(3.5)?])?;
assert_eq!(i64::try_from(&l.get(0)?)?, 42);
assert_eq!(String::try_from(&l.get(1)?)?, "x");
assert_eq!(f64::try_from(&l.get(2)?)?, 3.5);
# Ok(())
# }).unwrap();
```

## Building incrementally

Start from `Value::<List>::with_capacity(capacity)`, a method of the
`WithCapacity` trait, which vectors share, and append with `push`, which
takes any value or a reference to one:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{sym, Text};
# use rayforce::types::{Guid, List, Str, Table, WithCapacity};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let mut l = Value::<List>::with_capacity(2);
l.push(&Value::try_from(1)?)?;
l.push(&Value::try_from(sym("two"))?)?;
assert_eq!(l.len(), 2);
assert_eq!(String::try_from(&l.get(1)?)?, "two");
# Ok(())
# }).unwrap();
```

!!! tip "List vs Vector"
    Reach for a [vector](vector.md) when every element is the same scalar type —
    it is packed, zero-copy, and far faster to scan. Reach for a list only when
    you genuinely need mixed types or nested structure.

A list of symbols paired with a list of values forms a [dict](dict.md).
