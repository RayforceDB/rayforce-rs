//! Tables (`RAY_TABLE`): `Value<Table>`, a schema (column-name symbols)
//! paired with a list of equal-length column vectors, with its construction,
//! accessors, and on-disk / CSV I/O. Queries are in `query.rs`.

use crate::error::{check, owned, Error, ErrorCode, Result};
use crate::raw;
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::text::{sym, Text, TextBuf};
use crate::types::Sym;
use crate::types::{Elem, Type};
use crate::types::{Table, Vector};
use crate::value::Value;
use rayforce_sys as sys;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

impl Value<Table> {
    // ---- construction ----

    /// Build a table from column names and their columns, each a vector or a
    /// list, all of one length. Names are any text, interned as symbols.
    ///
    /// `names` and `columns` are arrays of one length, which the compiler
    /// checks. Each column follows [the argument rule](Value#the-argument-rule),
    /// so an array of columns of one type goes in as it is, a native
    /// `Vec<f64>` or `Vec<i64>` included. Columns of mixed types go in as
    /// `[Value; N]`, or through [`table!`](crate::table), which writes each
    /// name beside its column; `[x.into(), y.into()]` does not infer. Names
    /// and columns counted at run time go through
    /// [`table_from`](Self::table_from), as zero columns do:
    /// `Value::table([], [])` cannot infer its types.
    ///
    /// The table holds its own reference to each column; the caller's
    /// `Value`s remain valid.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::{Sym, Vector};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let t = Value::table(["bid", "ask"], [vec![101.5, 202.0], vec![101.6, 202.1]])?;
    ///     assert_eq!(t.shape(), (2, 2));
    ///     let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
    ///     let pxs = Value::try_from([101.5, 202.0])?;
    ///     let t = Value::table(["sym", "px"], [syms.into_any(), pxs])?;
    ///     assert_eq!(t.column_names()?, ["sym", "px"]);
    ///     assert!(Value::table(["a"], [1_i64]).is_err());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// Two names and three columns do not compile:
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|_rt| {
    /// let t = rayforce::Value::table(["a", "b"], [vec![1_i64], vec![2], vec![3]])?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// # rayforce::Runtime::scope(|_rt| {
    /// let t = rayforce::Value::table(["a", "b", "c"], [vec![1_i64], vec![2], vec![3]])?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The error converting a column, such as [`ErrorCode::Range`] for a NaN
    /// in a `Vec<f64>`; [`ErrorCode::Type`] for a column that is neither a
    /// vector nor a list; [`ErrorCode::Domain`] for an empty name or one used
    /// twice, or a column whose length differs from the first's, as the
    /// core's own `table` answers; the core's error, such as
    /// [`ErrorCode::Oom`], when it cannot build the table.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the names by value are written as a bare array, beside the columns"
    )]
    pub fn table<S, C, const N: usize>(names: [S; N], columns: [C; N]) -> Result<Self>
    where
        S: AsRef<str>,
        C: TryInto<Value, Error: Into<Error>>,
    {
        assert_on_runtime_thread("Value::table");
        let columns = columns
            .into_iter()
            .map(|c| c.try_into().map_err(Into::into))
            .collect::<Result<Vec<Value>>>()?;
        Self::from_columns(&names, &columns)
    }

    /// Build a table from names and columns whose count is known at run
    /// time: slices or `Vec`s, with zero columns allowed. The count of names
    /// and of columns is checked when this runs; [`table`](Self::table)
    /// checks it at compile time.
    ///
    /// Names are any text, interned as symbols. A table's
    /// [`column_names`](Self::column_names) are [`TextBuf`]s, which give a
    /// `&str` through [`as_str`](crate::text::Text::as_str).
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     let names: Vec<String> = t
    ///         .column_names()?
    ///         .iter()
    ///         .map(|n| n.as_str().map(str::to_owned))
    ///         .collect::<Result<_, _>>()?;
    ///     let copy = Value::table_from(&names, t.columns()?)?;
    ///     assert_eq!(copy.shape(), (2, 2));
    ///     let none = Value::table_from::<&str>(&[], [])?;
    ///     assert_eq!(none.shape(), (0, 0));
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Domain`] when the counts of names and columns differ, and
    /// as [`table`](Self::table) answers.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn table_from<S: AsRef<str>>(names: &[S], columns: impl AsRef<[Value]>) -> Result<Self> {
        assert_on_runtime_thread("Value::table_from");
        Self::from_columns(names, columns.as_ref())
    }

    /// The table of `names` and `columns`, checked; on the runtime's thread.
    fn from_columns<S: AsRef<str>>(names: &[S], columns: &[Value]) -> Result<Self> {
        if names.len() != columns.len() {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!("table: {} names but {} columns", names.len(), columns.len()),
            ));
        }
        // The core keeps an empty or repeated name: a read finds the first
        // column of a name, `update` writes every one, and the empty name
        // has no literal to read it by (RayforceDB/rayforce#2607). Drop this
        // check at the core bump that refuses them (#89).
        let mut seen = std::collections::HashSet::with_capacity(names.len());
        for name in names.iter().map(AsRef::as_ref) {
            let refused = if name.is_empty() {
                "a column name is empty".to_owned()
            } else if !seen.insert(name) {
                format!("the column name {name:?} is used twice")
            } else {
                continue;
            };
            return Err(Error::msg(ErrorCode::Domain, format!("table: {refused}")));
        }
        for (i, c) in columns.iter().enumerate() {
            if !c.is_vec_or_list() {
                return Err(Error::msg(
                    ErrorCode::Type,
                    format!(
                        "table: column {i} is not a vector or list (type {})",
                        c.ty()
                    ),
                ));
            }
        }
        // All columns must share a row count.
        if let Some(first) = columns.first() {
            let nrows = first.count();
            if let Some((i, c)) = columns.iter().enumerate().find(|(_, c)| c.count() != nrows) {
                return Err(Error::msg(
                    ErrorCode::Domain,
                    format!("table: column {i} has {} rows, expected {nrows}", c.count()),
                ));
            }
        }
        // SAFETY: on the runtime's thread (asserted above); answers an owned,
        // empty table or an owned error.
        let tbl = unsafe { sys::ray_table_new(raw::to_i64(names.len())) };
        // SAFETY: `ray_table_new`'s answer, owned and not yet used: what
        // `check` takes.
        let mut tbl = unsafe { check(tbl) }?;
        for (name, col) in names.iter().zip(columns.iter()) {
            let id = match crate::text::intern(name.as_ref()) {
                Ok(id) => id,
                Err(e) => {
                    // SAFETY: `tbl` is the owned, unfinished table, used no
                    // more.
                    unsafe { sys::ray_release(tbl) };
                    return Err(e);
                }
            };
            // SAFETY: `tbl` is owned here and the call consumes it on every
            // path; `col` is live, and the table retains its own reference.
            let res = unsafe { sys::ray_table_add_col(tbl, id, col.as_ptr()) };
            // SAFETY: `res` is an owned table or an owned error, never NULL.
            if unsafe { raw::is_err(res) } {
                // add_col released `tbl` on its error path; the error owns
                // nothing of ours.
                // SAFETY: `res` is an owned error, which `from_obj` frees.
                return Err(unsafe { Error::from_obj(res) });
            }
            tbl = res;
        }
        // SAFETY: `tbl` is an owned, non-error table; its reference passes
        // to the `Value`.
        Ok(unsafe { Self::from_owned(tbl) })
    }

    // ---- accessors ----

    /// Number of columns.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4 5 6]))")?.try_into()?;
    ///     assert_eq!(t.ncols(), 2);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn ncols(&self) -> usize {
        // SAFETY: `self` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_ncols(self.as_ptr()) })
    }

    /// Number of rows.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4 5 6]))")?.try_into()?;
    ///     assert_eq!(t.nrows(), 3);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn nrows(&self) -> usize {
        // SAFETY: `self` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_nrows(self.as_ptr()) })
    }

    /// `(rows, cols)`.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4 5 6]))")?.try_into()?;
    ///     assert_eq!(t.shape(), (3, 2));
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn shape(&self) -> (usize, usize) {
        (self.nrows(), self.ncols())
    }

    /// Row count, as [`nrows`](Self::nrows).
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a] (list [1 2 3]))")?.try_into()?;
    ///     assert_eq!(t.len(), 3);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.nrows()
    }

    /// True if the table has no rows, though it may have columns.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a] (list []))")?.try_into()?;
    ///     assert!(t.is_empty());
    ///     assert_eq!(t.ncols(), 1);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Column names in order, each a [`TextBuf`] of its exact bytes copied
    /// out of the runtime's symbol table: a name that is not UTF-8 is read,
    /// not rewritten, and the empty name is empty text. A `TextBuf` compares
    /// with `&str`.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
    ///     assert_eq!(t.column_names()?, ["a", "b"]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Oom`] when the core cannot make the text of a name it
    /// loaded.
    pub fn column_names(&self) -> Result<Vec<TextBuf>> {
        (0..self.ncols())
            .map(|i| {
                // SAFETY: `self` is live, and the core borrows it; an index
                // past the columns answers -1, not a read.
                let id = unsafe { sys::ray_table_col_name(self.as_ptr(), raw::to_i64(i)) };
                // SAFETY: on the runtime's thread, where `self` lives; the
                // text is copied before this closure returns, so the borrow
                // ends before the runtime.
                unsafe { Text::of_sym(id) }.map(TextBuf::from)
            })
            .collect()
    }

    /// The column named `name`, a new handle to it of unknown kind:
    /// `Ok(None)` when the table has no such column. With a name used twice,
    /// the first such column.
    ///
    /// A name the engine has never seen is not interned by the lookup, so a
    /// typo leaves the symbol table as it was.
    ///
    /// ```
    /// use rayforce::types::{Table, Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     let b: Value<Vector<I64>> = t.column("b")?.expect("a column b").try_into()?;
    ///     assert_eq!(b.to_string(), "[3 4]");
    ///     assert!(t.column("typo")?.is_none());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The core's error when it fails to produce the column: an encoded
    /// column that fails to decode, [`ErrorCode::Oom`], a cancel.
    pub fn column(&self, name: &str) -> Result<Option<Value>> {
        // SAFETY: the core reads the `name.len()` bytes at `name` during the
        // call, and interns nothing.
        let id = unsafe { sys::ray_sym_find(name.as_ptr().cast(), name.len()) };
        if id < 0 {
            return Ok(None);
        }
        // SAFETY: `self` is a live table, which the core borrows.
        let col = unsafe { sys::ray_table_col(self.as_ptr(), id) };
        // SAFETY: `col` is the column `self` holds, NULL, or an owned error.
        unsafe { column_answer(col) }
    }

    /// The column at position `idx`, a new handle to it of unknown kind.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     assert_eq!(t.column_at(0)?.to_string(), "[1 2]");
    ///     assert_eq!(t.column_at(2).unwrap_err().code(), ErrorCode::Range);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the last column, and the core's error when
    /// it fails to produce the column.
    pub fn column_at(&self, idx: usize) -> Result<Value> {
        let n = self.ncols();
        if idx >= n {
            return Err(Error::msg(
                ErrorCode::Range,
                format!("column index {idx} out of range ({n} columns)"),
            ));
        }
        // SAFETY: `self` is a live table, which the core borrows; `idx` is
        // below its column count.
        let col = unsafe { sys::ray_table_col_idx(self.as_ptr(), raw::to_i64(idx)) };
        // SAFETY: `col` is the column `self` holds, NULL, or an owned error.
        unsafe { column_answer(col) }?
            .ok_or_else(|| Error::msg(ErrorCode::Other, format!("column at {idx} is unavailable")))
    }

    /// Every column in order, each a new handle of unknown kind.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     let shown: Vec<String> = t.columns()?.iter().map(|c| c.to_string()).collect();
    ///     assert_eq!(shown, ["[1 2]", "[3 4]"]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The first error [`column_at`](Self::column_at) answers.
    pub fn columns(&self) -> Result<Vec<Value>> {
        (0..self.ncols()).map(|i| self.column_at(i)).collect()
    }

    // ---- CSV / on-disk I/O ----

    /// Read a CSV file, parsing its columns, in order, as `column_types`:
    /// `&[Elem::Sym, Elem::F64, Elem::I64]`. The first line holds the column
    /// names, as [`write_csv`](Self::write_csv) writes them.
    ///
    /// ```
    /// use rayforce::types::{Elem, Table};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let path = std::env::temp_dir().join(format!("rayforce-doc-{}.csv", std::process::id()));
    ///     let t: Value<Table> = rt.eval("(table [k v] (list ['a 'b] [1.5 2.5]))")?.try_into()?;
    ///     t.write_csv(&path)?;
    ///     let back = Value::read_csv(rt, &[Elem::Sym, Elem::F64], &path)?;
    ///     assert_eq!(back.to_string(), t.to_string());
    ///     # std::fs::remove_file(&path).ok();
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when the file cannot be read;
    /// [`ErrorCode::Domain`] for a path holding a NUL; the core's error for
    /// a file it cannot parse as `column_types`;
    /// [`ErrorCode::Oom`] when the core cannot allocate the string that
    /// carries the path.
    pub fn read_csv(_rt: &Runtime, column_types: &[Elem], path: impl AsRef<Path>) -> Result<Self> {
        assert_on_runtime_thread("Value::read_csv");
        // The core's reader knows each vector type by the name it prints.
        let names: Vec<&str> = column_types
            .iter()
            .map(|&e| Type::Vector(e).name())
            .collect();
        let schema = Value::<Vector<Sym>>::names(&names)?;
        let path_v = path_atom(path.as_ref())?;
        let mut args = [schema.as_ptr(), path_v.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_read_csv_fn`,
        // src/ops/builtins.c); both are live until the call returns.
        let r = unsafe { sys::unstable::ray_read_csv_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// Write this table to a CSV file: a header line of the column names,
    /// then a line per row. An existing file is replaced.
    /// [`read_csv`](Self::read_csv) reads it back.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let path = std::env::temp_dir().join(format!("rayforce-doc-w-{}.csv", std::process::id()));
    ///     let t: Value<Table> = rt.eval("(table [a] (list [1 2]))")?.try_into()?;
    ///     t.write_csv(&path)?;
    ///     assert!(std::fs::read_to_string(&path).unwrap().starts_with("a\n"));
    ///     # std::fs::remove_file(&path).ok();
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when the file cannot be written, its directory
    /// missing included; [`ErrorCode::Domain`] for a path holding a NUL;
    /// [`ErrorCode::Oom`] when the core cannot allocate the string that
    /// carries the path.
    pub fn write_csv(&self, path: impl AsRef<Path>) -> Result<()> {
        let path_v = path_atom(path.as_ref())?;
        let mut args = [self.as_ptr(), path_v.as_ptr()];
        // SAFETY: on the runtime's thread (building the path atom asserted it). The
        // builtin only reads its `n` arguments and keeps none
        // (`ray_write_csv_fn`, src/ops/builtins.c); both are live until the
        // call returns.
        let r = unsafe { sys::unstable::ray_write_csv_fn(args.as_mut_ptr(), 2) };
        // The builtin answers a fresh `0` atom on success; release it.
        // SAFETY: that atom, or an owned error, not yet used, on this thread:
        // what `owned` takes.
        drop(unsafe { owned(r) }?);
        Ok(())
    }

    /// Save as a splayed table under `dir`, one file per column.
    /// [`load_splayed`](Self::load_splayed) reads it back.
    ///
    /// A symbol column is written as positions in a symbol file: at
    /// `sym_path`, or with `None` at `dir/.sym`, or the parted root's `.sym`
    /// when `dir` is a partition. Load with the same `sym_path`. It has the
    /// type of `dir`, so a bare `None` needs no annotation.
    ///
    /// The core holds a path in 1024 bytes with its NUL, so a path takes
    /// at most 1023 bytes less what the save writes after it. For `dir` that
    /// is `/.write.lock`, 12 bytes, or `/<column>.tmp` for the longest column
    /// name if that is longer, so 1011 bytes for names of up to 7 bytes; a
    /// trailing `/` is not counted, as the core drops it. For `sym_path` it
    /// is `.tmp`, so 1019 bytes. Both are counted as given, but the core
    /// writes the symbol file at its real path, which a relative path or a
    /// symlink (`/var` is one on macOS) makes longer: when that does not fit,
    /// the core fails the save with its own [`ErrorCode::Io`]. Overwriting a saved
    /// table writes into a new generation directory under `dir`,
    /// `.generations/g-<time>-<pid>-<n>`, about 40 bytes more, which the
    /// core refuses with its own [`ErrorCode::Range`] when it does not fit.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let dir = std::env::temp_dir().join(format!("rayforce-doc-splay-{}", std::process::id()));
    ///     let t: Value<Table> = rt.eval("(table [k v] (list ['a 'b] [1 2]))")?.try_into()?;
    ///     t.save_splayed(&dir, None)?;
    ///     let back = Value::load_splayed(rt, &dir, None)?;
    ///     assert_eq!(back.to_string(), t.to_string());
    ///     # drop(back);
    ///     # std::fs::remove_dir_all(&dir).ok();
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when a file cannot be written;
    /// [`ErrorCode::Range`], before anything is written, for an empty path
    /// or one past the lengths above; [`ErrorCode::Domain`] for a path
    /// holding a NUL; [`ErrorCode::Oom`] when the core cannot allocate the
    /// string that carries a path or make the text of a column name; the
    /// core's error for a path it refuses.
    pub fn save_splayed<P: AsRef<Path>>(&self, dir: P, sym_path: Option<P>) -> Result<()> {
        // What the save writes after `dir`: `/.write.lock`, and each column
        // as `/<name>.tmp` before it is renamed (src/store/splay.c, col.c).
        let longest = self
            .column_names()?
            .iter()
            .map(|name| name.as_bytes().len())
            .max()
            .unwrap_or(0);
        let room = "/".len() + ".write.lock".len().max(longest + ".tmp".len());
        check_splay_path("Value::save_splayed", "dir", dir.as_ref(), room)?;
        if let Some(p) = &sym_path {
            check_splay_path(
                "Value::save_splayed",
                "symbol file",
                p.as_ref(),
                ".tmp".len(),
            )?;
        }
        let dir_v = path_atom(dir.as_ref())?;
        let sym_v = sym_path.map(|p| path_atom(p.as_ref())).transpose()?;
        let r = if let Some(s) = &sym_v {
            let mut args = [dir_v.as_ptr(), self.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (building the path atom asserted it). The
            // builtin only reads its `n` arguments, and keeps the table only by
            // a reference it takes (`ray_set_splayed_fn`, src/ops/system.c);
            // all are live until it returns.
            unsafe { sys::unstable::ray_set_splayed_fn(args.as_mut_ptr(), 3) }
        } else {
            let mut args = [dir_v.as_ptr(), self.as_ptr()];
            // SAFETY: on the runtime's thread; the builtin only reads its two
            // arguments and keeps the table only by a reference it takes.
            unsafe { sys::unstable::ray_set_splayed_fn(args.as_mut_ptr(), 2) }
        };
        // The builtin answers the table it saved, retained; release that.
        // SAFETY: that reference, or an owned error, not yet used, on this
        // thread: what `owned` takes.
        drop(unsafe { owned(r) }?);
        Ok(())
    }

    /// Load a splayed table from `dir`, with the symbol file at `sym_path`,
    /// or with `None` the one [`save_splayed`](Self::save_splayed) writes by
    /// default. `sym_path` has the type of `dir`. The example on
    /// `save_splayed` loads one.
    ///
    /// `dir` and `sym_path` take at most 1023 bytes each, what the core
    /// holds with the NUL. The columns are not known before the load reads
    /// them, so a `dir` too long for `dir/<column>` and the core's other
    /// suffixes fails in the core, with its own error.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when `dir` or a column file cannot be read;
    /// [`ErrorCode::Range`], before anything is read, for an empty path or
    /// one past 1023 bytes; [`ErrorCode::Domain`] for a path holding a NUL;
    /// the core's error for a path it refuses and for files that are not a
    /// splayed table;
    /// [`ErrorCode::Oom`] when the core cannot allocate the string that
    /// carries the path.
    pub fn load_splayed<P: AsRef<Path>>(
        _rt: &Runtime,
        dir: P,
        sym_path: Option<P>,
    ) -> Result<Self> {
        assert_on_runtime_thread("Value::load_splayed");
        check_splay_path("Value::load_splayed", "dir", dir.as_ref(), 0)?;
        if let Some(p) = &sym_path {
            check_splay_path("Value::load_splayed", "symbol file", p.as_ref(), 0)?;
        }
        let dir_v = path_atom(dir.as_ref())?;
        let sym_v = sym_path.map(|p| path_atom(p.as_ref())).transpose()?;
        let r = if let Some(s) = &sym_v {
            let mut args = [dir_v.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (asserted above). The builtin
            // only reads its `n` arguments and keeps none (`ray_get_splayed_fn`,
            // src/ops/system.c); both are live until the call returns.
            unsafe { sys::unstable::ray_get_splayed_fn(args.as_mut_ptr(), 2) }
        } else {
            let mut args = [dir_v.as_ptr()];
            // SAFETY: on the runtime's thread; the builtin only reads its one
            // argument and keeps none.
            unsafe { sys::unstable::ray_get_splayed_fn(args.as_mut_ptr(), 1) }
        };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// Load the table `name` from every partition under `root`, a directory
    /// whose subdirectories each hold a splayed copy of it, as one table.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let missing = Value::load_parted(rt, "/no/such/root", "trades").unwrap_err();
    ///     assert_eq!(missing.code(), ErrorCode::Io);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when `root` cannot be read;
    /// [`ErrorCode::Range`] for an empty `name`, the symbol null;
    /// [`ErrorCode::Domain`] for a path holding a NUL; the core's error for
    /// partitions it cannot load;
    /// [`ErrorCode::Oom`] when the core cannot allocate the string that
    /// carries the path.
    pub fn load_parted(_rt: &Runtime, root: impl AsRef<Path>, name: &str) -> Result<Self> {
        assert_on_runtime_thread("Value::load_parted");
        let root_v = path_atom(root.as_ref())?;
        let name_v = Value::try_from(sym(name))?;
        let mut args = [root_v.as_ptr(), name_v.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_get_parted_fn`,
        // src/ops/system.c); both are live until the call returns.
        let r = unsafe { sys::unstable::ray_get_parted_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }
}

/// A column lookup's answer as a value: `None` for NULL, the error for an
/// error.
///
/// # Safety
/// `col` is NULL, an owned error, or a column a live table holds, on the
/// runtime's thread.
unsafe fn column_answer(col: raw::Raw) -> Result<Option<Value>> {
    if col.is_null() {
        return Ok(None);
    }
    // SAFETY: a non-null `col` is live (this function's contract).
    if unsafe { raw::is_err(col) } {
        // SAFETY: an owned error (this function's contract), which `from_obj`
        // takes over and frees.
        return Err(unsafe { Error::from_obj(col) });
    }
    // SAFETY: a column the table holds, live while it does; the `Value` takes
    // a reference of its own, on the runtime's thread.
    Ok(Some(unsafe { Value::from_borrowed(col) }))
}

/// The longest path the core's splayed builtins hold: `char dir[1024]` and
/// `char path[1024]` with the NUL (src/ops/system.c, src/store/splay.c).
const CORE_PATH_MAX: usize = 1023;

/// Refuse, with [`ErrorCode::Range`], a splayed table's path the core would
/// misreport or drop: empty, or past [`CORE_PATH_MAX`] bytes, or past it
/// once the core writes `room` bytes after it. The core drops a trailing
/// `/` before it appends, so those bytes are not counted against `room`.
/// `call` and `what` name the call and the path in the refusal.
fn check_splay_path(call: &str, what: &str, path: &Path, room: usize) -> Result<()> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() {
        return Err(Error::msg(
            ErrorCode::Range,
            format!("{call}: the {what} path is empty"),
        ));
    }
    // The core keeps the first byte, so `/` stays `/`.
    let slashes = bytes
        .iter()
        .rev()
        .take_while(|&&b| b == b'/')
        .count()
        .min(bytes.len() - 1);
    let limit = (CORE_PATH_MAX.saturating_sub(room) + slashes).min(CORE_PATH_MAX);
    if bytes.len() > limit {
        let after = if room == 0 {
            String::new()
        } else {
            format!(" with the {room} bytes the save writes after it")
        };
        return Err(Error::msg(
            ErrorCode::Range,
            format!(
                "{call}: the {what} path is {} bytes, past the {limit} the core takes{after}",
                bytes.len()
            ),
        ));
    }
    Ok(())
}

