# :material-table-merge-cells: Upsert

`upsert_columns(key_columns: usize, columns)` is a key-aware
[insert](insert.md): rows whose key already exists are **updated**, and rows
with a new key are **appended**.

/// note | Assume a live runtime
```rust
use rayforce::types::Table;
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## The `key_columns` argument

`key_columns` is the number of **leading** columns that form the match key.
Rayforce looks at those columns to decide each incoming row's fate:

- **match found** → the remaining columns of that row are overwritten;
- **no match** → the whole row is appended.

With `key_columns: 1`, the first column is the key. With `2`, the first two
columns together form a composite key, and so on.

## Example

Start from a small keyed table:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let k = Value::<Vector<Sym>>::try_from([sym("a"), sym("b")])?;
let v = Value::<Vector<I64>>::try_from([1i64, 2])?;
let kt = Value::table(&["k", "v"], &[k.into_any(), v.into_any()])?;
# Ok(())
# }).unwrap();
```

Upsert two rows keyed on the first column. Key `a` already exists (so its `v` is
updated to `9`); key `c` is new (so it is appended). Key `b` is untouched:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{columns, Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
# let kt = Value::table(&["k", "v"], &[Value::<Vector<Sym>>::try_from([sym("a"), sym("b")])?.into_any(), Value::try_from([1i64, 2])?])?;
let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("c")])?;
let r = kt.upsert_columns(1, columns![keys, [9_i64, 3]])?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌─────┬───────────────────────────────┐
│  k  │               v               │
│ SYM │              I64              │
├─────┼───────────────────────────────┤
│ a   │ 9                             │
│ b   │ 2                             │
│ c   │ 3                             │
├─────┴───────────────────────────────┤
│ 3 rows (3 shown) 2 columns (2 shown)│
└─────────────────────────────────────┘
```

!!! warning "Column layout must match"
    Each `Value` in `columns` is a vector for one column, in declaration order,
    and the key columns come first. As with [insert](insert.md), all vectors
    must share the same length and match their column types, and a count of
    columns other than the table's is an `ErrorCode::Length` error.

Continue with [Joins](joins.md) to combine tables.
