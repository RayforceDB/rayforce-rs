//! The storage formats of `rayforce::io`: CSV, splayed and parted tables.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use crate::common::{bytes_allocated, col, fresh_dir, sample_table};

use rayforce::expr;
use rayforce::io::{Csv, Parted, Splayed};
use rayforce::text::sym;
use rayforce::types::{Elem, Sym, Table, Type, Vector, F64, I64};
use rayforce::{table, ErrorCode, Runtime, Value};
use std::ffi::NulError;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// The CSV format with `sample_table`'s column types named.
fn typed() -> Csv {
    Csv::new().column_types(&[Elem::Sym, Elem::F64, Elem::I64])
}

/// The column types of `t`, in order.
fn types(t: &Value<Table>) -> Vec<Type> {
    t.columns().unwrap().iter().map(Value::ty).collect()
}

#[test]
fn csv_roundtrip() {
    Runtime::scope(|rt| {
        let t = sample_table();

        let base = fresh_dir("csv");
        let path = base.join("t.csv");

        Csv::new().save(&t, &path).unwrap();
        assert!(path.exists());

        let loaded = typed().load(rt, &path).unwrap();
        assert_eq!(loaded.ncols(), 3);
        assert_eq!(loaded.nrows(), 3);
        let price: Value<Vector<F64>> = loaded.column_at(1).unwrap().try_into().unwrap();
        assert_eq!(
            price.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(101.5), Some(202.0), Some(303.25)]
        );

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

#[test]
fn csv_column_types_take_every_element_type() {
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
        let base = fresh_dir("csv_elems");
        let path = base.join("t.csv");
        std::fs::write(
            &path,
            format!("{}\n{}\n", header.join(","), ",".repeat(elems.len() - 1)),
        )
        .unwrap();

        let loaded = Csv::new().column_types(&elems).load(rt, &path).unwrap();
        let types: Vec<Type> = loaded.columns().unwrap().iter().map(Value::ty).collect();
        let expected: Vec<Type> = elems.iter().map(|&e| Type::Vector(e)).collect();
        assert_eq!(types, expected);

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_csv_save_leaks_nothing() {
    Runtime::scope(|rt| {
        let t = sample_table();
        let base = fresh_dir("csv_leak");
        let path = base.join("t.csv");

        // The first write warms whatever the writer keeps for the process.
        Csv::new().save(&t, &path).unwrap();
        let before = bytes_allocated(rt);
        for _ in 0..100 {
            Csv::new().save(&t, &path).unwrap();
        }
        assert_eq!(
            bytes_allocated(rt),
            before,
            "each write left its answer behind"
        );

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_splayed_save_keeps_no_reference_to_the_table() {
    Runtime::scope(|_rt| {
        let t = sample_table();
        let base = fresh_dir("splay_rc");
        let dir = base.join("t");
        std::fs::create_dir_all(&dir).unwrap();

        let before = t.ref_count();
        Splayed::new().save(&t, &dir).unwrap();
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

        let base = fresh_dir("splay");
        let dir = base.join("t");
        std::fs::create_dir_all(&dir).unwrap();
        // Symbol columns require a symfile; supply an explicit one for both ends.
        let sym = base.join("sym");

        let splayed = Splayed::new().sym(&sym);
        splayed.save(&t, &dir).unwrap();
        let loaded = splayed.load(rt, &dir).unwrap();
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

/// A load reads a compressed column's headers alone: the table loads over a
/// damaged chunk directory, and a read of the whole column refuses it.
#[test]
fn damage_past_a_compressed_columns_headers_shows_at_the_read_not_the_load() {
    Runtime::scope(|rt| {
        let dir = fresh_dir("splay_damaged");
        rt.eval(&format!(
            "(.db.splayed.set {dir:?} (table [v] (list (* 7 (til 200000)))) {{compress: true}})"
        ))?;
        // The chunk directory follows the headers, and byte 96 is in it. A
        // new file, so no mapping of the old one changes under the core.
        let column = dir.join("v");
        let mut bytes = std::fs::read(&column).unwrap();
        bytes[96..128].fill(0xff);
        std::fs::remove_file(&column).unwrap();
        std::fs::write(&column, bytes).unwrap();

        let t = Splayed::new().load(rt, &dir)?;
        assert_eq!(t.shape(), (200_000, 1));
        assert_eq!(t.serialize().unwrap_err().code(), ErrorCode::Corrupt);
        let _ = std::fs::remove_dir_all(&dir);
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

        let base = fresh_dir("splay_sym");
        let dir = base.join("t");
        std::fs::create_dir_all(&dir).unwrap();

        // <dir>/.sym dotfile convention (no explicit sym path).
        Splayed::new().save(&t, &dir).unwrap();
        let loaded = Splayed::new().load(rt, &dir).unwrap();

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

/// `err` is the core's refusal of a path too long for it: `Domain`, naming
/// the length and, where a save measured it, the longest path that fits
/// (RayforceDB/rayforce#2588).
fn assert_too_long(err: &rayforce::Error, len: usize, fits: Option<usize>) {
    assert_eq!(err.code(), ErrorCode::Domain, "{err}");
    let shown = err.to_string();
    assert!(shown.contains(&format!("got {len} bytes")), "{shown}");
    if let Some(fits) = fits {
        assert!(shown.contains(&format!("at most {fits} ")), "{shown}");
    }
}

/// The core holds a splayed path in 1024 bytes with its NUL, and a save
/// writes `dir/.write.lock` and `dir/<column>.tmp`, so the longest dir a
/// save takes depends on the longest column name.
#[test]
fn a_splayed_save_refuses_a_dir_with_no_room_for_its_files() {
    Runtime::scope(|rt| {
        let base = fresh_dir("splay_len").canonicalize().unwrap();

        // Short names: `/.write.lock`, 12 bytes, is the longest suffix.
        let t = sample_table();
        let dir = path_of_len(&base, 1011);
        Splayed::new().save(&t, &dir).unwrap();
        let back = Splayed::new().load(rt, &dir).unwrap();
        assert_eq!(back.shape(), (3, 3));
        let dir = path_of_len(&base, 1012);
        assert_too_long(
            &Splayed::new().save(&t, &dir).unwrap_err(),
            1012,
            Some(1011),
        );
        assert!(!dir.exists(), "a refused save created its dir");

        // A 50-byte name: `/<name>.tmp`, 55 bytes, is.
        let name = "c".repeat(50);
        let long = Value::table([name.as_str()], [[1i64, 2]]).unwrap();
        Splayed::new().save(&long, path_of_len(&base, 968)).unwrap();
        let dir = path_of_len(&base, 969);
        assert_too_long(
            &Splayed::new().save(&long, &dir).unwrap_err(),
            969,
            Some(968),
        );

        // The core strips a trailing `/` before it appends. A fresh dir: a
        // second save into one writes a generation directory under it.
        let slashed = format!("{}/", path_of_len(&base.join("s"), 1011).display());
        assert_eq!(slashed.len(), 1012);
        Splayed::new().save(&t, &slashed).unwrap();

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// A load refuses a dir of 1024 bytes or more, which the core cannot hold.
#[test]
fn a_splayed_load_refuses_a_dir_the_core_cannot_hold() {
    Runtime::scope(|rt| {
        let base = std::env::temp_dir();
        let err = Splayed::new()
            .load(rt, path_of_len(&base, 1024))
            .unwrap_err();
        assert_too_long(&err, 1024, None);
        Ok(())
    })
    .unwrap();
}

/// An empty dir or symbol file path is refused with `Domain` on both ends,
/// and so is an empty parted root: the core refuses an empty dir or root,
/// and the crate an empty symbol file path, which the core reads as none
/// on a load.
#[test]
fn an_empty_splayed_path_is_refused() {
    Runtime::scope(|rt| {
        let t = sample_table();
        let empty = Path::new("");
        let base = fresh_dir("splay_empty");
        let ok = base.join("t");
        for err in [
            Splayed::new().save(&t, empty).unwrap_err(),
            Splayed::new().load(rt, empty).unwrap_err(),
            Splayed::new().sym(empty).save(&t, &ok).unwrap_err(),
            Splayed::new().sym(empty).load(rt, &ok).unwrap_err(),
            Parted::in_db(empty).load(rt, "t").unwrap_err(),
        ] {
            assert_eq!(err.code(), ErrorCode::Domain, "{err}");
            assert!(err.to_string().contains("empty"), "{err}");
        }
        assert!(!ok.exists(), "a refused save created its dir");
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// A symbol file path of 1024 bytes or more is refused on both ends, and a
/// save also refuses one with no room for the `.tmp` it writes beside it.
#[test]
fn an_over_long_symbol_file_path_is_refused() {
    Runtime::scope(|rt| {
        let t = sample_table();
        // Resolved: the core measures a path as the kernel walks it, a
        // symlink such as macOS's `/var` expanded.
        let base = fresh_dir("splay_symlen").canonicalize().unwrap();
        let dir = base.join("t");
        let sym = path_of_len(&base, 1024);
        assert_too_long(
            &Splayed::new().sym(&sym).save(&t, &dir).unwrap_err(),
            1024,
            None,
        );
        assert!(!dir.exists(), "a refused save created its dir");
        // A save writes `<sym>.tmp` beside it, so it takes 4 bytes less.
        let near = path_of_len(&base, 1020);
        assert_too_long(
            &Splayed::new().sym(&near).save(&t, &dir).unwrap_err(),
            1020,
            Some(1019),
        );
        assert!(!dir.exists(), "a refused save created its dir");
        Splayed::new().sym(base.join("sym")).save(&t, &dir).unwrap();
        let err = Splayed::new().sym(&sym).load(rt, &dir).unwrap_err();
        assert_too_long(&err, 1024, None);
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
        let base = fresh_dir("nul_path");
        let nul = |name: &str| base.join(format!("{name}\0x"));
        // Files at the names the NUL would cut to, for a load to find.
        Csv::new().save(&t, base.join("r")).unwrap();
        let dir = base.join("s");
        Splayed::new().sym(base.join("sym")).save(&t, &dir).unwrap();

        let p = nul("w");
        assert_refused_for_nul(&Csv::new().save(&t, &p).unwrap_err(), &p);
        let p = nul("r");
        let err = typed().load(rt, &p).unwrap_err();
        assert_refused_for_nul(&err, &p);
        let p = nul("d");
        assert_refused_for_nul(&Splayed::new().save(&t, &p).unwrap_err(), &p);
        let p = nul("y");
        let err = Splayed::new().sym(&p).save(&t, base.join("d")).unwrap_err();
        assert_refused_for_nul(&err, &p);
        let p = nul("s");
        assert_refused_for_nul(&Splayed::new().load(rt, &p).unwrap_err(), &p);
        let p = nul("sym");
        let err = Splayed::new().sym(&p).load(rt, &dir).unwrap_err();
        assert_refused_for_nul(&err, &p);
        let p = nul("p");
        assert_refused_for_nul(&Parted::in_db(&p).load(rt, "t").unwrap_err(), &p);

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
        let base = fresh_dir("non_utf8");
        let path = base.join(OsStr::from_bytes(b"t\xff.csv"));

        Csv::new().save(&t, &path).unwrap();
        assert!(path.exists(), "nothing at {path:?}");
        let loaded = typed().load(rt, &path).unwrap();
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

/// Without `column_types`, the core detects each column's type, and text
/// reads back as symbols; naming the types keeps a string column.
#[test]
fn a_csv_load_detects_the_types_unless_they_are_named() {
    Runtime::scope(|rt| {
        let base = fresh_dir("csv_detect");
        let path = base.join("t.csv");
        std::fs::write(&path, "name,px,n\nAAPL,1.5,10\nMSFT,2.5,20\n").unwrap();
        let detected = Csv::new().load(rt, &path)?;
        assert_eq!(
            types(&detected),
            [Elem::Sym, Elem::F64, Elem::I64].map(Type::Vector)
        );
        let named = Csv::new()
            .column_types(&[Elem::Str, Elem::F64, Elem::I64])
            .load(rt, &path)?;
        assert_eq!(types(&named)[0], Type::Vector(Elem::Str));
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// A save writes a whole number of an `F64` column as `150.0`, so a load
/// that detects the types reads the column back as `F64`.
#[test]
fn a_csv_save_keeps_a_whole_number_f64_column_an_f64() {
    Runtime::scope(|rt| {
        let base = fresh_dir("csv_whole_f64");
        let path = base.join("t.csv");
        let t: Value<Table> = rt
            .eval("(table [px n] (list [150.0 -2.0] [1 2]))")?
            .try_into()?;
        Csv::new().save(&t, &path)?;
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "px,n\n150.0,1\n-2.0,2\n"
        );
        let back = Csv::new().load(rt, &path)?;
        assert_eq!(types(&back), [Elem::F64, Elem::I64].map(Type::Vector));
        assert_eq!(back.to_string(), t.to_string());
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// An empty `column_types` reaches the core as given, which refuses it.
#[test]
fn an_empty_list_of_csv_column_types_is_the_cores_length_error() {
    Runtime::scope(|rt| {
        let base = fresh_dir("csv_empty_types");
        let path = base.join("t.csv");
        std::fs::write(&path, "a\n1\n").unwrap();
        let err = Csv::new().column_types(&[]).load(rt, &path).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Length, "{err}");
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// One `Csv` serves both directions; a save writes every column, whatever
/// `column_types` names.
#[test]
fn csv_column_types_are_ignored_on_save() {
    Runtime::scope(|rt| {
        let base = fresh_dir("csv_save_types");
        let path = base.join("t.csv");
        let csv = Csv::new().column_types(&[Elem::Sym, Elem::F64, Elem::I64]);
        csv.save(&sample_table(), &path)?;
        let back = csv.load(rt, &path)?;
        assert_eq!(back.to_string(), sample_table().to_string());
        let one = Csv::new().column_types(&[Elem::I64]);
        one.save(&sample_table(), &path)?;
        assert_eq!(Csv::new().load(rt, &path)?.ncols(), 3);
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    })
    .unwrap();
}

/// `in_db` keeps each table at `<root>/<name>` and their symbols in one
/// file, `<root>/.sym`, which every table under the root shares.
#[test]
fn splayed_in_db_keeps_tables_under_the_root_with_one_symbol_file() {
    Runtime::scope(|rt| {
        let root = fresh_dir("in_db");
        let db = Splayed::in_db(&root);
        let quotes = table! { "sym" => [sym("IBM"), sym("ORCL")], "bid" => [1.5, 2.5] }?;
        db.save(&sample_table(), "trades")?;
        db.save(&quotes, "quotes")?;
        assert!(root.join(".sym").exists());
        assert!(!root.join("trades/.sym").exists());
        assert!(!root.join("quotes/.sym").exists());
        let trades = db.load(rt, "trades")?;
        assert_eq!(trades.to_string(), sample_table().to_string());
        let k = col::<Sym>(&db.load(rt, "quotes")?, "sym");
        assert_eq!(k.get(1)?.flatten().unwrap(), "ORCL");
        // A name of several components is a table further down.
        db.save(&quotes, "2024.01.15/quotes")?;
        assert_eq!(db.load(rt, "2024.01.15/quotes")?.nrows(), 2);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// Under `in_db` a name stays under the root: empty, absolute or climbing
/// out with `..` is refused with `Domain` on both ends, before anything is
/// written.
#[test]
fn splayed_in_db_refuses_a_name_outside_the_root() {
    Runtime::scope(|rt| {
        let root = fresh_dir("in_db_names");
        let db = Splayed::in_db(root.join("db"));
        let outside = root.join("outside");
        let absolute = outside.to_str().unwrap().to_owned();
        for name in ["", ".", absolute.as_str(), "../outside", "a/../../outside"] {
            let err = db.save(&sample_table(), name).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "save {name:?}: {err}");
            let err = db.load(rt, name).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "load {name:?}: {err}");
        }
        assert!(!outside.exists(), "a refused save wrote outside the root");
        assert!(
            !root.join("db").exists(),
            "a refused save wrote under the root"
        );
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// A table saved with `Splayed::new()` has its own `<dir>/.sym`, which
/// `in_db`'s `<root>/.sym`, written by another table, would decode wrongly:
/// the load is refused and names `Splayed::new()`. Naming the symbol file
/// loads it.
#[test]
fn splayed_in_db_refuses_a_table_saved_with_its_own_symbol_file() {
    Runtime::scope(|rt| {
        let root = fresh_dir("in_db_own_sym");
        let other = table! { "sym" => [sym("x"), sym("y"), sym("z"), sym("w")] }?;
        Splayed::in_db(&root).save(&other, "other")?;
        assert!(root.join(".sym").exists());
        Splayed::new().save(&sample_table(), root.join("trades"))?;
        assert!(root.join("trades/.sym").exists());
        let err = Splayed::in_db(&root).load(rt, "trades").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert!(err.to_string().contains("Splayed::new()"), "{err}");
        let back = Splayed::in_db(&root)
            .sym(root.join("trades/.sym"))
            .load(rt, "trades")?;
        assert_eq!(back.to_string(), sample_table().to_string());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// A save through `in_db` into a table that has its own `.sym` is refused
/// too: it would encode against `<root>/.sym` and leave the own file, which
/// a later load could take for the table's.
#[test]
fn splayed_in_db_refuses_a_save_over_a_table_with_its_own_symbol_file() {
    Runtime::scope(|rt| {
        let root = fresh_dir("in_db_resave");
        Splayed::new().save(&sample_table(), root.join("trades"))?;
        let other = table! { "sym" => [sym("x"), sym("y")] }?;
        let err = Splayed::in_db(&root).save(&other, "trades").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert!(
            !root.join(".sym").exists(),
            "a refused save wrote the root's .sym"
        );
        let back = Splayed::new().load(rt, root.join("trades"))?;
        assert_eq!(back.to_string(), sample_table().to_string());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// A partition saved under its own root keeps its own `.sym`. Below the
/// database root it would be decoded with `<db>/.sym`: a load through
/// `in_db(db)` of a name under it is refused, and so is a parted load.
#[test]
fn a_symbol_file_inside_a_partition_is_refused_under_the_database_root() {
    Runtime::scope(|rt| {
        let db = fresh_dir("partition_own_sym");
        let other = table! { "sym" => [sym("x"), sym("y"), sym("z")], "v" => [1_i64, 2, 3] }?;
        Splayed::in_db(&db).save(&other, "2024.01.16/trades")?;
        let own = table! { "sym" => [sym("AAPL"), sym("MSFT")], "v" => [10_i64, 20] }?;
        Splayed::in_db(db.join("2024.01.15")).save(&own, "trades")?;
        assert!(db.join("2024.01.15/.sym").exists());
        let err = Splayed::in_db(&db)
            .load(rt, "2024.01.15/trades")
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "splayed: {err}");
        let err = Parted::in_db(&db).load(rt, "trades").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "parted: {err}");
        let back = Splayed::in_db(db.join("2024.01.15")).load(rt, "trades")?;
        assert_eq!(back.to_string(), own.to_string());
        let _ = std::fs::remove_dir_all(&db);
        Ok(())
    })
    .unwrap();
}

/// With both `<partition>/.sym` and `<partition>/<name>/.sym` there, the
/// parted refusal names the deeper, the file the splayed refusal names for
/// the same table.
#[test]
fn a_partition_refusal_names_the_deeper_of_two_symbol_files() {
    Runtime::scope(|rt| {
        let db = fresh_dir("partition_both_sym");
        let own = table! { "sym" => [sym("AAPL"), sym("MSFT")], "v" => [10_i64, 20] }?;
        Splayed::in_db(db.join("2024.01.15")).save(&own, "trades")?;
        assert!(db.join("2024.01.15/.sym").exists());
        std::fs::write(db.join("2024.01.15/trades/.sym"), b"").unwrap();
        let deeper = db.join("2024.01.15/trades/.sym").display().to_string();
        let err = Parted::in_db(&db).load(rt, "trades").unwrap_err();
        assert!(err.to_string().contains(&deeper), "parted: {err}");
        let err = Splayed::in_db(&db)
            .load(rt, "2024.01.15/trades")
            .unwrap_err();
        assert!(err.to_string().contains(&deeper), "splayed: {err}");
        let _ = std::fs::remove_dir_all(&db);
        Ok(())
    })
    .unwrap();
}

/// A parted name that is not a plain name goes to the core, which refuses
/// it: `<partition>/../.sym` is the root's own `.sym`, not a partition's.
#[test]
fn a_parted_name_that_is_not_plain_is_the_cores_error() {
    Runtime::scope(|rt| {
        let db = fresh_dir("parted_plain_name");
        Splayed::in_db(&db).save(&sample_table(), "2024.01.15/trades")?;
        assert!(db.join(".sym").exists());
        let err = Parted::in_db(&db).load(rt, "..").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(err.to_string().contains("plain name"), "{err}");
        let _ = std::fs::remove_dir_all(&db);
        Ok(())
    })
    .unwrap();
}

/// A parted name holding a NUL is refused as a path holding one is: the core
/// stops at the NUL, so `trades\0junk` loaded `trades`.
#[test]
fn a_parted_name_with_an_interior_nul_is_refused() {
    Runtime::scope(|rt| {
        let db = fresh_dir("parted_nul_name");
        Splayed::in_db(&db).save(&sample_table(), "2024.01.15/trades")?;
        assert_eq!(Parted::in_db(&db).load(rt, "trades")?.nrows(), 3);
        for name in ["trades\0junk", "trades\0/x"] {
            let err = Parted::in_db(&db).load(rt, name).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{name:?}: {err}");
            let nul = err.get_ref().and_then(|s| s.downcast_ref::<NulError>());
            assert!(nul.is_some(), "{err:?}");
        }
        let _ = std::fs::remove_dir_all(&db);
        Ok(())
    })
    .unwrap();
}

/// A name with a component that starts with `.` is refused under `in_db`:
/// the root's `.sym` and the core's other files have such names, and the
/// core's parted loader refuses them too.
#[test]
fn splayed_in_db_refuses_a_name_with_a_dot_led_component() {
    Runtime::scope(|rt| {
        let root = fresh_dir("in_db_dot");
        let db = Splayed::in_db(&root);
        let other = table! { "sym" => [sym("x"), sym("y")] }?;
        db.save(&other, "other")?;
        let plain = table! { "v" => [1_i64, 2] }?;
        for name in [".sym", ".sym.lk", "other/.sym", ".hidden/t"] {
            let err = db.save(&plain, name).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "save {name:?}: {err}");
            let err = db.load(rt, name).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "load {name:?}: {err}");
        }
        assert_eq!(db.load(rt, "other")?.to_string(), other.to_string());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// An empty `in_db` root is refused with `Domain`, as the core refuses an
/// empty `Parted` root; the save wrote the table and `.sym` into the working
/// directory.
#[test]
fn an_empty_in_db_root_is_refused() {
    Runtime::scope(|rt| {
        let name = format!("rayforce_rs_empty_root_{}", std::process::id());
        // The load first: on a build that takes the empty root, it fails
        // here, before the save can write into the working directory.
        let err = Splayed::in_db("").load(rt, &name).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "load: {err}");
        let plain = table! { "v" => [1_i64, 2] }?;
        let err = Splayed::in_db("").save(&plain, &name).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "save: {err}");
        assert!(!Path::new(&name).exists(), "a refused save wrote {name}");
        Ok(())
    })
    .unwrap();
}

/// A symbol file named with `sym` wins over `in_db`'s `<root>/.sym`, on
/// save and on load.
#[test]
fn a_named_symbol_file_wins_over_the_roots() {
    Runtime::scope(|rt| {
        let root = fresh_dir("in_db_sym");
        let db = Splayed::in_db(root.join("db")).sym(root.join("syms"));
        db.save(&sample_table(), "trades")?;
        assert!(root.join("syms").exists());
        assert!(!root.join("db/.sym").exists());
        assert_eq!(
            db.load(rt, "trades")?.to_string(),
            sample_table().to_string()
        );
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// Each partition under the root holds a splayed copy of the table, on the
/// root's symbol file; `Parted` loads them as one table.
#[test]
fn parted_loads_every_partition_as_one_table() {
    Runtime::scope(|rt| {
        let root = fresh_dir("parted");
        let db = Splayed::in_db(&root);
        db.save(&sample_table(), "2024.01.15/trades")?;
        db.save(&sample_table(), "2024.01.16/trades")?;
        let all = Parted::in_db(&root).load(rt, "trades")?;
        assert_eq!(all.nrows(), 6);
        // The core adds the partition's key as the first column.
        assert_eq!(all.column_names()?, ["date", "sym", "price", "size"]);
        let msft = all
            .select()
            .agg("n", expr::sum(expr::col("size")))
            .filter(expr::col("sym").eq(sym("MSFT")))
            .execute()?;
        assert_eq!(msft.column("n")?.to_string(), "[40]");
        let missing = Parted::in_db(root.join("none"))
            .load(rt, "trades")
            .unwrap_err();
        assert_eq!(missing.code(), ErrorCode::Io, "{missing}");
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    })
    .unwrap();
}

/// A parted root of 1024 bytes or more is the core's `Domain`, as a
/// splayed dir is. One with no room for the `/.sym` the core joins to it is
/// its `Io`, naming the symbol file path.
#[test]
fn a_parted_root_the_core_cannot_hold_is_refused() {
    Runtime::scope(|rt| {
        let tmp = std::env::temp_dir();
        let err = Parted::in_db(path_of_len(&tmp, 1024))
            .load(rt, "trades")
            .unwrap_err();
        assert_too_long(&err, 1024, None);
        let err = Parted::in_db(path_of_len(&tmp, 1019))
            .load(rt, "trades")
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(
            err.to_string().contains("symfile path is too long"),
            "{err}"
        );
        Ok(())
    })
    .unwrap();
}
