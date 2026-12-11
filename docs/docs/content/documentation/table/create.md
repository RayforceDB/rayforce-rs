# :material-table-plus: Create a Table

Build a [:octicons-table-24: Table](overview.md) from a list of column names and
a matching list of typed column [:material-vector-line: Vectors](../data-types/vector.md).

## `table!`

`table! { name => column, .. }` writes each column name beside its column and
returns a `Result<Value<Table>>`. The columns may differ in type: a typed
vector, an array or a native `Vec<f64>` or `Vec<i64>` each go in as they are.

```rust
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector};
use rayforce::{table, Runtime, Value};

Runtime::scope(|_rt| {
    let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?;
    let t = table! {
        "sym" => syms,                      // symbol column
        "price" => [101.5, 202.0, 303.25],  // f64 column
        "size" => vec![10_i64, 20, 30],     // i64 column
    }?;

    assert_eq!(t.shape(), (3, 3));   // (rows, cols)
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

/// note | `table!` hides a `?`
Each column goes through `Value::try_from(column)?` before the table is
built, and that `?` returns from the function `table!` is written in, so the
function must return a `Result` whose error converts from `rayforce::Error`.
A column the conversion refuses makes it return the error: a NaN or an
`i64::MIN` in a native `Vec`, the core's nulls, is `ErrorCode::Range`. What
the table itself refuses, such as columns of different lengths, comes back in
the `Result` the macro gives.
///

## `Value::table`

`Value::table([names], [columns])` takes an array of names and an array of
columns of the same length, which the compiler checks, and returns a
`Result<Value<Table>>`. The columns are matched to names by position. Columns
of one type go in as they are:

```rust
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    let bids = vec![101.5, 202.0];
    let asks = vec![101.6, 202.1];
    let t = Value::table(["bid", "ask"], [bids, asks])?;
    assert_eq!(t.shape(), (2, 2));
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Columns of mixed types go in as `[Value; N]`, each widened to a plain `Value`
with `into_any()`, or through `table!`. An array of `Value::try_from(..)?`
alone does not infer which `Value` each one is, and neither does
`[x.into(), y.into()]`.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Vector};
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
    let pxs = Value::try_from([101.5, 202.0])?;
    let t = Value::table(["sym", "px"], [syms.into_any(), pxs])?;
    assert_eq!(t.shape(), (2, 2));
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## `Value::table_from`

`Value::table_from(&names, columns)` takes names and columns whose count is
known only at run time: slices or `Vec`s. It checks that the counts match
when it runs, and it is the simpler way to a table of zero columns. Neither
`Value::table([], [])` nor `Value::table_from(&[], [])` can infer the type of
the names, so zero columns state it: `Value::table_from::<&str>(&[], [])`, as
the example below does. A table's `column_names()` are
`TextBuf`s, which give a `&str` through `as_str()?`:

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    let names: Vec<String> = t
        .column_names()?
        .iter()
        .map(|n| n.as_str().map(str::to_owned))
        .collect::<Result<_, _>>()?;
    let copy = Value::table_from(&names, t.columns()?)?;
    assert_eq!(copy.shape(), (2, 2));
    let none = Value::table_from::<&str>(&[], [])?;
    assert_eq!(none.shape(), (0, 0));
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

The vectors differ in their Rust types, so they go into one `Value::table`
array as plain values, `into_any()` widening each one, or into `table!` as
they are.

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

`Value::table` with a different count of names and columns does not compile.
`Value::table_from` checks that count when it runs. Both check the rest when
they run, and return an error if:

- a name is empty or used twice,
- a column is not a vector or a list, or
- the columns do not all have the same number of rows.

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    // mismatched row counts -> Err
    let bad = Value::table(["a", "b"], [vec![1_i64, 2, 3], vec![10, 20]]);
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
    # let t = Value::table(["x"], [[1i64, 2, 3]])?;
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
