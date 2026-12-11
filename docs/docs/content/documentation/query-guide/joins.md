# :octicons-plus-24: Joins

A `Value<Table>` provides three joins, each taking the right-hand table and a slice of
key column names: `inner_join(&other, &[on])`, `left_join(&other, &[on])`, and
`asof_join(&other, &[on])`. Each returns a new `Result<Value<Table>>`. The
core's window joins run through Rayfall, [below](#window-join).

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

## Inner join

`inner_join` keeps only rows whose key matches a row in the right table, and
appends the right table's non-key columns. Here we enrich each trade with its
`sector` from a reference table:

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
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let rsym   = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?;
let sector = Value::<Vector<Sym>>::try_from([sym("Tech"), sym("Tech"), sym("Search")])?;
let reference = Value::table(["sym", "sector"], [rsym.into_any(), sector.into_any()])?;

let joined = t.inner_join(&reference, &["sym"])?;
println!("{joined}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬───────┬──────┬───────────────┐
│ sym  │ price │ size │    sector     │
│ SYM  │  F64  │ I64  │      SYM      │
├──────┼───────┼──────┼───────────────┤
│ AAPL │ 100.0 │ 10   │ Tech          │
│ MSFT │ 200.0 │ 20   │ Tech          │
│ AAPL │ 110.0 │ 30   │ Tech          │
│ GOOG │ 300.0 │ 40   │ Search        │
│ MSFT │ 210.0 │ 50   │ Tech          │
├──────┴───────┴──────┴───────────────┤
│ 5 rows (5 shown) 4 columns (4 shown)│
└─────────────────────────────────────┘
```

!!! tip "Join on several columns"
    Pass more than one key: `t.inner_join(&other, &["sym", "date"])?`.

## Left join

`left_join` keeps **every** left row. Where the right table has no match, the
added columns are filled with nulls. Note the reference table below omits `GOOG`,
so its `sector` is null:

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
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let rsym   = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
let sector = Value::<Vector<Sym>>::try_from([sym("Tech"), sym("Tech")])?;
let reference = Value::table(["sym", "sector"], [rsym.into_any(), sector.into_any()])?;

let joined = t.left_join(&reference, &["sym"])?;
println!("{joined}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬───────┬──────┬───────────────┐
│ sym  │ price │ size │    sector     │
│ SYM  │  F64  │ I64  │      SYM      │
├──────┼───────┼──────┼───────────────┤
│ AAPL │ 100.0 │ 10   │ Tech          │
│ MSFT │ 200.0 │ 20   │ Tech          │
│ AAPL │ 110.0 │ 30   │ Tech          │
│ GOOG │ 300.0 │ 40   │               │
│ MSFT │ 210.0 │ 50   │ Tech          │
├──────┴───────┴──────┴───────────────┤
│ 5 rows (5 shown) 4 columns (4 shown)│
└─────────────────────────────────────┘
```

## As-of join

`asof_join` is a value-ordered join: each left row is matched with the *most
recent* right row at or before it, per the remaining keys. The last column in
`on` is the ordering column (typically time); any earlier keys are matched
exactly. Each left trade picks up the latest quote for its symbol:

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
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let tsym   = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("AAPL"), sym("GOOG")])?;
let ttime  = Value::<Vector<I64>>::try_from([100i64, 200, 150])?;
let tprice = Value::<Vector<F64>>::try_from([10.0f64, 20.0, 30.0])?;
let trades = Value::table(["sym", "time", "price"], [tsym.into_any(), ttime.into_any(), tprice.into_any()])?;

let qsym  = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("AAPL"), sym("GOOG")])?;
let qtime = Value::<Vector<I64>>::try_from([50i64, 150, 100])?;
let qbid  = Value::<Vector<F64>>::try_from([9.0f64, 11.0, 29.0])?;
let quotes = Value::table(["sym", "time", "bid"], [qsym.into_any(), qtime.into_any(), qbid.into_any()])?;

let joined = trades.asof_join(&quotes, &["sym", "time"])?;
println!("{joined}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬──────┬───────┬───────────────┐
│ sym  │ time │ price │      bid      │
│ SYM  │ I64  │  F64  │      F64      │
├──────┼──────┼───────┼───────────────┤
│ AAPL │ 100  │ 10.0  │ 9.0           │
│ AAPL │ 200  │ 20.0  │ 11.0          │
│ GOOG │ 150  │ 30.0  │ 29.0          │
├──────┴──────┴───────┴───────────────┤
│ 3 rows (3 shown) 4 columns (4 shown)│
└─────────────────────────────────────┘
```

For the `AAPL` trade at `time = 100`, the most recent `AAPL` quote at or before
`100` is the one at `time = 50` (`bid = 9.0`); the trade at `200` picks up the
quote at `150` (`bid = 11.0`).

## Window join

A window join aggregates, for each left row, the right rows whose time falls
in a window around it. The core's `window-join` counts the prevailing right row
too, the last one before the window, and `window-join1` leaves it out. Neither
has a method on `Value<Table>`, so set the tables as globals and evaluate the
call. The intervals are a list of two vectors, each window's low and high
bound, one per left row:

```rust
# use rayforce::types::{Table, Vector, I64};
# use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let trades: Value<Table> = rt
        .eval("(table [sym time price] (list ['a 'a] [100 300] [10.0 30.0]))")?
        .try_into()?;
    let quotes: Value<Table> = rt
        .eval("(table [sym time size] (list ['a 'a 'a 'a] [90 110 290 500] [1 2 3 4]))")?
        .try_into()?;
    rt.set_global("trades", &trades)?;
    rt.set_global("quotes", &quotes)?;

    rt.eval("(set windows (list (- (at trades 'time) 20) (+ (at trades 'time) 20)))")?;
    let totals = |join: &str| -> rayforce::Result<Vec<Option<i64>>> {
        let joined: Value<Table> = rt
            .eval(&format!("({join} [sym time] windows trades quotes {{total: (sum size)}})"))?
            .try_into()?;
        let total: Value<Vector<I64>> = joined.column("total")?.expect("a total").try_into()?;
        Ok(total.iter().map(I64::get).collect())
    };
    // The trade at 300: the quote at 290, and with window-join the one at 110.
    assert_eq!(totals("window-join")?, [Some(3), Some(5)]);
    assert_eq!(totals("window-join1")?, [Some(3), Some(3)]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

The core's [joins reference](https://rayforcedb.com/docs/queries/joins/) has the
forms and their options.

This completes the query guide. Return to the [Overview](overview.md) for the
full map, or revisit [Expressions](expressions.md) for the DSL building blocks.
