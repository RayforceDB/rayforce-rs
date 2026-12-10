# :material-view-column: Splayed and Parted

For larger datasets, a [:octicons-table-24: Table](overview.md) can be stored on
disk **column by column** (a *splayed* table) or split across a directory tree
of partitions (a *parted* table). Each column lives in its own file, so reads
can touch only the columns they need.

## Save splayed — `save_splayed`

`save_splayed(dir, sym_path)` writes the table into directory `dir`, one file
per column. Symbol columns are written as positions in a **symbol file**. The
second argument is its path; with `None` it is `dir/.sym`, or the parted
root's `.sym` when `dir` is a partition. Both paths are path-like (a
`&str`, a `Path` or a `PathBuf`) and of the same type, so a bare `None`
needs no annotation.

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

    // a symbol file shared by every table under /tmp/db
    t.save_splayed("/tmp/db/trades", Some("/tmp/db/sym"))?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! warning "Load with the symbol file you saved with"
    A table saved with `Some(path)` loads only with the **same** path. One
    saved with `None` loads with `None`, which finds `dir/.sym` again. A table
    with no symbol column needs no symbol file at all.

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    // no symbol file named: one goes to /tmp/db/nums/.sym if needed
    let nums = Value::table(
        &["a", "b"],
        &[Value::try_from([1i64, 2, 3])?, Value::try_from([1.0f64, 2.0, 3.0])?],
    )?;
    nums.save_splayed("/tmp/db/nums", None)?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

The core holds a path in 1024 bytes with its NUL. A load takes a path of up to
1023 bytes. A save takes less, because it writes files after the path: `dir`
leaves room for `/.write.lock`, or `/<column>.tmp` for a longer column name,
and `sym_path` for `.tmp`. An empty path, or one past that, is refused with
`ErrorCode::Range` before anything is written or read. The core writes the
symbol file at its real path, so a relative path or a symlink can still make
it too long, and the core then fails the save with `ErrorCode::Io`.

## Load splayed — `Value::load_splayed`

`Value::load_splayed(rt, dir, sym_path)` reads a splayed table back. Pass the
same `sym_path` you saved with, or `None` for a table saved with `None`.

```rust
# use rayforce::text::sym;
# use rayforce::types::{Sym, Table, Vector, I64};
# use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    # let t = Value::table(&["sym","price","size"], &[Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?.into_any(), Value::try_from([101.5f64,202.0,303.25])?, Value::try_from([10i64,20,30])?])?;
    # t.save_splayed("/tmp/db/trades", Some("/tmp/db/sym"))?;
    let loaded = Value::load_splayed(rt, "/tmp/db/trades", Some("/tmp/db/sym"))?;

    assert_eq!(loaded.shape(), (3, 3));
    let size: Value<Vector<I64>> = loaded.column("size")?.expect("a size column").try_into()?;
    assert_eq!(size.iter().map(I64::get).collect::<Vec<_>>(), [Some(10), Some(20), Some(30)]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## Load parted — `Value::load_parted`

A *parted* (partitioned) table is a directory whose top level is split into
partitions (for example, one subdirectory per date), each holding a splayed copy
of the table. `Value::load_parted(rt, root, name)` loads the named table across
all partitions under `root` into a single table.

```rust
# use rayforce::types::Table;
# use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    # let _ = || -> rayforce::Result<()> {
    let trades = Value::load_parted(rt, "/tmp/pdb", "trades")?;
    println!("{} rows across all partitions", trades.nrows());
    # Ok(()) };
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! note "Round-trip safely"
    Save and load with matching paths and symfiles. For a single-file,
    human-readable format instead, see [Save and Fetch (CSV)](save-and-fetch.md).
