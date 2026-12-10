# :material-human-greeting-variant: Introduction to Rayforce-RS

`rayforce` provides convenient, high-performance Rust bindings for
[RayforceDB](https://github.com/RayforceDB/rayforce) v2 — a lightweight,
SIMD-vectorized columnar database. It lets you build values, tables, and queries
with idiomatic Rust and run them inside the RayforceDB runtime with little-to-no
practical overhead.

```rust
use rayforce::expr::sum;
use rayforce::{col, sym, Runtime, Sym, Table, Value, Vector, I64};

Runtime::scope(|_rt| {
    let t = Value::table(
        &["sym", "price", "size"],
        &[
            Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG")])?.into_any(),
            Value::try_from([100.0f64, 200.0, 110.0, 300.0])?,
            Value::try_from([10i64, 20, 30, 40])?,
        ],
    )?;

    // select total:sum size by sym from t where price > 150.0
    let totals = t
        .select()
        .agg("total", sum(col("size")))
        .filter(col("price").gt(150.0))
        .by("sym")
        .execute()?;

    println!("{totals}");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-flash: Direct FFI, no shim

The bindings link the RayforceDB core (`librayforce.a`) directly and call its C
API natively. There is no separate process, no IPC shim, and no serialization
between your Rust code and the engine for in-process work.

!!! note "Zero-copy where it counts"
    A `Value` is a thin, reference-counted handle onto memory owned by the
    engine. Building a numeric column is a single `memcpy`
    (`Value::<Vector<I64>>::try_from([T])?`), and reading it back is zero-copy: a numeric column is
    exposed as a `&[T]` slice via `as_slice()` on its `Value<Vector<..>>` rather than copied
    element-by-element. Cloning a `Value` only bumps a refcount.

The result is a thin, ergonomic safe layer over a fast vectorized engine —
without the cost of crossing a process boundary.

## :material-run: 30-second quickstart

Engine work runs inside `Runtime::scope`. It starts the one runtime a process
may have, runs your closure on a thread of its own with the runtime token `rt`,
and tears the runtime down when the closure returns. A `Value` cannot leave the
closure, so return plain Rust data from it.
[Technical Details](technical-details.md) explains why.

```rust
use rayforce::{col, sym, Runtime, Sym, Table, Value, Vector};

Runtime::scope(|_rt| {
    // Build a table from typed columns.
    let trades = Value::table(
        &["sym", "price", "size"],
        &[
            Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL")])?.into_any(),
            Value::try_from([100.0f64, 200.0, 110.0])?,
            Value::try_from([10i64, 20, 30])?,
        ],
    )?;

    // Filter and project with the fluent query DSL.
    let big = trades
        .select()
        .filter(col("size").gt(15i64))
        .execute()?;

    println!("{big}");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! tip "Integer literals default to `i32`"
    A bare literal like `42` is `i32` in Rust. Annotate the element type when you
    build non-`i32` vectors or atoms — `Value::<Vector<I64>>::try_from([1i64, 2, 3])?`,
    `col("size").gt(15i64)`.

## :material-arrow-right: Next steps

- [:octicons-package-16: Installation](installation.md) — prerequisites and how to
  build against a local RayforceDB core.
- [:material-cog-outline: Technical Details](technical-details.md) — the two-crate
  workspace, the `Value` RAII model, and the single-thread runtime.
- [:material-file-document: Documentation](../documentation/overview.md) — data
  types, tables, the query guide, IPC, and serialization.
- [:material-api: API reference](https://docs.rs/rayforce) on docs.rs: every
  type and method, with its edge cases and an example.
