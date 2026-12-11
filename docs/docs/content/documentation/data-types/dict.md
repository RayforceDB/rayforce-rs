# :material-key-variant: Dict

A `Dict` maps a keys collection to a values collection (`Type::Dict`). Each
side is a vector or a list. Keys are typically a [symbol vector](symbol.md),
and a list of values can hold any value, another dict included. A dict whose
values are equal-length vectors is the building block of a
[table](../table/overview.md).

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

`Value::dict(keys, values)` takes two values — the keys and the values, of any
kind — and returns `Result<Value<Dict>>`. Keys and values of different lengths, or a side that is
not a vector or a list, give an error with `ErrorCode::Domain`.

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?;
let vals = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
let d = Value::dict(keys, vals)?; // a Value<Dict>

assert_eq!(d.len(), 3);
# Ok(())
# }).unwrap();
```

## Accessing keys and values

`keys()` and `values()` each return a new reference to the whole collection, as
a plain `Value`; narrow it to read it as a vector.

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?;
let vals = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
let d = Value::dict(keys, vals)?;

// The whole keys / values collections
let keys: Value<Vector<Sym>> = d.keys().try_into()?;
assert_eq!(keys.get(0)?.flatten().unwrap(), "a");
let vals: Value<Vector<I64>> = d.values().try_into()?;
assert_eq!(vals.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
# Ok(())
# }).unwrap();
```

## Lookup

`get` returns `Result<Option<Value>>`: `Ok(Some(..))` on a hit, `Ok(None)`
when the key is absent. The key is anything that converts into a value, as an
argument of a function that takes any value is: `sym("b")`, an `i64`, or a
handle.

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?;
let vals = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
let d = Value::dict(keys, vals)?;

let got = d.get(sym("b"))?;
assert_eq!(i64::try_from(&got.unwrap())?, 2);

assert!(d.get(sym("missing"))?.is_none());
# Ok(())
# }).unwrap();
```

!!! tip "Dict is the path to Table"
    A dict of symbol keys → equal-length vector values is exactly a column-major
    table. When you need named columns with row semantics, build a
    [`Table`](../table/overview.md) instead of querying a raw dict.
