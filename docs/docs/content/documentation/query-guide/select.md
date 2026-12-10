# :material-select-search: Select

`select()` on a `Value<Table>` returns a `Select` builder. Chain projections, computed
columns, filters, grouping, and ordering, then call `.execute()` to get a
`Result<Value<Table>>`.

/// note | Assume a live runtime and the trades table
```rust
use rayforce::expr::{avg, count, max, min, sum};
use rayforce::expr::{col, Order};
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
| `.col(name)` | project one existing column |
| `.cols([names])` | project several existing columns |
| `.agg(name, expr)` | add a computed or aggregated column |
| `.filter(pred)` | keep matching rows ([Where](where.md), AND-combined) |
| `.by(name)` / `.by_expr(name, expr)` | [group](group-by.md) before aggregating |
| `.order_by([cols], order)` | [sort](order-by.md) the result |
| `.execute()` | compile and run, returning `Result<Value<Table>>` |

The API reference for each method is on docs.rs:
[`Select`](https://docs.rs/rayforce/2/rayforce/expr/struct.Select.html).

## Selecting columns

Project existing columns with `.col` (one) or `.cols` (several):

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
let r = t.select().cols(["sym", "price"]).execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬──────────────────────────────┐
│ sym  │            price             │
│ SYM  │             F64              │
├──────┼──────────────────────────────┤
│ AAPL │ 100.0                        │
│ MSFT │ 200.0                        │
│ AAPL │ 110.0                        │
│ GOOG │ 300.0                        │
│ MSFT │ 210.0                        │
├──────┴──────────────────────────────┤
│ 5 rows (5 shown) 2 columns (2 shown)│
└─────────────────────────────────────┘
```

## Select * (no projection)

A `select()` with no `.col`/`.cols`/`.agg` projects **every** column — the SQL
`SELECT *`. It is handy as the base for a pure `.filter`:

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
let r = t.select().filter(col("sym").eq(sym("MSFT"))).execute()?;
// all three columns, only the MSFT rows
# Ok(())
# }).unwrap();
```

## Computed columns

`.agg(name, expr)` names the result of any [expression](expressions.md). When
the expression is element-wise (not an aggregation), you get a derived column
with the same number of rows:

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
    .select()
    .col("sym")
    .agg("notional", col("price") * col("size"))
    .execute()?;
# Ok(())
# }).unwrap();
```

## Aggregations

Use the [aggregation free functions or methods](expressions.md#aggregation-methods-and-free-functions)
inside `.agg`. Without `.by`, an **all-aggregation** select collapses to a
single summary row:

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
let r = t.select().agg("total", sum(col("size"))).execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌─────────────────────────────────────┐
│                total                │
│                 I64                 │
├─────────────────────────────────────┤
│ 150                                 │
├─────────────────────────────────────┤
│ 1 rows (1 shown) 1 columns (1 shown)│
└─────────────────────────────────────┘
```

Add [`.by`](group-by.md) to compute one row per group, and stack several
`.agg` calls to compute many statistics in one pass:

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
let stats = t
    .select()
    .agg("total_size", sum(col("size")))
    .agg("avg_price",  avg(col("price")))
    .agg("n",          count(col("price")))
    .agg("hi",         max(col("price")))
    .agg("lo",         min(col("price")))
    .by("sym")
    .execute()?;
# Ok(())
# }).unwrap();
```

```text
┌──────┬────────────┬───────────┬─────┬───────┬───────┐
│ sym  │ total_size │ avg_price │  n  │  hi   │  lo   │
│ SYM  │    I64     │    F64    │ I64 │  F64  │  F64  │
├──────┼────────────┼───────────┼─────┼───────┼───────┤
│ AAPL │ 40         │ 105.0     │ 2   │ 110.0 │ 100.0 │
│ MSFT │ 70         │ 205.0     │ 2   │ 210.0 │ 200.0 │
│ GOOG │ 40         │ 300.0     │ 1   │ 300.0 │ 300.0 │
├──────┴────────────┴───────────┴─────┴───────┴───────┤
│ 3 rows (3 shown) 6 columns (6 shown)                │
└─────────────────────────────────────────────────────┘
```

## Conditional aggregation

To aggregate only the rows that match a predicate, filter inside the
aggregation: `sum(col("x").filter(pred))`. The builder rewrites this into an
efficient masked sum automatically. Here, per symbol, we sum only the **buy**
side alongside the unconditional total:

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
let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("AAPL"), sym("MSFT"), sym("MSFT")])?;
let side = Value::<Vector<Sym>>::try_from([sym("B"), sym("S"), sym("B"), sym("S")])?;
let qty  = Value::<Vector<I64>>::try_from([10i64, 5, 20, 8])?;
let orders = Value::table(&["sym", "side", "qty"], &[syms.into_any(), side.into_any(), qty.into_any()])?;

let r = orders
    .select()
    .agg("buy_qty",   sum(col("qty").filter(col("side").eq(sym("B")))))
    .agg("total_qty", sum(col("qty")))
    .by("sym")
    .execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬─────────┬────────────────────┐
│ sym  │ buy_qty │     total_qty      │
│ SYM  │   I64   │        I64         │
├──────┼─────────┼────────────────────┤
│ AAPL │ 10      │ 15                 │
│ MSFT │ 20      │ 28                 │
├──────┴─────────┴────────────────────┤
│ 2 rows (2 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

## Filtering and ordering

`.filter` keeps matching rows (multiple calls are AND-combined) and
`.order_by` sorts the output. Both compose with everything above:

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
    .select()
    .cols(["sym", "price"])
    .filter(col("price").gt(150.0))
    .order_by(["price"], Order::Desc) // descending
    .execute()?;
# Ok(())
# }).unwrap();
```

See [Where](where.md) and [Order By](order-by.md) for the full treatment.
