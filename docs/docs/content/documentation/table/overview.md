# :octicons-table-24: Table

A table is a named collection of equal-length column vectors — a schema
(the ordered column names) plus the data (one typed [:material-vector-line: Vector](../data-types/vector.md)
per column). Every column carries its own [data type](../data-types/overview.md),
and every column must have the same number of rows. The API reference for a
table's methods is on docs.rs, under
[`Value`](https://docs.rs/rayforce/2/rayforce/struct.Value.html)'s `Value<Table>` methods.

```rust
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector};
use rayforce::{Runtime, Value};

Runtime::scope(|_rt| {
    let t = Value::table(
        &["sym", "price", "size"],
        &[
            Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(),
            Value::try_from([101.5f64, 202.0, 303.25])?,
            Value::try_from([10i64, 20, 30])?,
        ],
    )?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## A kind of `Value`

A table is a [`Value`](../data-types/values.md) of kind `Table`:
`Value::table` returns a `Value<Table>`, and the table methods live on that
type. Moving between the two is cheap: borrow it as a plain value with
`as_any()`, widen it with `into_any()`, or narrow a table-shaped `Value` back
with `try_into()`. See [Create a Table](create.md#interoperating-with-value)
for the full set of conversions.

!!! note "`len()` counts rows"
    On a `Value<Table>`, `len()` is the row count, the same as
    [`nrows()`](access-values.md#shape-and-counts).

## Display prints a grid

A `Value<Table>` implements `Display`, so `println!("{t}")` renders a formatted grid
with column names, per-column types, and a row/column footer:

```text
┌──────┬────────┬─────────────────────┐
│ sym  │ price  │        size         │
│ SYM  │  F64   │         I64         │
├──────┼────────┼─────────────────────┤
│ AAPL │ 101.5  │ 10                  │
│ MSFT │ 202.0  │ 20                  │
│ GOOG │ 303.25 │ 30                  │
├──────┴────────┴─────────────────────┤
│ 3 rows (3 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

## `Clone`

A `Value<Table>` is `Clone`. Cloning is cheap: it bumps the table's reference
count rather than copying the data, so you can freely keep a copy
before handing a table off to a transform or query.

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["x"], &[Value::try_from([1i64, 2, 3])?])?;
    let snapshot = t.clone();
    let trimmed = t.head(2)?;        // original is untouched
    assert_eq!(snapshot.nrows(), 3);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## What you can do with a table

| Task | Page |
|------|------|
| Build a table from typed columns | [Create a Table](create.md) |
| Read shapes, columns, and individual cells | [Access Values](access-values.md) |
| Slice rows with `head` / `tail` / `take` | [Transform](transform.md) |
| Round-trip to and from CSV | [Save and Fetch](save-and-fetch.md) |
| Persist as splayed / partitioned tables | [Splayed and Parted](splayed-and-parted.md) |
| Select, filter, group, update, and join | [Query Guide](../query-guide/overview.md) |

!!! tip "Querying"
    Richer reshaping — projections, filters, grouped aggregations, updates, and
    joins — lives in the [Query Guide](../query-guide/overview.md). This section
    covers the table value itself.
