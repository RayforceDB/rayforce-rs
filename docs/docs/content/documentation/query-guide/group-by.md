# :material-group: Group By

Group rows before aggregating with `.by(name)` (group by an existing column) or
`.by_expr(name, expr)` (group by a computed key). Each `.agg` is then evaluated
once per group.

/// note | Assume a live runtime and the trades table
```rust
use rayforce::expr::{avg, max, sum};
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

## Group by a column

`.by("sym")` produces one row per distinct symbol. The group key becomes the
first column of the result:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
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
let r = t
    .select()
    .agg("total", sum(col("size")))
    .by("sym")
    .execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬──────────────────────────────┐
│ sym  │            total             │
│ SYM  │             I64              │
├──────┼──────────────────────────────┤
│ AAPL │ 40                           │
│ MSFT │ 70                           │
│ GOOG │ 40                           │
├──────┴──────────────────────────────┤
│ 3 rows (3 shown) 2 columns (2 shown)│
└─────────────────────────────────────┘
```

## Multiple aggregations per group

Stack `.agg` calls to compute several statistics in a single pass:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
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
let r = t
    .select()
    .agg("total_size", sum(col("size")))
    .agg("avg_price",  avg(col("price")))
    .agg("hi",         max(col("price")))
    .by("sym")
    .execute()?;
# Ok(())
# }).unwrap();
```

```text
┌──────┬────────────┬───────────┬───────┐
│ sym  │ total_size │ avg_price │  hi   │
│ SYM  │    I64     │    F64    │  F64  │
├──────┼────────────┼───────────┼───────┤
│ AAPL │ 40         │ 105.0     │ 110.0 │
│ MSFT │ 70         │ 205.0     │ 210.0 │
│ GOOG │ 40         │ 300.0     │ 300.0 │
├──────┴────────────┴───────────┴───────┤
│ 3 rows (3 shown) 4 columns (4 shown)  │
└───────────────────────────────────────┘
```

## Group by a computed key

`.by_expr(name, expr)` groups by the result of any [expression](expressions.md),
naming the new key column. Here we bucket trades by whether they are expensive
(`price > 150`) and sum the notional in each bucket:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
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
let r = t
    .select()
    .agg("notional", sum(col("price") * col("size")))
    .by_expr("expensive", col("price").gt(150.0))
    .execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌───────────┬─────────────────────────┐
│ expensive │        notional         │
│    B8     │           F64           │
├───────────┼─────────────────────────┤
│ false     │ 4300.0                  │
│ true      │ 26500.0                 │
├───────────┴─────────────────────────┤
│ 2 rows (2 shown) 2 columns (2 shown)│
└─────────────────────────────────────┘
```

!!! tip "Aggregation without `by` collapses to one row"
    An all-aggregation `select` with no `.by` returns a single summary row over
    the whole table — see [Select](select.md#aggregations).

Continue with [Order By](order-by.md) to sort grouped results.
