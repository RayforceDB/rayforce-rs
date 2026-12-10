# :material-table-plus: Insert

A `Value<Table>` offers two append operations: `insert_row` for a single record and
`insert_columns` for a batch. Both return a new `Result<Value<Table>>`.

/// note | Assume a live runtime and the trades table
```rust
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

## `insert_row` — a single record

`insert_row(&[Value])` appends one row. The slice holds one **atom** per column,
in column order, with matching types (`SYM`, `F64`, `I64` here):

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
let r = t.insert_row(&[
    Value::try_from(sym("TSLA"))?,
    Value::try_from(250.0)?,
    Value::try_from(60)?,
])?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬───────┬──────────────────────┐
│ sym  │ price │         size         │
│ SYM  │  F64  │         I64          │
├──────┼───────┼──────────────────────┤
│ AAPL │ 100.0 │ 10                   │
│ MSFT │ 200.0 │ 20                   │
│ AAPL │ 110.0 │ 30                   │
│ GOOG │ 300.0 │ 40                   │
│ MSFT │ 210.0 │ 50                   │
│ TSLA │ 250.0 │ 60                   │
├──────┴───────┴──────────────────────┤
│ 6 rows (6 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

!!! warning "Order and type must match the schema"
    The slice has one entry per column, in declaration order, and each atom's
    type must match its column. Another count is an `ErrorCode::Domain`
    error, and a type that does not match an `ErrorCode::Type` error.

## `insert_columns` — a batch of rows

`insert_columns(&[Value])` appends several rows at once. Each slice element is a
**vector** for one column; all vectors must share the same length (the number of
new rows):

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
let r = t.insert_columns(&[
    Value::<Vector<Sym>>::try_from([sym("TSLA"), sym("NVDA")])?.into_any(),
    Value::try_from([250.0f64, 400.0])?,
    Value::try_from([60i64, 70])?,
])?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬───────┬──────────────────────┐
│ sym  │ price │         size         │
│ SYM  │  F64  │         I64          │
├──────┼───────┼──────────────────────┤
│ AAPL │ 100.0 │ 10                   │
│ MSFT │ 200.0 │ 20                   │
│ AAPL │ 110.0 │ 30                   │
│ GOOG │ 300.0 │ 40                   │
│ MSFT │ 210.0 │ 50                   │
│ TSLA │ 250.0 │ 60                   │
│ NVDA │ 400.0 │ 70                   │
├──────┴───────┴──────────────────────┤
│ 7 rows (7 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

Continue with [Upsert](upsert.md) for key-aware insert-or-update.
