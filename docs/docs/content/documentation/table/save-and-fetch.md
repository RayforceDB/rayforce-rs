# :material-content-save: Save and Fetch (CSV)

A [:octicons-table-24: Table](overview.md) can be written to and read back from
CSV. Writing is schema-free; reading requires you to declare the type of each
column up front.

## Writing — `write_csv`

`write_csv(path)` serializes the table to a CSV file at `path`.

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

    t.write_csv("/tmp/trades.csv")?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Reading — `Value::read_csv`

`Value::read_csv(rt, &[Elem], path)` reads a CSV, parsing each column as the
element type at the same position. There must be one type per column, in the
CSV's column order. A path is anything path-like: a `&str`, a `Path` or a
`PathBuf`.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Elem, Sym, Table, Vector, F64};
# use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    # t.write_csv("/tmp/trades.csv")?;
    let loaded = Value::read_csv(rt, &[Elem::Sym, Elem::F64, Elem::I64], "/tmp/trades.csv")?;

    assert_eq!(loaded.shape(), (3, 3));
    let price: Value<Vector<F64>> = loaded.column("price")?.expect("a price column").try_into()?;
    assert_eq!(price.iter().map(F64::get).collect::<Vec<_>>(), [Some(101.5), Some(202.0), Some(303.25)]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Every [`Elem`](../data-types/overview.md) is a column type the reader takes,
so a misspelled type is a compile error. The core's automatic integer type has
no `Elem`, so a column's width is always stated.

For columnar on-disk storage, see [Splayed and Parted](splayed-and-parted.md).
