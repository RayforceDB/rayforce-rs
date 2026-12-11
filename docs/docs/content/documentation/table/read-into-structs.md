# :material-table-arrow-right: Read into Structs

With the opt-in `serde` feature, `rayforce::serde::from_table` reads every row
of a [:octicons-table-24: Table](overview.md) into a type of your own that
derives serde's `Deserialize`, instead of zipping one column iterator per field
by hand.

```toml
[dependencies]
rayforce = { version = "2.0.0-beta.1", features = ["serde"] }
serde = { version = "1", features = ["derive"] }
```

Each row is a map from column name to cell, read by index from its column, so
no row is copied out first. Serde's own rules match the names to the fields:
`#[serde(rename = "...")]` names the column a field reads, a column the type
has no field for is ignored and never read, and a field no column names is an
error unless it is an `Option` or has a `#[serde(default)]`. A type that
buffers cells to read later, as `#[serde(flatten)]` and untagged or internally
tagged enums do, reads every cell, those of the columns it lacks included. A
cell that fails to read on its own, such as a dict, text that is not UTF-8 or a
time outside one day, then fails the row.

```rust
use rayforce::types::Table;
use rayforce::{Runtime, Value};
use serde::Deserialize;

#[derive(Debug, PartialEq, Deserialize)]
struct Trade {
    sym: String,
    #[serde(rename = "px")]
    price: f64,
    qty: Option<i64>,
    ts: String,
}

let trades = Runtime::scope(|rt| {
    let t: Value<Table> = rt
        .eval(
            "(table [sym px qty ts venue] (list ['AAPL 'MSFT] [189.5 402.25] [100 0Nl] \
             [2024.02.29D12:30:45.000000000 2024.02.29D12:31:00.500000000] ['X 'Y]))",
        )?
        .try_into()?;
    rayforce::serde::from_table::<Trade>(&t)
})?;
assert_eq!(
    trades[1],
    Trade {
        sym: "MSFT".into(),
        price: 402.25,
        qty: None,
        ts: "2024-02-29T12:31:00.500000000Z".into(),
    }
);
# Ok::<(), rayforce::Error>(())
```

## What each cell reads as

| Cell | Offered as |
|------|------------|
| `B8` | `bool` |
| `U8`, `I16`, `I32`, `I64` | the matching integer |
| `F32`, `F64` | the matching float |
| `Date`, `Time`, `Timestamp` | ISO 8601 text: `2024-02-29`, `12:30:45.123`, `2024-02-29T12:30:45.123456789Z` |
| `Timespan` | `i64` nanoseconds |
| `Guid` | its 16 bytes: bytes, or `[u8; 16]` |
| `Sym`, `Str` | `str`, refused when not UTF-8; bytes, as they are, to a target that asks for bytes |
| a vector or a list, in a list column | a sequence of its cells |
| the element's null | `none` |

A null reads as `None` into an `Option` field, and a field that is no `Option`
refuses it. The null of a symbol or a string is its empty value. A newtype
struct, `struct Px(f64)`, reads the cell it wraps.

## Dates and times

The time cells are offered as text, so jiff's and chrono's types read them
through those crates' own `serde` features, whether or not rayforce's `jiff`
or `chrono` feature is on. A date past the years 0 to 9999 takes ISO 8601's
expanded form, a sign and at least six digits, `+010000-01-01`, which chrono
reads; jiff's dates end at 9999. A time outside one day, which the core can
hold, has no ISO 8601 form and is refused with `ErrorCode::Range`.

```rust
use rayforce::types::Table;
use rayforce::{Runtime, Value};
use serde::Deserialize;

#[derive(Deserialize)]
struct Print {
    ts: jiff::Timestamp,
}

let prints = Runtime::scope(|rt| {
    let t: Value<Table> = rt
        .eval("(table [ts] (list [2024.02.29D12:30:45.123456789]))")?
        .try_into()?;
    rayforce::serde::from_table::<Print>(&t)
})?;
assert_eq!(prints[0].ts.to_string(), "2024-02-29T12:30:45.123456789Z");
# Ok::<(), rayforce::Error>(())
```

A timespan is offered as its `i64` nanoseconds alone, which no duration type
reads: std's `Duration` reads a struct of seconds and nanoseconds, jiff's
`SignedDuration` text, and chrono's `TimeDelta` a pair. A field of one of them
refuses a timespan with `ErrorCode::Domain`; read an `i64` and convert it.

```rust
use rayforce::types::Timespan;
use rayforce::{ErrorCode, Runtime};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Wait<D> {
    span: D,
}

Runtime::scope(|_rt| {
    let t = rayforce::table! { "span" => [Timespan::try_from(1_500_000_000)?] }?;
    let err = rayforce::serde::from_table::<Wait<std::time::Duration>>(&t).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Domain);
    # let err = rayforce::serde::from_table::<Wait<jiff::SignedDuration>>(&t).unwrap_err();
    # assert_eq!(err.code(), ErrorCode::Domain);
    # let err = rayforce::serde::from_table::<Wait<chrono::TimeDelta>>(&t).unwrap_err();
    # assert_eq!(err.code(), ErrorCode::Domain);
    let waits = rayforce::serde::from_table::<Wait<i64>>(&t)?;
    let span = jiff::SignedDuration::from_nanos(waits[0].span);
    assert_eq!(span, jiff::SignedDuration::from_millis(1500));
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Errors

An error names the row, counted from 0, and the column whose cell or name it
met, so a null in a field that is no `Option` reads
`domain: row 1: column "qty": invalid type: Option value, expected i64`. A
missing field's error names its row only, and an out-of-memory error neither.
What the target refuses is `ErrorCode::Domain`; `rayforce::Error` implements
`serde::de::Error`, and its `custom` answers `Domain`. A dict, a table or a
lambda in a list column is refused with `ErrorCode::Type`, and so is a cell of
a column that is neither a vector nor a list, such as a parted table's.

```rust
use rayforce::types::Table;
use rayforce::{ErrorCode, Runtime, Value};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Fill {
    qty: i64,
}

Runtime::scope(|rt| {
    let t: Value<Table> = rt.eval("(table [qty] (list [10 0Nl]))")?.try_into()?;
    let err = rayforce::serde::from_table::<Fill>(&t).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Domain);
    assert!(err.to_string().starts_with("domain: row 1: column \"qty\""));
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

The API reference is on docs.rs, under
[`rayforce::serde::from_table`](https://docs.rs/rayforce/2/rayforce/serde/fn.from_table.html).

Next: [slice rows with `head` / `tail` / `take`](transform.md).