/// `path` as the string atom the core's file builtins take, its bytes
/// exactly: a path is bytes on the targets the crate builds for.
///
/// A path with an interior NUL is [`ErrorCode::Domain`], as `std::fs`
/// refuses it: the core opens the path as a C string, which would end at the
/// NUL and name a different file.
fn path_atom(path: &Path) -> Result<Value> {
    let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| {
        let shown = path.as_os_str().as_bytes().escape_ascii();
        Error::nul(format!("path {shown} contains NUL"), e)
    })?;
    Value::string_bytes(c.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A name with no text is what `ray_sym_str` answers when the core cannot
    // make a lazily loaded symbol's text, out of memory. `ray_table_add_col`
    // takes any id, so -1, which has no text either, stands in for it.
    #[test]
    fn a_name_with_no_text_is_oom_not_a_panic() {
        Runtime::scope(|_rt| {
            let col: Value = Value::try_from([1i64, 2])?;
            // SAFETY: on the runtime's thread; answers an owned empty table.
            let tbl = unsafe { sys::ray_table_new(1) };
            // SAFETY: the owned answer, not yet used: what `check` takes.
            let tbl = unsafe { check(tbl) }?;
            // SAFETY: `tbl` is owned and the call consumes it; `col` is live
            // and the table retains it.
            let tbl = unsafe { sys::ray_table_add_col(tbl, -1, col.as_ptr()) };
            // SAFETY: the owned answer, not yet used: what `check` takes.
            let tbl = unsafe { check(tbl) }?;
            // SAFETY: an owned table, whose reference the `Value` takes.
            let t = unsafe { Value::<Table>::from_owned(tbl) };
            let err = t.column_names().unwrap_err();
            assert_eq!(err.code(), ErrorCode::Oom, "{err}");
            let dir = std::env::temp_dir().join(format!("rayforce-oom-{}", std::process::id()));
            let err = t.save_splayed(&dir, None).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Oom, "{err}");
            Ok(())
        })
        .unwrap();
    }
}
