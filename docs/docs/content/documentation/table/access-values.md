# :material-table-eye: Access Values

Once you have a [:octicons-table-24: Table](overview.md) you can inspect its
shape, pull out whole columns, or read individual cells.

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

## Shape and counts

| Method | Returns | Meaning |
|--------|---------|---------|
| `ncols()` | `usize` | number of columns |
| `nrows()` | `usize` | number of rows |
| `shape()` | `(usize, usize)` | `(rows, cols)` |
| `len()` | `usize` | number of rows, as `nrows()` |
| `column_names()` | `Vec<String>` | column names, in order |

```rust
# use rayforce::{Runtime, Table, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
    assert_eq!(t.ncols(), 3);
    assert_eq!(t.nrows(), 3);
    assert_eq!(t.shape(), (3, 3));
    assert_eq!(t.column_names(), vec!["sym", "price", "size"]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! note "Row count"
    `len()` and `nrows()` both count rows on a `Value<Table>`.

## Whole columns

Get a column by name with `column(name)`, by position with `column_at(idx)`, or
grab them all with `columns()`. Each returns the column as a plain `Value`, a
new reference to it. A name the table lacks gives `Ok(None)` (and interns
nothing); a position past the last column is an `Err`.

```rust
# use rayforce::{Runtime, Table, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
    let price = t.column("price")?;        // by name: Option<Value>
    let size  = t.column_at(2)?;           // by index
    let all   = t.columns()?;              // Vec<Value>, in column order

    assert!(price.is_some());
    assert_eq!(all.len(), 3);
    assert!(t.column("nope")?.is_none());  // unknown name -> None
    assert!(t.column_at(9).is_err());      // out of range -> Err
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Reading a column (zero-copy)

A column comes back as a plain `Value`; narrow it to its vector kind with
`try_into`, which fails if the column holds another type. A fixed-width column's
`as_slice()` then borrows its storage directly — no allocation, no copy.

```rust
# use rayforce::{Runtime, Table, Value, Vector, F64, I64};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
    let price_col: Value<Vector<F64>> = t.column("price")?.expect("a price column").try_into()?;
    let price: &[f64] = price_col.as_slice();
    assert_eq!(price, &[101.5, 202.0, 303.25]);

    let size_col: Value<Vector<I64>> = t.column_at(2)?.try_into()?;
    let size: &[i64] = size_col.as_slice();
    assert_eq!(size, &[10, 20, 30]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! tip "Symbol and other columns"
    `as_slice()` applies to the fixed-width types: the numeric, boolean,
    temporal and GUID vectors. A symbol or string column has no slice; read
    each element with `get`, below, or copy it out with `to_vec`.

## A single element

On a narrowed column, `get(i)` returns the element at row `i` as a `Value`,
which you can then read with the matching `as_*` accessor.

```rust
# use rayforce::{Runtime, Sym, Table, Value, Vector, F64};
Runtime::scope(|_rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::sym_vec(&["AAPL","MSFT","GOOG"]).into_any(), Value::vec(&[101.5f64,202.0,303.25]).into_any(), Value::vec(&[10i64,20,30]).into_any()])?;
    let sym: Value<Vector<Sym>> = t.column("sym")?.expect("a sym column").try_into()?;
    let sym0 = sym.get(0)?.as_sym()?;
    assert_eq!(sym0, "AAPL");

    let price: Value<Vector<F64>> = t.column("price")?.expect("a price column").try_into()?;
    let price1 = price.get(1)?.as_f64()?;
    assert_eq!(price1, 202.0);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Next: [slice rows with `head` / `tail` / `take`](transform.md).
