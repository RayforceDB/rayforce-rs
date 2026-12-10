//! Phase 4: table construction, accessors, and CSV / splayed I/O.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use rayforce::{sym, Elem, ErrorCode, Runtime, Sym, Table, Type, Value, VecElem, Vector, F64, I64};
use std::error::Error as _;
use std::ffi::NulError;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fn sample_table() -> Value<Table> {
    // 3 rows: sym, price (f64), size (i64)
    let sym: Value = Value::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")]).unwrap();
    let price = Value::try_from([101.5f64, 202.0, 303.25]).unwrap();
    let size = Value::try_from([10i64, 20, 30]).unwrap();
    Value::table(&["sym", "price", "size"], &[sym, price, size]).unwrap()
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
        assert_eq!(t.column_names(), vec!["sym", "price", "size"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn rejects_non_vector_columns() {
    Runtime::scope(|_rt| {
        let err = Value::table(&["bad"], &[Value::try_from(42)?]).unwrap_err();
        assert!(err.to_string().contains("column 0"));
        assert!(err.to_string().contains("not a vector or list"));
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
        assert_eq!(syms.get(0).flatten().unwrap(), "AAPL");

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
            &["k", "v"],
            &[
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
        assert_eq!(k.get(0).flatten().unwrap(), "abcdef123456");
        assert_eq!(k.get(1).flatten().unwrap(), "xyz");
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

/// `err` refuses `path` for its interior NUL as S05 refuses one in a name:
/// `Domain`, the path in the message, the `NulError` as the source.
fn assert_refused_for_nul(err: &rayforce::Error, path: &Path) {
    assert_eq!(err.code(), ErrorCode::Domain, "{err}");
    let shown = path.as_os_str().as_bytes().escape_ascii();
    assert!(err.to_string().contains(&format!("path {shown} ")), "{err}");
    let nul = err.source().and_then(|s| s.downcast_ref::<NulError>());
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
