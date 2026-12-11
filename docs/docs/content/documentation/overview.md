# :material-file-document: Documentation

This is the reference for working with `rayforce` in depth. Everything builds on
one handle, [`Value`](data-types/values.md), and runs inside the one live
runtime a [`Runtime::scope`](../get-started/technical-details.md) closure
gets. From there you assemble typed columns into [tables](table/overview.md),
shape them with a fluent
[query DSL](query-guide/overview.md), and move them across the wire with
[serialization](serialization.md) and the [IPC client](ipc.md).

These pages are the guide. The API reference, each type and method with its
edge cases, errors and an example, is on [docs.rs](https://docs.rs/rayforce/2).

/// note | Assume a live runtime
Every runtime-dependent example in these pages assumes you have started a
runtime first:

```rust
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## :material-map-outline: Map of the documentation

### :octicons-database-16: [Data Types](data-types/overview.md)

The value model: atoms, vectors, lists, dicts, and tables, plus the std
conversions, std time, and `jiff` or `chrono` temporal support on request. Start with
[Values & Conversions](data-types/values.md).

### :material-table: [Table](table/overview.md)

Build columnar tables with [`Value::table`](table/create.md), read columns and rows
back, transform them, and round-trip them through
[CSV and splayed/parted on-disk formats](table/save-and-fetch.md).

### :material-database-eye-outline: [Query Guide](query-guide/overview.md)

The fluent query DSL: [expressions](query-guide/expressions.md) built with
`col(..)` and operator overloads, [`select`](query-guide/select.md) with
[filtering](query-guide/where.md), [grouping](query-guide/group-by.md), and
[ordering](query-guide/order-by.md), plus [`update`](query-guide/update.md),
[inserts/upserts](query-guide/insert.md), and [joins](query-guide/joins.md).

### :material-network: [IPC](ipc.md)

Connect to a running RayforceDB server with `ipc::Connection`, execute queries, and
exchange `Value`s over RayforceDB's native protocol.

### :material-swap-horizontal: [Serialization](serialization.md)

Turn any `Value` into bytes with `Value::serialize()` and back with
`Value::deserialize(rt, bytes)` — the same wire format the IPC layer uses.

### :material-alert-circle-outline: Errors

Every fallible call returns `rayforce::Result`, whose error is
`rayforce::Error`. Match on `err.code()`, an `ErrorCode` such as `Type`,
`Name` or `Io`. The text is one line, `code: message`, meant for people. Each
function's page on [docs.rs](https://docs.rs/rayforce/2) lists the codes it
returns.

An error that wraps another, such as an OS error or one of your own passed
to `Error::other`, behaves like `std::io::Error`. Its text already holds
the wrapped error's text, `err.get_ref()` returns the wrapped error to
downcast, and `source()` is the wrapped error's own source. A report that
walks `source()`, such as anyhow's `{:#}`, prints each cause once.

```rust
use rayforce::{Error, ErrorCode};

let parse = "x".parse::<i64>().unwrap_err();
let err = Error::new(ErrorCode::Parse, parse);
assert_eq!(err.to_string(), "parse: invalid digit found in string");
assert!(err.get_ref().is_some_and(|e| e.is::<std::num::ParseIntError>()));
assert!(std::error::Error::source(&err).is_none());
```

## :material-arrow-right: Where to start

If you are new, read [Data Types](data-types/overview.md) and the
[Query Guide](query-guide/overview.md) in order. If you already have a
RayforceDB server running, jump straight to [IPC](ipc.md).
