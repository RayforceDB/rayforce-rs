# :material-content-save: Save and Fetch (CSV)

A [:octicons-table-24: Table](overview.md) can be written to and read back from
CSV with the `Csv` format of `rayforce::io`. Writing is schema-free; reading
detects each column's type, or takes the types you name.

## Writing — `Csv::save`

`Csv::new().save(&table, path)` writes a header line of the column names, then
a line per row, replacing a file at `path`. A path is anything path-like: a
`&str`, a `Path` or a `PathBuf`.

```rust
use rayforce::io::Csv;
use rayforce::text::sym;
use rayforce::{table, Runtime};

Runtime::scope(|_rt| {
    let t = table! {
        "sym" => [sym("AAPL"), sym("MSFT"), sym("GOOG")],
        "price" => [101.5, 202.0, 303.25],
        "size" => [10_i64, 20, 30],
    }?;

    let path = std::env::temp_dir().join(format!("trades-{}.csv", std::process::id()));
    Csv::new().save(&t, &path)?;
    # std::fs::remove_file(&path).ok();
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Reading — `Csv::load`

`Csv::new().load(rt, path)` reads a CSV and leaves each column's type to the
core, which detects it by how the text looks. A save and a load keep a column's
type only when you name it: a string column reads back as symbols, a symbol
that looks like a number, a date or a boolean as that type, `007` as the
integer 7, and an `I32` as an `I64`. A whole-number `F64` reads back as one: a
save writes it with its `.0`, as `150.0`.
`column_types(&[Elem])` names the type of each column instead, one per column
in the file's order. A `Csv` holds its column types for both directions, and a
save ignores them.

!!! warning "A load drops what it cannot read, with no error"
    The core reads leniently. A cell that does not read as its column's type,
    or a number past the type's range, loads as a null, or as `false` in a `B8`
    column and `0` in a `U8` one, which have no null. A short row is padded
    with nulls, and cells past the last column are dropped.

```rust
# use rayforce::io::Csv;
# use rayforce::text::sym;
# use rayforce::types::{Elem, Vector, F64};
# use rayforce::{table, Runtime, Value};
Runtime::scope(|rt| {
    # let t = table! { "sym" => [sym("AAPL"), sym("MSFT"), sym("GOOG")], "price" => [101.5, 202.0, 303.25], "size" => [10_i64, 20, 30] }?;
    let path = std::env::temp_dir().join(format!("trades-read-{}.csv", std::process::id()));
    # Csv::new().save(&t, &path)?;
    let detected = Csv::new().load(rt, &path)?;
    assert_eq!(detected.shape(), (3, 3));

    let csv = Csv::new().column_types(&[Elem::Sym, Elem::F64, Elem::I64]);
    let loaded = csv.load(rt, &path)?;
    let price: Value<Vector<F64>> = loaded.column("price")?.try_into()?;
    assert_eq!(price.iter().map(F64::get).collect::<Vec<_>>(), [Some(101.5), Some(202.0), Some(303.25)]);
    # std::fs::remove_file(&path).ok();
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Every [`Elem`](../data-types/overview.md) is a column type the reader takes,
so a misspelled type is a compile error. The core's automatic integer type has
no `Elem`, so a column's width, once named, is always stated.

For columnar on-disk storage, see [Splayed and Parted](splayed-and-parted.md).
