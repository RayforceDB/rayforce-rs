# :material-key-variant: Dict

A `Dict` maps a keys collection to a values collection (type code `99`). Keys are
typically a [symbol vector](symbol.md) and values any `Value` — a vector, a list,
or another dict. A dict whose values are equal-length vectors is the building
block of a [table](../table/overview.md).

/// note | Assume a live runtime
```rust
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::RayError>(())
```
///

## Construction

`Value::dict(keys, values)` takes two `Value`s — the keys and the values — and
returns `Result<Value>`. Keys and values of different lengths, or a side that is
not a vector or a list, give an error with `ErrorCode::Domain`.

```rust
# use rayforce::{avg, col, count, distinct, eval, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let keys = Value::sym_vec(&["a", "b", "c"]);
let vals = Value::vec(&[1i64, 2, 3]);
let d = Value::dict(keys, vals)?;

assert!(d.is_dict());
assert_eq!(d.dict_len()?, 3);
# Ok(())
# }).unwrap();
```

## Accessing keys and values

```rust
# use rayforce::{avg, col, count, distinct, eval, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let keys = Value::sym_vec(&["a", "b", "c"]);
let vals = Value::vec(&[1i64, 2, 3]);
let d = Value::dict(keys, vals)?;

// The whole keys / values collections
assert_eq!(d.dict_keys()?.get(0)?.as_sym()?, "a");
assert_eq!(d.dict_values()?.as_slice::<i64>()?, &[1, 2, 3]);
# Ok(())
# }).unwrap();
```

## Lookup

`dict_get` returns `Result<Option<Value>>`: `Ok(Some(..))` on a hit, `Ok(None)`
when the key is absent.

```rust
# use rayforce::{avg, col, count, distinct, eval, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let keys = Value::sym_vec(&["a", "b", "c"]);
let vals = Value::vec(&[1i64, 2, 3]);
let d = Value::dict(keys, vals)?;

let got = d.dict_get(&Value::sym("b"))?;
assert_eq!(got.unwrap().as_i64()?, 2);

assert!(d.dict_get(&Value::sym("missing"))?.is_none());
# Ok(())
# }).unwrap();
```

!!! tip "Dict is the path to Table"
    A dict of symbol keys → equal-length vector values is exactly a column-major
    table. When you need named columns with row semantics, build a
    [`Table`](../table/overview.md) instead of querying a raw dict.
