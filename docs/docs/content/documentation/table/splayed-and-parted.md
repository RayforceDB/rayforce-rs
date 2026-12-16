# :material-view-column: Splayed and Parted

For larger datasets, a [:octicons-table-24: Table](overview.md) can be stored on
disk **column by column** (a *splayed* table) or split across a directory tree
of partitions (a *parted* table). Each column lives in its own file, so reads
can touch only the columns they need, and a load maps the files rather than
reading them into memory. The formats are `Splayed` and `Parted`, in
`rayforce::io`.

## Splayed — `Splayed::new`

`Splayed::new().save(&table, dir)` writes the table into directory `dir`, one
file per column, and `Splayed::new().load(rt, dir)` reads it back. Symbol
columns are written as positions in a **symbol file**, at `dir/.sym` unless
`sym(path)` names another. When the parent's name is digits and dots, as a
partition's is, the core keeps it one level up: `db/2024.01.15/trades` has its
symbols in `db/.sym`. One `Splayed` value holds that choice for both
directions, so keep it in a `let` and save and load through it. Paths are
path-like: a `&str`, a `Path` or a `PathBuf`.

```rust
use rayforce::io::Splayed;
use rayforce::text::sym;
use rayforce::types::{Vector, I64};
use rayforce::{table, Runtime, Value};

Runtime::scope(|rt| {
    let base = std::env::temp_dir().join(format!("splayed-{}", std::process::id()));
    let t = table! {
        "sym" => [sym("AAPL"), sym("MSFT"), sym("GOOG")],
        "price" => [101.5, 202.0, 303.25],
        "size" => [10_i64, 20, 30],
    }?;

    let splayed = Splayed::new().sym(base.join("sym"));
    splayed.save(&t, base.join("trades"))?;
    let loaded = splayed.load(rt, base.join("trades"))?;

    assert_eq!(loaded.shape(), (3, 3));
    let size: Value<Vector<I64>> = loaded.column("size")?.try_into()?;
    assert_eq!(size.iter().map(I64::get).collect::<Vec<_>>(), [Some(10), Some(20), Some(30)]);
    # std::fs::remove_dir_all(&base).ok();
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! warning "Load with the symbol file you saved with"
    A table saved with `sym(path)` reads its symbols back only with the
    **same** path. A load with another symbol file reads other symbols, with
    no error, whenever that file holds at least as many as the table's. One
    saved without loads without, which finds the core's default again. A
    table with no symbol column needs no symbol file at all.

## A database folder — `Splayed::in_db`

`Splayed::in_db(root)` keeps each table at `root/<name>` and one symbol file,
`root/.sym`, which every table under the root shares; `save` and `load` take
the table's name. A name may hold several components, such as
`2024.01.15/trades`. A name that is empty or absolute, or has a `..` component,
or one that starts with `.`, as `root/.sym` does, is refused with
`ErrorCode::Domain`. `sym(path)` still wins over `root/.sym`.

```rust
# use rayforce::io::Splayed;
# use rayforce::text::sym;
# use rayforce::{table, Runtime};
Runtime::scope(|rt| {
    let db = std::env::temp_dir().join(format!("db-{}", std::process::id()));
    let trades = table! { "sym" => [sym("AAPL"), sym("MSFT")], "size" => [10_i64, 20] }?;
    let quotes = table! { "sym" => [sym("MSFT"), sym("IBM")], "bid" => [201.5, 140.25] }?;

    let tables = Splayed::in_db(&db);
    tables.save(&trades, "trades")?;
    tables.save(&quotes, "quotes")?;
    assert_eq!(tables.load(rt, "quotes")?.nrows(), 2);
    # std::fs::remove_dir_all(&db).ok();
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! warning "`in_db` and `new` keep the symbols apart"
    A table saved with `Splayed::new()` at `root/trades` keeps its own
    `root/trades/.sym`, which `root/.sym` would decode wrongly, and one saved
    with `Splayed::in_db(root.join("2024.01.15"))` has its symbols in
    `root/2024.01.15/.sym`. Through `in_db(root)` with no `sym`, a load or a
    save of a table with a symbol file in a directory on the way to it is
    refused with `ErrorCode::Domain`: name the file its symbols are in with
    `sym`, on both ends, or remove that file if no table uses it. A table
    saved with `sym(path)` leaves no such file, so nothing stops a load of it
    through `root/.sym`.

The core holds a path in 1024 bytes with its NUL. A load takes a path of up to
1023 bytes. A save takes less, because it writes files after the path: the
table's directory leaves room for the longest of its files, such as
`/.write.lock` or `/<column>.tmp`, and the symbol file for `.tmp`. The core
measures a path as the kernel walks it, a symlink such as macOS's `/var`
expanded, and checks every path a save builds before it writes any. An empty
path, or one past that, is refused with `ErrorCode::Domain`, and a save's
message names the longest path that fits the table
([RayforceDB/rayforce#2588](https://github.com/RayforceDB/rayforce/issues/2588)).
A parted root with no room for the `/.sym` the core adds to it is
`ErrorCode::Io`.

## Parted — `Parted::in_db`

A *parted* (partitioned) table is a database root whose subdirectories, the
partitions (for example one per date), each hold a splayed copy of the table,
with the symbols in the root's `.sym`. `Parted::in_db(root).load(rt, name)`
loads the named table across every partition as one table, with the
partition's key as its first column. `Parted` has no save in this release:
write each partition with `Splayed::in_db(root)`, naming it
`<partition>/<name>`. The core decodes every partition with `root/.sym`, so a
load refuses, with `ErrorCode::Domain`, a partition that holds a symbol file of
its own, as `Splayed::in_db` on the partition writes.

```rust
# use rayforce::io::{Parted, Splayed};
# use rayforce::text::sym;
# use rayforce::{table, Runtime};
Runtime::scope(|rt| {
    let db = std::env::temp_dir().join(format!("pdb-{}", std::process::id()));
    let day = table! { "sym" => [sym("AAPL"), sym("MSFT")], "size" => [10_i64, 20] }?;
    Splayed::in_db(&db).save(&day, "2024.01.15/trades")?;
    Splayed::in_db(&db).save(&day, "2024.01.16/trades")?;

    let trades = Parted::in_db(&db).load(rt, "trades")?;
    assert_eq!(trades.nrows(), 4);
    assert_eq!(trades.column_names()?, ["date", "sym", "size"]);
    # std::fs::remove_dir_all(&db).ok();
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

!!! note "Round-trip safely"
    Save and load through the same format value, so the paths and the symbol
    file match. For a single-file, human-readable format instead, see
    [Save and Fetch (CSV)](save-and-fetch.md).
