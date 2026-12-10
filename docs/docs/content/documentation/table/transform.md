# :material-table-edit: Transform

The simplest transforms slice rows off a [:octicons-table-24: Table](overview.md).
`head`, `tail`, and `take` each return a new `Value<Table>` and leave the original
untouched.

```rust
use rayforce::{Runtime, Table, Value};

Runtime::scope(|_rt| {
    let t = Value::table(
        &["sym", "price", "size"],
        &[
            Value::sym_vec(&["AAPL", "MSFT", "GOOG"]).into_any(),
            Value::vec(&[101.5f64, 202.0, 303.25]).into_any(),
            Value::vec(&[10i64, 20, 30]).into_any(),
        ],
    )?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## `head(n)` — first `n` rows

```rust
# use rayforce::{Runtime, Table, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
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
# use rayforce::{Runtime, Sym, Table, Value, Vector};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
    let bottom = t.tail(2)?;
    let sym: Value<Vector<Sym>> = bottom.column("sym")?.expect("a sym column").try_into()?;
    assert_eq!(sym.get(0)?.as_sym()?, "MSFT");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## `take(n)` — `n` rows, signed

`take(n)` takes `n` rows. The count is an `i64`: a **positive** `n` takes from
the front (like `head`), and a **negative** `n` takes from the end (like
`tail`).

```rust
# use rayforce::{Runtime, Sym, Table, Value, Vector};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
    let first_two = t.take(2)?;     // same rows as head(2)
    let last_two  = t.take(-2)?;    // same rows as tail(2)

    let first_sym: Value<Vector<Sym>> = first_two.column("sym")?.expect("a sym column").try_into()?;
    let last_sym: Value<Vector<Sym>> = last_two.column("sym")?.expect("a sym column").try_into()?;
    assert_eq!(first_sym.get(0)?.as_sym()?, "AAPL");
    assert_eq!(last_sym.get(0)?.as_sym()?, "MSFT");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! note "`head`/`tail`/`take` all take `i64`"
    All three accept an `i64`. `head(n)` and `tail(n)` use the magnitude of `n`;
    `take(n)` additionally interprets the sign to pick the front or the back.

## Beyond row slicing

For richer reshaping — choosing and renaming columns, filtering rows, grouped
aggregations, computed/updated columns, and joins — use the query DSL:

- [Select](../query-guide/select.md) — project and aggregate columns
- [Where](../query-guide/where.md) — filter rows by predicate
- [Group By](../query-guide/group-by.md) — aggregate by key
- [Update](../query-guide/update.md) — add or modify columns
- [Joins](../query-guide/joins.md) — inner, left, and as-of joins

See the [Query Guide overview](../query-guide/overview.md) to get started.
