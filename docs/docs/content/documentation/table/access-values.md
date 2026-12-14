# :material-table-eye: Access Values

Once you have a [:octicons-table-24: Table](overview.md) you can inspect its
shape, pull out whole columns, or read individual cells.

```rust
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector};
use rayforce::{Runtime, Value};

Runtime::scope(|_rt| {
    let t = Value::table(
        ["sym", "price", "size"],
        [
            Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(),
            Value::try_from([101.5f64, 202.0, 303.25])?,
            Value::try_from([10i64, 20, 30])?,
        ],
    )?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Shape and counts

| Method | Returns | Meaning |
|--------|---------|---------|
| `ncols()` | `usize` | number of columns |
| `nrows()` | `usize` | number of rows |
| `shape()` | `(usize, usize)` | `(rows, cols)` |
| `len()` | `usize` | number of rows, as `nrows()` |
| `column_names()` | `Result<Vec<TextBuf>>` | column names, in order, copied as they are; each compares with `&str`; `oom` when the core cannot make a name's text |

The API reference for each method is on docs.rs, under
[`Value`](https://docs.rs/rayforce/2/rayforce/struct.Value.html)'s
`Value<Table>` methods.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(["sym","price","size"], [Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    assert_eq!(t.ncols(), 3);
    assert_eq!(t.nrows(), 3);
    assert_eq!(t.shape(), (3, 3));
    assert_eq!(t.column_names()?, vec!["sym", "price", "size"]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! note "Row count"
    `len()` and `nrows()` both count rows on a `Value<Table>`.

## Whole columns

Get a column by name with `column(name)`, by position with `column_at(idx)`, or
grab them all with `columns()`. Each returns the column as a plain `Value`, a
new reference to it. A name the table lacks is an `Err` with
`ErrorCode::Name` (and interns nothing); a position past the last column is
one with `ErrorCode::Range`.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector};
# use rayforce::{ErrorCode, Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(["sym","price","size"], [Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    let price = t.column("price")?;        // by name
    let size  = t.column_at(2)?;           // by index
    let all   = t.columns()?;              // Vec<Value>, in column order

    assert_eq!(price.to_string(), "[101.5 202.0 303.25]");
    assert_eq!(all.len(), 3);
    assert_eq!(t.column("nope").unwrap_err().code(), ErrorCode::Name); // unknown name
    assert!(t.column_at(9).is_err());      // out of range -> Err
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Reading a column (zero-copy)

A column comes back as a plain `Value`; narrow it to its vector kind with
`try_into`, which fails if the column holds another type. A fixed-width column's
`with_slice(f)` then lends its storage to `f` directly — no allocation, no copy —
as a slice of the element type, `&[F64]` for an `F64` column, for the call
only. Each element's `get()` reads it, `None` for a null.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(["sym","price","size"], [Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    let price_col: Value<Vector<F64>> = t.column("price")?.try_into()?;
    let price = price_col.with_slice(|price: &[F64]| price.iter().map(|x| x.get()).collect::<Vec<_>>());
    assert_eq!(price, [Some(101.5), Some(202.0), Some(303.25)]);

    let size_col: Value<Vector<I64>> = t.column_at(2)?.try_into()?;
    let total: i64 = size_col.iter().filter_map(I64::get).sum();
    assert_eq!(total, 60);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! tip "Symbol and other columns"
    `with_slice` applies to the fixed-width types: the numeric, boolean,
    temporal and GUID vectors. A symbol or string column has no slice; read
    each element with `get`, below, or walk them with `iter`.

## A single element

On a narrowed fixed-width column, `get(i)` returns the element at row `i`, or
`None` past the last row. On a symbol or string column, `get(i)` returns
`Result<Option<Option<TextBuf>>>`, a copy: `None` past the last row,
`Some(None)` for the null, the empty value, and an `Err` where the core cannot
make the text.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector, F64};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(["sym","price","size"], [Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    let sym: Value<Vector<Sym>> = t.column("sym")?.try_into()?;
    let sym0 = sym.get(0)?.flatten().unwrap();
    assert_eq!(sym0, "AAPL");

    let price: Value<Vector<F64>> = t.column("price")?.try_into()?;
    assert_eq!(price.get(1).and_then(F64::get), Some(202.0));
    assert_eq!(price.get(9), None); // past the last row
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Next: [read every row into a struct of your own](read-into-structs.md), with the
`serde` feature, or [slice rows with `head` / `tail` / `take`](transform.md).
