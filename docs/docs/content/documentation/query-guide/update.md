# :material-table-sync: Update

`update()` on a `Value<Table>` returns an `Update` builder for adding or rewriting columns.
Set a column to the result of an [expression](expressions.md) with `.set`,
optionally restrict the rows touched with `.filter`, and run with `.execute()`.

/// note | Assume a live runtime and the trades table
```rust
use rayforce::expr::col;
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector, F64, I64};
use rayforce::{Runtime, Value};
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
Runtime::scope(|_rt| {
    let t = trades(); // sym / price / size — see the Overview
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## Builder methods

| Method | Purpose |
|--------|---------|
| `.set(name, expr)` | set/add a column from an expression |
| `.filter(pred)` | restrict the update to matching rows |
| `.execute()` | compile and run, returning `Result<Value<Table>>` |

The API reference for each method is on docs.rs:
[`Update`](https://docs.rs/rayforce/2/rayforce/expr/struct.Update.html).

## Add a computed column

`.set` with a new column name appends a derived column. Here `notional` is
`price * size`:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation, Order};
# use rayforce::text::{string, sym};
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
let r = t
    .update()
    .set("notional", col("price") * col("size"))
    .execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬───────┬──────┬───────────────┐
│ sym  │ price │ size │   notional    │
│ SYM  │  F64  │ I64  │      F64      │
├──────┼───────┼──────┼───────────────┤
│ AAPL │ 100.0 │ 10   │ 1000.0        │
│ MSFT │ 200.0 │ 20   │ 4000.0        │
│ AAPL │ 110.0 │ 30   │ 3300.0        │
│ GOOG │ 300.0 │ 40   │ 12000.0       │
│ MSFT │ 210.0 │ 50   │ 10500.0       │
├──────┴───────┴──────┴───────────────┤
│ 5 rows (5 shown) 4 columns (4 shown)│
└─────────────────────────────────────┘
```

## Rewrite an existing column

Using an existing name overwrites that column in place. Here we apply a 10%
markup to `price`:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation, Order};
# use rayforce::text::{string, sym};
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
let r = t.update().set("price", col("price") * 1.1f64).execute()?;
# Ok(())
# }).unwrap();
```

## Conditional update

Add `.filter` to update only the matching rows. Other rows keep their original
value:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation, Order};
# use rayforce::text::{string, sym};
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
let r = t
    .update()
    .set("price", col("price") * 1.1f64)
    .filter(col("sym").eq(sym("MSFT")))
    .execute()?;
# Ok(())
# }).unwrap();
```

Continue with [Insert](insert.md) to append rows.
