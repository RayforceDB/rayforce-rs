# :material-filter: Where

Filter rows with `.filter(predicate)` on the [`Select`](select.md) builder. A
predicate is any [expression](expressions.md) that evaluates to a boolean mask.

/// note | Assume a live runtime and the trades table
```rust
use rayforce::expr::col;
use rayforce::text::{string, sym};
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

## A single filter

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
    .col("price")
    .filter(col("price").gt(150.0))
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
│ 200.0                               │
│ 300.0                               │
│ 210.0                               │
├─────────────────────────────────────┤
│ 3 rows (3 shown) 1 columns (1 shown)│
└─────────────────────────────────────┘
```

## Multiple filters are AND-combined

Each `.filter` call narrows the result further — they combine with logical
**and**. The following keeps rows where `price > 150` **and** `sym == MSFT`:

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
    .filter(col("price").gt(150.0))
    .filter(col("sym").eq(sym("MSFT")))
    .execute()?;
println!("{r}");
# Ok(())
# }).unwrap();
```

```text
┌──────┬───────┬──────────────────────┐
│ sym  │ price │         size         │
│ SYM  │  F64  │         I64          │
├──────┼───────┼──────────────────────┤
│ MSFT │ 200.0 │ 20                   │
│ MSFT │ 210.0 │ 50                   │
├──────┴───────┴──────────────────────┤
│ 2 rows (2 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

## Comparison methods

Remember that comparisons are **methods**, not Rust operators (see
[Expressions](expressions.md#comparison-methods)):

| Method | Keeps rows where |
|--------|------------------|
| `.eq(x)` / `.ne(x)` | equal / not equal |
| `.lt(x)` / `.le(x)` | less than / less-or-equal |
| `.gt(x)` / `.ge(x)` | greater than / greater-or-equal |

The API reference for each method is on docs.rs:
[`Expr`](https://docs.rs/rayforce/2/rayforce/expr/struct.Expr.html).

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
let cheap = t.select().filter(col("price").le(150.0)).execute()?;
# Ok(())
# }).unwrap();
```

!!! tip "A symbol literal is a value"
    `col("sym").eq(sym("MSFT"))` compares the column with the symbol `MSFT`.
    The literal is never looked up as a column or a global, even when the
    table has a column named `MSFT`.

## `is_in`: membership

Keep rows whose value appears in a set:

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
    .filter(col("sym").is_in([sym("AAPL"), sym("GOOG")]))
    .execute()?;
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
│ AAPL │ 110.0 │ 30                   │
│ GOOG │ 300.0 │ 40                   │
├──────┴───────┴──────────────────────┤
│ 3 rows (3 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

## `like`: pattern match

Glob-match symbol or string columns. `*` matches any run of characters:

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
let r = t.select().filter(col("sym").like(string("M*"))).execute()?;
// keeps the MSFT rows
# Ok(())
# }).unwrap();
```

## `within`: a range

`.within([lo, hi])` keeps the rows whose value lies in the inclusive range:
`col("price").within([150.0, 250.0])` is
`col("price").ge(150.0).and(col("price").le(250.0))`.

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
    .col("price")
    .filter(col("price").within([150.0, 250.0]))
    .execute()?;
let price: Value<Vector<F64>> = r.column("price")?.unwrap().try_into()?;
assert_eq!(price.iter().map(F64::get).collect::<Vec<_>>(), [Some(200.0), Some(210.0)]);
# Ok(())
# }).unwrap();
```

## Logical combinations

Combine predicates inside one `.filter` with `.and` / `.or` (or the `&` / `|`
operators). These two are equivalent:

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
// method form
let a = t.select().filter(col("price").gt(150.0).and(col("sym").eq(sym("MSFT"))));

// operator form
let b = t.select().filter(col("price").gt(150.0) & col("sym").eq(sym("MSFT")));
# drop((a, b));
# Ok(())
# }).unwrap();
```

Use `.or` / `|` for disjunctions:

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
    .filter(col("sym").eq(sym("AAPL")).or(col("sym").eq(sym("GOOG"))))
    .execute()?;
# Ok(())
# }).unwrap();
```

Continue with [Group By](group-by.md) to aggregate the filtered rows.
