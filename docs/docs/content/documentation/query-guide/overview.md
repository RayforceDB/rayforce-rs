# :material-database-eye-outline: Query Guide

Rayforce gives you a small, composable query DSL for working with
[`Table`](../table/overview.md)s. You describe *what* you want with an
expression tree (`Expr`), the engine compiles it to a Rayfall program, and
`.execute()` runs it and hands you back a materialized `Value<Table>`. The API
reference for the builders is on docs.rs:
[`Select`](https://docs.rs/rayforce/2/rayforce/expr/struct.Select.html) and
[`Update`](https://docs.rs/rayforce/2/rayforce/expr/struct.Update.html).

/// note | Assume a live runtime
Every example in this guide assumes a single live [`Runtime`](../../get-started/overview.md)
and the trades table built below.

```rust
use rayforce::expr::{avg, count, max, min, sum};
use rayforce::expr::{col, lit};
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

## The query model

A query is built in three steps:

1. **Build an `Expr` tree.** [`col("price")`](expressions.md) references a column,
   `lit(v)` wraps a literal, and operators/methods combine them:
   `col("price") * col("size")`, `col("price").gt(150.0)`. The tree is plain
   Rust data: building it needs no runtime, and it can be moved between
   threads.
2. **Hand it to a builder.** `select()` / `update()` on a `Value<Table>`
   collects the expressions.
3. **Evaluate.** `.execute()` lowers the tree to the engine's form, runs it and
   returns a `Result<Value<Table>>` (for builders), or `Expr::execute(rt)` a
   `Result<Value>` (for a standalone `Expr`).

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
// What you want: rows where price > 150, projecting sym and price.
let result = t
    .select()
    .cols(["sym", "price"])
    .filter(col("price").gt(150.0))
    .execute()?;
# Ok(())
# }).unwrap();
```

Nothing runs until `.execute()`. Up to that point you are only assembling a
description of the work, and the compiler warns when a builder is dropped
without it. (Rust does not fire that warning through `?`, so a table method's
dropped `Result` handled with `?` stays silent.)

## The example table

The whole guide reuses one small trades table — five rows of `sym`, `price`,
`size`:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation, Order};
# use rayforce::text::{string, sym};
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
fn trades() -> Value<Table> {
    let sym   = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
    let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
    let size  = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
    Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
}

let t = trades();
println!("{t}");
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
├──────┴───────┴──────────────────────┤
│ 5 rows (5 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

## The fluent builders

A `Value<Table>` exposes two query entry points, each returning a chainable builder:

| Entry point | Builder | Used for |
|-------------|---------|----------|
| `t.select()` | [`Select`](select.md) | projecting, filtering, grouping, ordering, aggregating |
| `t.update()` | [`Update`](update.md) | adding or rewriting columns in place |

The `Select` builder methods are:

| Method | Purpose |
|--------|---------|
| `.col(name)` / `.cols([names])` | project existing columns |
| `.agg(name, expr)` | add a computed/aggregated column |
| `.filter(pred)` | keep matching rows ([WHERE](where.md), AND-combined) |
| `.by(name)` / `.by_expr(name, expr)` | [group](group-by.md) before aggregating |
| `.order_by([cols], order)` | [sort](order-by.md) the result |
| `.execute()` | compile and run, returning `Result<Value<Table>>` |

Row- and table-level operations live directly on `Value<Table>`:
[`insert_row`](insert.md) / [`insert_columns`](insert.md),
[`upsert_columns`](upsert.md), and the
[`inner_join` / `left_join` / `asof_join`](joins.md) family.

## Operators vs. comparison methods

This is the single most important rule of the DSL. **Arithmetic and logic use
Rust operator overloads; comparisons are methods.** Rust's `==`, `<`, `>` cannot
return a custom type, so they cannot produce an `Expr` — the DSL exposes them as
named methods instead.

| You want | Write | Not |
|----------|-------|-----|
| add | `col("a") + 1i64` | — |
| subtract / multiply / divide | `col("a") - col("b")`, `col("price") * col("size")` | — |
| modulo | `col("a") % 2i64` | — |
| logical and | `a.and(b)` or `a & b` | `a && b` |
| logical or | `a.or(b)` or `a \| b` | `a \|\| b` |
| negate / not | `-col("a")`, `!col("flag")` | — |
| equal | `col("sym").eq(sym("MSFT"))` | `col("sym") == "MSFT"` |
| not equal | `col("a").ne(0i64)` | `col("a") != 0` |
| less / less-or-equal | `col("a").lt(10i64)`, `.le(10i64)` | `col("a") < 10` |
| greater / greater-or-equal | `col("a").gt(10i64)`, `.ge(10i64)` | `col("a") > 10` |
| membership | `col("sym").is_in(set)` | — |
| pattern match | `col("sym").like(string("M*"))` | — |

!!! tip "Text is written `sym` or `string`"
    A bare `&str` is not an expression. Write `sym("MSFT")` for a symbol,
    which compares as a value and is never looked up as a column, and
    `string("M*")` for a string, as everywhere else in the crate (see
    [Values](../data-types/values.md)).

## A worked example: multi-aggregation select

Group the trades by `sym` and compute five statistics per group in one pass:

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

println!("{stats}");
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

## Where to next

- [Expressions](expressions.md) — `col`/`lit`, operators, and every method.
- [Select](select.md) — projection, computed columns, aggregation collapse.
- [Where](where.md) — filtering rows.
- [Group By](group-by.md) and [Order By](order-by.md).
- [Update](update.md), [Insert](insert.md), [Upsert](upsert.md), [Joins](joins.md).
