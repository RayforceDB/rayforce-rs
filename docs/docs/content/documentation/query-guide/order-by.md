# :octicons-sort-desc-24: Order By

Sort a result with `.order_by([cols], order)` on the [`Select`](select.md)
builder. The first argument is the list of columns to sort by; the second is a
`bool` — `true` for descending, `false` for ascending.

/// note | Assume a live runtime and the trades table
```rust
use rayforce::{col, sym, Order, Runtime, Sym, Table, Value, Vector, F64, I64};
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

## Descending sort

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64, string, Order};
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
    .col("price")
    .order_by(["price"], Order::Desc) // descending
    .execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌─────────────────────────────────────┐
│                price                │
│                 F64                 │
├─────────────────────────────────────┤
│ 300.0                               │
│ 210.0                               │
│ 200.0                               │
│ 110.0                               │
│ 100.0                               │
├─────────────────────────────────────┤
│ 5 rows (5 shown) 1 columns (1 shown)│
└─────────────────────────────────────┘
```

## Ascending sort

Pass `false` for ascending order:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64, string, Order};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let r = t.select().col("price").order_by(["price"], Order::Asc).execute()?;
# Ok(())
# }).unwrap();
```

## Multiple sort columns

Provide more than one column to sort by the first, breaking ties with the next:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64, string, Order};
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
    .order_by(["sym", "price"], Order::Asc)
    .execute()?;
# Ok(())
# }).unwrap();
```

## Chaining with other operations

`.order_by` composes with [filtering](where.md), [grouping](group-by.md), and
projection. It applies to the final result:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64, string, Order};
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
    .order_by(["price"], Order::Desc)
    .execute()?;
# Ok(())
# }).unwrap();
```

Continue with [Update](update.md) to modify table columns.
