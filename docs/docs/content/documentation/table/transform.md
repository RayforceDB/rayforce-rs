# :material-table-edit: Transform

The simplest transforms slice rows off a [:octicons-table-24: Table](overview.md).
`head`, `tail`, and `take` each return a new `Value<Table>` and leave the original
untouched.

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

## `head(n)` — first `n` rows

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    let top = t.head(2)?;
    assert_eq!(top.nrows(), 2);
    println!("{top}");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

```text
┌──────┬───────┬──────────────────────┐
│ sym  │ price │         size         │
│ SYM  │  F64  │         I64          │
├──────┼───────┼──────────────────────┤
│ AAPL │ 101.5 │ 10                   │
│ MSFT │ 202.0 │ 20                   │
├──────┴───────┴──────────────────────┤
│ 2 rows (2 shown) 3 columns (3 shown)│
└─────────────────────────────────────┘
```

## `tail(n)` — last `n` rows

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    let bottom = t.tail(2)?;
    let sym: Value<Vector<Sym>> = bottom.column("sym")?.expect("a sym column").try_into()?;
    assert_eq!(sym.get(0)?.flatten().unwrap(), "MSFT");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

`head(n)` and `tail(n)` stop at the row count, as `Iterator::take` does:
asking for more rows than the table has returns every row, and an empty table
returns an empty table.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    assert_eq!(t.head(10)?.nrows(), 3);
    assert_eq!(t.tail(10)?.nrows(), 3);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## `take(n)` — `n` rows, signed

`take(n)` takes `n` rows. The count is an `i64`: a **positive** `n` takes from
the front (like `head`), and a **negative** `n` takes from the end (like
`tail`). It is the core's `take`, and it always answers `|n|` rows: past the
row count the rows repeat, so `take(5)` of a 3-row table is rows 1, 2, 3, 1, 2.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    let first_two = t.take(2)?;     // same rows as head(2)
    let last_two  = t.take(-2)?;    // same rows as tail(2)

    let first_sym: Value<Vector<Sym>> = first_two.column("sym")?.expect("a sym column").try_into()?;
    let last_sym: Value<Vector<Sym>> = last_two.column("sym")?.expect("a sym column").try_into()?;
    assert_eq!(first_sym.get(0)?.flatten().unwrap(), "AAPL");
    assert_eq!(last_sym.get(0)?.flatten().unwrap(), "MSFT");

    let cycled: Value<Vector<Sym>> = t.take(5)?.column("sym")?.expect("a sym column").try_into()?;
    let cycled: Vec<_> = cycled.iter().map(Option::unwrap).collect();
    assert_eq!(cycled, ["AAPL", "MSFT", "GOOG", "AAPL", "MSFT"]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! note "`head` and `tail` take a `usize`, `take` an `i64`"
    A negative count to `head` or `tail` does not compile. `take(n)` alone is
    signed, because its sign picks the front or the back. For "at most `n`
    rows", use `head` or `tail`; `take` cycles.

## Beyond row slicing

For richer reshaping — choosing and renaming columns, filtering rows, grouped
aggregations, computed/updated columns, and joins — use the query DSL:

- [Select](../query-guide/select.md) — project and aggregate columns
- [Where](../query-guide/where.md) — filter rows by predicate
- [Group By](../query-guide/group-by.md) — aggregate by key
- [Update](../query-guide/update.md) — add or modify columns
- [Joins](../query-guide/joins.md) — inner, left, and as-of joins

See the [Query Guide overview](../query-guide/overview.md) to get started.
