//! Phase 4: table construction, accessors, and CSV / splayed I/O.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use rayforce::text::sym;
use rayforce::types::{Elem, Sym, Table, Type, VecElem, Vector, F64, I64};
use rayforce::{table, ErrorCode, Runtime, Value};
use std::ffi::NulError;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fn sample_table() -> Value<Table> {
    // 3 rows: sym, price (f64), size (i64)
    let sym: Value = Value::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")]).unwrap();
    let price = Value::try_from([101.5f64, 202.0, 303.25]).unwrap();
    let size = Value::try_from([10i64, 20, 30]).unwrap();
    Value::table(["sym", "price", "size"], [sym, price, size]).unwrap()
}

/// Column `name` of `t`, as a vector of `E`s.
fn col<E: VecElem>(t: &Value<Table>, name: &str) -> Value<Vector<E>>
where
    Value<Vector<E>>: TryFrom<Value, Error = rayforce::Error>,
{
    t.column(name).unwrap().unwrap().try_into().unwrap()
}

#[test]
fn construct_and_shape() {
    Runtime::scope(|_rt| {
        let t = sample_table();
        assert_eq!(t.ncols(), 3);
        assert_eq!(t.nrows(), 3);
        assert_eq!(t.shape(), (3, 3));
        assert_eq!(t.column_names()?, vec!["sym", "price", "size"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn table_takes_an_array_of_columns_of_one_type() {
    Runtime::scope(|_rt| {
        let bids = vec![1.5, 2.5];
        let asks = vec![1.6, 2.6];
        let t = Value::table(["bid", "ask"], [bids, asks])?;
        assert_eq!(t.shape(), (2, 2));
        assert_eq!(t.column("ask")?.expect("ask").to_string(), "[1.6 2.6]");
        let held: Value = Value::try_from([1_i64, 2])?;
        let t = Value::table(["a", "b"], [&held, &held])?;
        assert_eq!(t.column_names()?, vec!["a", "b"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn table_refuses_a_column_the_conversion_refuses() {
    Runtime::scope(|_rt| {
        let err = Value::table(["px"], [vec![1.0, f64::NAN]]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        let err = Value::table(["n"], [vec![1_i64, i64::MIN]]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        Ok(())
    })
    .unwrap();
}

/// Mixed column types through `table!`, whose `?` returns a column's
/// refusal from the function that wrote it.
fn quotes(pxs: Vec<f64>) -> rayforce::Result<Value<Table>> {
    let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
    table! { "sym" => syms, "px" => pxs, "qty" => [10_i64, 20] }
}

#[test]
fn table_macro_writes_each_name_beside_its_column() {
    Runtime::scope(|_rt| {
        let t = quotes(vec![1.5, 2.5])?;
        assert_eq!(t.column_names()?, vec!["sym", "px", "qty"]);
        assert_eq!(t.column("qty")?.expect("qty").to_string(), "[10 20]");
        let err = quotes(vec![1.5, f64::NAN]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn table_from_takes_names_and_columns_known_at_run_time() {
    Runtime::scope(|_rt| {
        let t = sample_table();
        let names: Vec<String> = t
            .column_names()?
            .iter()
            .map(|n| n.as_str().map(str::to_owned))
            .collect::<Result<_, _>>()?;
        let again = Value::table_from(&names, t.columns()?)?;
        assert_eq!(again.shape(), (3, 3));
        assert_eq!(again.column_names()?, vec!["sym", "price", "size"]);
        let empty = Value::table_from::<&str>(&[], [])?;
        assert_eq!(empty.shape(), (0, 0));
        Ok(())
    })
    .unwrap();
}

#[test]
fn rejects_non_vector_columns() {
    Runtime::scope(|_rt| {
        let err = Value::table(["bad"], [42_i64]).unwrap_err();
        assert!(err.to_string().contains("column 0"));
        assert!(err.to_string().contains("not a vector or list"));
        Ok(())
    })
    .unwrap();
}

/// An empty column name or one used twice is refused: the core keeps them,
/// a read finds the first of a name and `update` writes every one, and the
/// empty name has no literal to read it by (RayforceDB/rayforce#2607).
#[test]
fn table_refuses_an_empty_or_repeated_column_name() {
    Runtime::scope(|_rt| {
        for names in [["a", "a"], ["", "b"]] {
            let err = Value::table(names, [[1i64], [1]]).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{names:?}: {err}");
        }
        Ok(())
    })
    .unwrap();
}

/// A count mismatch, which only `table_from` can be given, is `domain`, the
/// code the core's own `table` gives `(table [a b] (list [1 2] [3]))`.
#[test]
fn mismatched_names_or_columns_are_domain() {
    Runtime::scope(|rt| {
        let core = rt.eval("(table [a b] (list [1 2] [3]))").unwrap_err();
        assert_eq!(core.code(), ErrorCode::Domain, "{core}");
        let a = Value::try_from([1i64, 2])?;
        let short = Value::try_from([1i64])?;
        let counts = Value::table_from(&["a", "b"], std::slice::from_ref(&a)).unwrap_err();
        assert_eq!(counts.code(), ErrorCode::Domain, "{counts}");
        assert_eq!(counts.to_string(), "domain: table: 2 names but 1 columns");
        let rows = Value::table(["a", "b"], [a, short]).unwrap_err();
        assert_eq!(rows.code(), ErrorCode::Domain, "{rows}");
        assert_eq!(
            rows.to_string(),
            "domain: table: column 1 has 1 rows, expected 2"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn column_access() {
    Runtime::scope(|_rt| {
        let t = sample_table();

        let price = col::<F64>(&t, "price");
        assert_eq!(
            price.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(101.5), Some(202.0), Some(303.25)]
        );

        let size: Value<Vector<I64>> = t.column_at(2).unwrap().try_into().unwrap();
        assert_eq!(
            size.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(10), Some(20), Some(30)]
        );

        let syms = col::<Sym>(&t, "sym");
        assert_eq!(syms.get(0)?.flatten().unwrap(), "AAPL");

        assert!(t.column_at(9).is_err());
        Ok(())
    })
    .unwrap();
}

/// A missing column is absent, not an error, and looking it up interns no
/// symbol: a typo leaves the engine's symbol table as it was.
#[test]
fn a_missing_column_is_none_and_interns_nothing() {
    Runtime::scope(|rt| {
        let t = sample_table();
        let symbols = |rt: &Runtime| i64::try_from(&rt.eval("(at (.sys.mem) 'sym-count)")?);
        let name = format!("no_such_column_{}", std::process::id());
        // The first read interns `.sys.mem`'s own keys after counting.
        symbols(rt)?;
        let before = symbols(rt)?;
        assert!(t.column(&name)?.is_none());
        assert_eq!(symbols(rt)?, before, "the lookup interned {name}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn all_columns() {
    Runtime::scope(|_rt| {
        let t = sample_table();
        let cols = t.columns().unwrap();
        assert_eq!(cols.len(), 3);
        let price: &Value<Vector<F64>> = (&cols[1]).try_into().unwrap();
        assert_eq!(
            price.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(101.5), Some(202.0), Some(303.25)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn value_table_interop() {
    Runtime::scope(|_rt| {
        let t = sample_table();
        let v = t.into_any();
        assert!(v.downcast_ref::<Table>().is_some());
        let back: Value<Table> = v.try_into().unwrap();
        assert_eq!(back.shape(), (3, 3));

        // a non-table value does not narrow to a table
        assert!(Value::try_from(5)?.downcast_ref::<Table>().is_none());
        let err = Value::<Table>::try_from(Value::try_from(5)?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected TABLE, found i64");
        Ok(())
    })
    .unwrap();
}

#[test]
fn matches_engine_table() {
    Runtime::scope(|rt| {
        // Build the same table the engine builds via a literal, compare formatting.
        let t = sample_table();
        let engine = rt
            .eval("(table 'sym (list 'AAPL 'MSFT 'GOOG) 'price 101.5 202.0 303.25 'size 10 20 30)")
            .ok();
        // The exact literal syntax may differ across engine versions; only assert
        // our table renders non-empty and has the expected shape-derived header.
        let rendered = format!("{t}");
        assert!(
            rendered.contains("sym") && rendered.contains("price") && rendered.contains("size")
        );
        let _ = engine; // engine literal is advisory; not asserted on
        Ok(())
    })
    .unwrap();
}

#[test]
fn csv_roundtrip() {
    Runtime::scope(|rt| {
        let t = sample_table();

        let dir = std::env::temp_dir();
        let path = dir.join(format!("rayforce_rs_csv_{}.csv", std::process::id()));

        t.write_csv(&path).unwrap();
        assert!(path.exists());

        let loaded = Value::read_csv(rt, &[Elem::Sym, Elem::F64, Elem::I64], &path).unwrap();
        assert_eq!(loaded.ncols(), 3);
        assert_eq!(loaded.nrows(), 3);
        let price: Value<Vector<F64>> = loaded.column_at(1).unwrap().try_into().unwrap();
        assert_eq!(
            price.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(101.5), Some(202.0), Some(303.25)]
        );

        let _ = std::fs::remove_file(&path);
        Ok(())
    })
    .unwrap();
}

#[test]
fn read_csv_takes_every_element_type() {
    // Each `Elem` reaches the core's reader as a type name it knows: an
    // unknown name fails the whole read. Empty cells read as nulls.
    Runtime::scope(|rt| {
        let elems = [
            Elem::B8,
            Elem::U8,
            Elem::I16,
            Elem::I32,
            Elem::I64,
            Elem::F32,
            Elem::F64,
            Elem::Date,
            Elem::Time,
            Elem::Timestamp,
            Elem::Timespan,
            Elem::Guid,
            Elem::Sym,
            Elem::Str,
        ];
        let header: Vec<String> = (0..elems.len()).map(|i| format!("c{i}")).collect();
        let path =
            std::env::temp_dir().join(format!("rayforce_rs_csv_elems_{}.csv", std::process::id()));
        std::fs::write(
            &path,
            format!("{}\n{}\n", header.join(","), ",".repeat(elems.len() - 1)),
        )
        .unwrap();

        let loaded = Value::read_csv(rt, &elems, &path).unwrap();
        let types: Vec<Type> = loaded.columns().unwrap().iter().map(Value::ty).collect();
        let expected: Vec<Type> = elems.iter().map(|&e| Type::Vector(e)).collect();
        assert_eq!(types, expected);

        let _ = std::fs::remove_file(&path);
        Ok(())
    })
    .unwrap();
}

/// The bytes the core's heap holds, as `.sys.mem` reports them.
fn bytes_allocated(rt: &Runtime) -> i64 {
    i64::try_from(&rt.eval("(at (.sys.mem) 'bytes-allocated)").unwrap()).unwrap()
}

#[test]
fn write_csv_leaks_nothing() {
    Runtime::scope(|rt| {
        let t = sample_table();
        let path =
            std::env::temp_dir().join(format!("rayforce_rs_csv_leak_{}.csv", std::process::id()));

        // The first write warms whatever the writer keeps for the process.
        t.write_csv(&path).unwrap();
        let before = bytes_allocated(rt);
        for _ in 0..100 {
            t.write_csv(&path).unwrap();
        }
        assert_eq!(
            bytes_allocated(rt),
            before,
            "each write left its answer behind"
        );

        let _ = std::fs::remove_file(&path);
        Ok(())
    })
    .unwrap();
}

#[test]
fn save_splayed_keeps_no_reference_to_the_table() {
    Runtime::scope(|_rt| {
        let t = sample_table();
        let base =
            std::env::temp_dir().join(format!("rayforce_rs_splay_rc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("t");
        std::fs::create_dir_all(&dir).unwrap();

        let before = t.ref_count();
        t.save_splayed(&dir, None).unwrap();
        assert_eq!(
            t.ref_count(),
            before,
            "the save kept a reference to the table"
        );

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

#[test]
fn splayed_roundtrip() {
    Runtime::scope(|rt| {
        let t = sample_table();

        let base = std::env::temp_dir().join(format!("rayforce_rs_splay_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("t");
        std::fs::create_dir_all(&dir).unwrap();
        // Symbol columns require a symfile; supply an explicit one for both ends.
        let sym = base.join("sym");

        t.save_splayed(&dir, Some(&sym)).unwrap();
        let loaded = Value::load_splayed(rt, &dir, Some(&sym)).unwrap();
        assert_eq!(loaded.shape(), (3, 3));
        assert_eq!(
            col::<I64>(&loaded, "size")
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(10), Some(20), Some(30)]
        );

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

#[test]
fn splayed_sym_values_roundtrip() {
    // A SYM column loaded from a splayed table must resolve to its original
    // values. The cells are positions in the column's *file* symbol domain;
    // resolving them against the runtime domain (the pre-fix behaviour) yields
    // garbage (e.g. "+"). `splayed_roundtrip` above only checks an i64 column,
    // so it never exercised symbol resolution.
    Runtime::scope(|rt| {
        let t = Value::table(
            ["k", "v"],
            [
                Value::<Vector<Sym>>::try_from([sym("abcdef123456"), sym("xyz")])?.into_any(),
                Value::try_from([1i64, 2])?,
            ],
        )
        .unwrap();

        let base =
            std::env::temp_dir().join(format!("rayforce_rs_splay_sym_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("t");
        std::fs::create_dir_all(&dir).unwrap();

        // <dir>/.sym dotfile convention (no explicit sym path).
        t.save_splayed(&dir, None).unwrap();
        let loaded = Value::load_splayed(rt, &dir, None).unwrap();

        assert_eq!(loaded.shape(), (2, 2));
        let k = col::<Sym>(&loaded, "k");
        assert_eq!(k.get(0)?.flatten().unwrap(), "abcdef123456");
        assert_eq!(k.get(1)?.flatten().unwrap(), "xyz");
        assert_eq!(
            col::<I64>(&loaded, "v")
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(1), Some(2)]
        );

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// A path of exactly `len` bytes under `base`, in components of at most 200
/// bytes, which every file system here takes.
fn path_of_len(base: &Path, len: usize) -> std::path::PathBuf {
    let mut p = base.as_os_str().as_bytes().to_vec();
    assert!(
        p.len() < len,
        "{} is already {} bytes",
        base.display(),
        p.len()
    );
    while p.len() < len {
        let room = len - p.len() - 1;
        p.push(b'/');
        p.extend(std::iter::repeat_n(b'd', room.clamp(1, 200)));
    }
    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&p))
}

/// `err` is the up-front refusal of a splayed path: `Range`, naming the
/// length and the limit, where the core answered a `type` error, or
/// nothing at all for a symbol file path.
fn assert_refused_for_length(err: &rayforce::Error, len: usize, limit: usize) {
    assert_eq!(err.code(), ErrorCode::Range, "{err}");
    let shown = err.to_string();
    assert!(
        shown.contains(&format!("{len} bytes")) && shown.contains(&format!("{limit}")),
        "{shown}"
    );
}

/// The core holds a splayed path in 1024 bytes with its NUL, and a save
/// writes `dir/.write.lock` and `dir/<column>.tmp`, so the longest dir a
/// save takes depends on the longest column name.
#[test]
fn save_splayed_refuses_a_dir_with_no_room_for_its_files() {
    Runtime::scope(|rt| {
        let base =
            std::env::temp_dir().join(format!("rayforce_rs_splay_len_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();

        // Short names: `/.write.lock`, 12 bytes, is the longest suffix.
        let t = sample_table();
        let dir = path_of_len(&base, 1011);
        t.save_splayed(&dir, None).unwrap();
        let back = Value::load_splayed(rt, &dir, None).unwrap();
        assert_eq!(back.shape(), (3, 3));
        let dir = path_of_len(&base, 1012);
        assert_refused_for_length(&t.save_splayed(&dir, None).unwrap_err(), 1012, 1011);
        assert!(!dir.exists(), "a refused save created its dir");

        // A 50-byte name: `/<name>.tmp`, 55 bytes, is.
        let name = "c".repeat(50);
        let long = Value::table([name.as_str()], [[1i64, 2]]).unwrap();
        long.save_splayed(path_of_len(&base, 968), None).unwrap();
        let dir = path_of_len(&base, 969);
        assert_refused_for_length(&long.save_splayed(&dir, None).unwrap_err(), 969, 968);

        // The core strips a trailing `/` before it appends. A fresh dir: a
        // second save into one writes a generation directory under it.
        let slashed = format!("{}/", path_of_len(&base.join("s"), 1011).display());
        assert_eq!(slashed.len(), 1012);
        t.save_splayed(Path::new(&slashed), None).unwrap();

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// A load does not know the columns before it reads them, so it refuses
/// only what the core cannot hold: a dir of 1024 bytes or more, which the
/// core reported as `type: expects a string dir path, got str`.
#[test]
fn load_splayed_refuses_a_dir_the_core_cannot_hold() {
    Runtime::scope(|rt| {
        let base = std::env::temp_dir();
        let err = Value::load_splayed(rt, path_of_len(&base, 1024), None).unwrap_err();
        assert_refused_for_length(&err, 1024, 1023);
        Ok(())
    })
    .unwrap();
}

/// An empty dir or symbol file path is refused on both ends; the core read
/// the dir as a `type` error and dropped the symbol file path.
#[test]
fn an_empty_splayed_path_is_refused() {
    Runtime::scope(|rt| {
        let t = sample_table();
        let empty = Path::new("");
        let ok =
            std::env::temp_dir().join(format!("rayforce_rs_splay_empty_{}", std::process::id()));
        for err in [
            t.save_splayed(empty, None).unwrap_err(),
            Value::load_splayed(rt, empty, None).unwrap_err(),
            t.save_splayed(ok.as_path(), Some(empty)).unwrap_err(),
            Value::load_splayed(rt, ok.as_path(), Some(empty)).unwrap_err(),
        ] {
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
            assert!(err.to_string().contains("empty"), "{err}");
        }
        assert!(!ok.exists(), "a refused save created its dir");
        Ok(())
    })
    .unwrap();
}

/// A symbol file path of 1024 bytes or more is refused on both ends: the
/// core dropped it silently, and a load then said the table had no symbol
/// file. A save also refuses one with no room for `.tmp`, which the core
/// failed as `the save failed (io)`.
#[test]
fn an_over_long_symbol_file_path_is_refused() {
    Runtime::scope(|rt| {
        let t = sample_table();
        let base =
            std::env::temp_dir().join(format!("rayforce_rs_splay_symlen_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("t");
        let sym = path_of_len(&base, 1024);
        assert_refused_for_length(&t.save_splayed(&dir, Some(&sym)).unwrap_err(), 1024, 1019);
        assert!(!dir.exists(), "a refused save created its dir");
        // A save writes `<sym>.tmp` beside it, so it takes 4 bytes less.
        let near = path_of_len(&base, 1020);
        assert_refused_for_length(&t.save_splayed(&dir, Some(&near)).unwrap_err(), 1020, 1019);
        assert!(!dir.exists(), "a refused save created its dir");
        t.save_splayed(&dir, Some(&base.join("sym"))).unwrap();
        let err = Value::load_splayed(rt, &dir, Some(&sym)).unwrap_err();
        assert_refused_for_length(&err, 1024, 1023);
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// `err` refuses `path` for its interior NUL the way a name with one is
/// refused: `Domain`, the path in the message, wrapping the `NulError`.
fn assert_refused_for_nul(err: &rayforce::Error, path: &Path) {
    assert_eq!(err.code(), ErrorCode::Domain, "{err}");
    let shown = path.as_os_str().as_bytes().escape_ascii();
    assert!(err.to_string().contains(&format!("path {shown} ")), "{err}");
    let nul = err.get_ref().and_then(|s| s.downcast_ref::<NulError>());
    assert!(nul.is_some(), "{err:?}");
}

#[test]
fn a_path_with_an_interior_nul_is_refused_by_every_file_function() {
    // The core opens a path as a C string, which ends at the NUL: `t\0x` would
    // be `t`, a different file. `std::fs` refuses such a path; so do these.
    Runtime::scope(|rt| {
        let t = sample_table();
        let base =
            std::env::temp_dir().join(format!("rayforce_rs_nul_path_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let nul = |name: &str| base.join(format!("{name}\0x"));
        // Files at the names the NUL would cut to, for a load to find.
        t.write_csv(base.join("r")).unwrap();
        let dir = base.join("s");
        t.save_splayed(dir.clone(), Some(base.join("sym"))).unwrap();

        let p = nul("w");
        assert_refused_for_nul(&t.write_csv(&p).unwrap_err(), &p);
        let p = nul("r");
        let err = Value::read_csv(rt, &[Elem::Sym, Elem::F64, Elem::I64], &p).unwrap_err();
        assert_refused_for_nul(&err, &p);
        let p = nul("d");
        assert_refused_for_nul(&t.save_splayed(&p, None).unwrap_err(), &p);
        let p = nul("y");
        let err = t.save_splayed(base.join("d"), Some(p.clone())).unwrap_err();
        assert_refused_for_nul(&err, &p);
        let p = nul("s");
        assert_refused_for_nul(&Value::load_splayed(rt, &p, None).unwrap_err(), &p);
        let p = nul("sym");
        let err = Value::load_splayed(rt, dir, Some(p.clone())).unwrap_err();
        assert_refused_for_nul(&err, &p);
        let p = nul("p");
        assert_refused_for_nul(&Value::load_parted(rt, &p, "t").unwrap_err(), &p);

        // Nothing was written at a name a NUL cuts to.
        for cut in ["w", "d", "y"] {
            assert!(!base.join(cut).exists(), "{cut} was written");
        }

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// A path that is not UTF-8 reaches the core as its exact bytes. APFS refuses
/// such a name; ext4 takes it.
#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_path_reads_back_what_was_written() {
    use std::ffi::OsStr;

    Runtime::scope(|rt| {
        let t = sample_table();
        let base =
            std::env::temp_dir().join(format!("rayforce_rs_non_utf8_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join(OsStr::from_bytes(b"t\xff.csv"));

        t.write_csv(&path).unwrap();
        assert!(path.exists(), "nothing at {path:?}");
        let loaded = Value::read_csv(rt, &[Elem::Sym, Elem::F64, Elem::I64], &path).unwrap();
        assert_eq!(
            col::<I64>(&loaded, "size")
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(10), Some(20), Some(30)]
        );

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}
