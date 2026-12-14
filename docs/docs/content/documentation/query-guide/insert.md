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
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
Runtime::scope(|_rt| {
    let t = trades(); // sym / price / size — see the Overview
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## `insert_row` — a single record

`insert_row(values)` appends one row. `values` is an array, a slice or a `Vec`
of `Value`, one **atom** per column, in column order, with matching types
(`SYM`, `F64`, `I64` here). The `row!` macro builds it from values of mixed
types:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{row, Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let r = t.insert_row(row![sym("TSLA"), 250.0, 60])?;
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
    The row has one entry per column, in declaration order, and each atom's
    type must match its column. Another count is an `ErrorCode::Length`
    error, before the core sees the row; a type that does not match is an
    `ErrorCode::Type` error, and a vector of two among atoms, which would
    give its column two rows where the others gain one, an
    `ErrorCode::Length` error.

/// note | `row!` hides a `?`
Each argument goes through `Value::try_from(x)?`, and that `?` returns from
the function `row!` is written in, so the function must return a `Result`
whose error converts from `rayforce::Error`. A value the conversion refuses
makes it return the error: a NaN or an `i64::MIN`, the core's nulls, is
`ErrorCode::Range`.

```rust
# use rayforce::text::sym;
# use rayforce::types::Table;
# use rayforce::{row, ErrorCode, Runtime, Value};
fn add(t: &Value<Table>, price: f64) -> rayforce::Result<Value<Table>> {
    t.insert_row(row![sym("TSLA"), price, 60])
}
# Runtime::scope(|rt| {
# let t: Value<Table> = rt.eval("(table [sym price size] (list ['A] [1.0] [1]))")?.try_into()?;
assert_eq!(add(&t, f64::NAN).unwrap_err().code(), ErrorCode::Range);
# Ok(())
# }).unwrap();
```
///

## `insert_columns` — a batch of rows

`insert_columns(columns)` appends several rows at once. Each element of
`columns`, an array, a slice or a `Vec` of `Value`, is a **vector** for one
column; all vectors must share the same length (the number of new rows), or
the call is an `ErrorCode::Length` error and the table stays as it was. A
non-empty list column gains one row, whatever its value holds: the core boxes
the value as one cell. The `columns!` macro builds `columns`, a native
`Vec<f64>` or `Vec<i64>` included, with the same hidden `?` as `row!`. A count
of columns other than the table's is an `ErrorCode::Length` error, before the
core sees them:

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
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let syms = Value::<Vector<Sym>>::try_from([sym("TSLA"), sym("NVDA")])?;
let r = t.insert_columns(columns![syms, vec![250.0, 400.0], vec![60_i64, 70]])?;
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
