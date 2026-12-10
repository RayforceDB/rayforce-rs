# :material-table-plus: Create a Table

Build a [:octicons-table-24: Table](overview.md) from a list of column names and
a matching list of typed column [:material-vector-line: Vectors](../data-types/vector.md).

## `Value::table`

`Value::table(&[names], &[columns])` takes the column names and one vector per
column, each widened to a plain `Value` with `into_any()`, and returns a
`Value<Table>`. The columns are matched to names by position.

```rust
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector, I64};
use rayforce::{Runtime, Value};

Runtime::scope(|_rt| {
    let t = Value::table(
        &["sym", "price", "size"],
        &[
            Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(),  // symbol column
            Value::try_from([101.5f64, 202.0, 303.25])?,     // f64 column
            Value::try_from([10i64, 20, 30])?,               // i64 column
        ],
    )?;

    assert_eq!(t.shape(), (3, 3));   // (rows, cols)
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Building columns

Columns are ordinary vectors. The two you'll reach for most are:

- `Value::<Vector<I64>>::try_from([1, 2, 3])?` and
  `Value::<Vector<F64>>::try_from([1.5, 2.5])?` for `i64` and `f64` columns.
  Any other width builds from its element type with `From`:
  `Value::<Vector<I32>>::from([I32::try_from(1)?, I32::NULL])`.
- `Value::<Vector<Sym>>::try_from([sym("a"), ..])?` for interned symbol
  columns (e.g. tickers, tags).

The vectors differ in their Rust types, so they go into `Value::table`'s slice
as plain values: `into_any()` widens each one.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Vector, F64, I64};
# use rayforce::Value;
# rayforce::Runtime::scope(|_rt| {
let ints   = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
let floats = Value::<Vector<F64>>::try_from([1.5f64, 2.5, 3.5])?;
let syms   = Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?;
# Ok(())
# }).unwrap();
```

!!! tip "An unsuffixed integer is an `i64`"
    Only `i64` and `f64` convert directly, so `[1, 2, 3]` builds an `I64`
    column. Another width goes through its element type, as above. See
    [Integers](../data-types/integers.md) for the full type list, and
    [Strings](../data-types/string.md) for `string(..)` if you need real
    string columns rather than symbols.

## Validation

`Value::table` validates the inputs and returns a `Result`. It fails if:

- the number of names does not equal the number of columns,
- a column is not a vector or a list, or
- the columns do not all have the same number of rows.

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    // mismatched row counts -> Err
    let bad = Value::table(
        &["a", "b"],
        &[Value::try_from([1i64, 2, 3])?, Value::try_from([10i64, 20])?],
    );
    assert!(bad.is_err());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Interoperating with `Value`

A `Value<Table>` is a [`Value`](../data-types/values.md) whose kind is known,
so you can convert freely in both directions:

| Method | Direction | Notes |
|--------|-----------|-------|
| `Value::<Table>::try_from(v)` / `v.try_into()` | `Value` → `Value<Table>` | `Err` if `v` is not a table |
| `value.downcast_ref::<Table>()` | `&Value` → `Option<&Value<Table>>` | borrow; `None` if not a table |
| `table.as_any()` | `Value<Table>` → `&Value` | borrow as a plain value |
| `table.into_any()` | `Value<Table>` → `Value` | take ownership |

The API reference for each conversion is on docs.rs:
[`Value`](https://docs.rs/rayforce/2/rayforce/struct.Value.html).

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    # let t = Value::table(&["x"], &[Value::try_from([1i64, 2, 3])?])?;
    let v: Value = t.clone().into_any();
    assert!(v.downcast_ref::<Table>().is_some());

    let back: Value<Table> = v.try_into()?;      // or Value::<Table>::try_from(v)
    assert_eq!(back.nrows(), 3);

    // non-table values cannot become a Table
    assert!(Value::<Table>::try_from(Value::try_from(5)?).is_err());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Next: [access columns and values](access-values.md).
