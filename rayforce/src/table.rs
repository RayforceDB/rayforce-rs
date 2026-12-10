//! Tables (`RAY_TABLE`): `Value<Table>`, a schema (column-name symbols)
//! paired with a list of equal-length column vectors, with its construction,
//! accessors, and on-disk / CSV I/O. Queries are in `query.rs`.

use crate::error::{check, owned, Error, ErrorCode, Result};
use crate::kinds::Table;
use crate::raw;
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::types::{Elem, Type};
use crate::value::Value;
use rayforce_sys as sys;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

impl Value<Table> {
    // ---- construction ----

    /// Build a table from column names and their column vectors.
    ///
    /// Each column is retained by the table; the caller's `Value`s remain valid.
    /// Errors if the counts differ or a name/column is invalid.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn table<S: AsRef<str>>(names: &[S], columns: &[Value]) -> Result<Self> {
        assert_on_runtime_thread("Value::table");
        if names.len() != columns.len() {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("table: {} names but {} columns", names.len(), columns.len()),
            ));
        }
        for (i, c) in columns.iter().enumerate() {
            if !c.is_vec() && c.ty() != Type::List {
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
                    ErrorCode::Other,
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
            let s = name.as_ref();
            // SAFETY: the core reads the `s.len()` bytes at `s` during the call.
            let id = unsafe { sys::ray_sym_intern(s.as_ptr().cast(), s.len()) };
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
    pub fn ncols(&self) -> usize {
        // SAFETY: `self` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_ncols(self.as_ptr()) })
    }

    /// Number of rows.
    pub fn nrows(&self) -> usize {
        // SAFETY: `self` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_nrows(self.as_ptr()) })
    }

    /// `(rows, cols)`.
    pub fn shape(&self) -> (usize, usize) {
        (self.nrows(), self.ncols())
    }

    /// Row count, as [`nrows`](Self::nrows).
    pub fn len(&self) -> usize {
        self.nrows()
    }

    /// True if the table has no rows.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Column names in order.
    pub fn column_names(&self) -> Vec<String> {
        let n = self.ncols();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            // SAFETY: `self` is live, and the core borrows it; an index
            // past the columns answers -1, not a read.
            let id = unsafe { sys::ray_table_col_name(self.as_ptr(), raw::to_i64(i)) };
            // SAFETY: on the runtime's thread, where `self` lives.
            out.push(unsafe { sym_id_to_string(id) });
        }
        out
    }

    /// The column named `name`, a new reference to it: `Ok(None)` when the
    /// table has no such column, and an error when the core fails to produce
    /// it (an encoded column that fails to decode, out of memory, a cancel).
    ///
    /// A name the engine has never seen is not interned by the lookup, so a
    /// typo leaves the symbol table as it was.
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

    /// The column at position `idx`, a new reference to it.
    ///
    /// # Errors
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

    /// All column vectors in order.
    pub fn columns(&self) -> Result<Vec<Value>> {
        (0..self.ncols()).map(|i| self.column_at(i)).collect()
    }

    // ---- CSV / on-disk I/O ----

    /// Read a CSV file, parsing its columns, in order, as `column_types`:
    /// `&[Elem::Sym, Elem::F64, Elem::I64]`.
    pub fn read_csv(_rt: &Runtime, column_types: &[Elem], path: impl AsRef<Path>) -> Result<Self> {
        assert_on_runtime_thread("Value::read_csv");
        // The core's reader knows each vector type by the name it prints.
        let names: Vec<&str> = column_types
            .iter()
            .map(|&e| Type::Vector(e).name())
            .collect();
        let schema = Value::sym_vec(&names);
        let path_v = path_atom(path.as_ref())?;
        let mut args = [schema.as_ptr(), path_v.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_read_csv_fn`,
        // src/ops/builtins.c); both are live until the call returns.
        let r = unsafe { sys::ray_read_csv_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// Write this table to a CSV file.
    pub fn write_csv(&self, path: impl AsRef<Path>) -> Result<()> {
        let path_v = path_atom(path.as_ref())?;
        let mut args = [self.as_ptr(), path_v.as_ptr()];
        // SAFETY: on the runtime's thread (building the path atom asserted it). The
        // builtin only reads its `n` arguments and keeps none
        // (`ray_write_csv_fn`, src/ops/builtins.c); both are live until the
        // call returns.
        let r = unsafe { sys::ray_write_csv_fn(args.as_mut_ptr(), 2) };
        // The builtin answers a fresh `0` atom on success; release it.
        // SAFETY: that atom, or an owned error, not yet used, on this thread:
        // what `owned` takes.
        drop(unsafe { owned(r) }?);
        Ok(())
    }

    /// Save as a splayed (column-per-file) table under `dir`. An optional
    /// symbol-file path may be supplied for enumerated symbol columns, of
    /// the same type as `dir`, so a bare `None` needs no annotation.
    pub fn save_splayed<P: AsRef<Path>>(&self, dir: P, sym_path: Option<P>) -> Result<()> {
        let dir_v = path_atom(dir.as_ref())?;
        let sym_v = sym_path.map(|p| path_atom(p.as_ref())).transpose()?;
        let r = if let Some(s) = &sym_v {
            let mut args = [dir_v.as_ptr(), self.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (building the path atom asserted it). The
            // builtin only reads its `n` arguments, and keeps the table only by
            // a reference it takes (`ray_set_splayed_fn`, src/ops/system.c);
            // all are live until it returns.
            unsafe { sys::ray_set_splayed_fn(args.as_mut_ptr(), 3) }
        } else {
            let mut args = [dir_v.as_ptr(), self.as_ptr()];
            // SAFETY: on the runtime's thread; the builtin only reads its two
            // arguments and keeps the table only by a reference it takes.
            unsafe { sys::ray_set_splayed_fn(args.as_mut_ptr(), 2) }
        };
        // The builtin answers the table it saved, retained; release that.
        // SAFETY: that reference, or an owned error, not yet used, on this
        // thread: what `owned` takes.
        drop(unsafe { owned(r) }?);
        Ok(())
    }

    /// Load a splayed table from `dir`, with the symbol file at `sym_path`
    /// if one is given, of the same type as `dir`.
    pub fn load_splayed<P: AsRef<Path>>(
        _rt: &Runtime,
        dir: P,
        sym_path: Option<P>,
    ) -> Result<Self> {
        assert_on_runtime_thread("Value::load_splayed");
        let dir_v = path_atom(dir.as_ref())?;
        let sym_v = sym_path.map(|p| path_atom(p.as_ref())).transpose()?;
        let r = if let Some(s) = &sym_v {
            let mut args = [dir_v.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (asserted above). The builtin
            // only reads its `n` arguments and keeps none (`ray_get_splayed_fn`,
            // src/ops/system.c); both are live until the call returns.
            unsafe { sys::ray_get_splayed_fn(args.as_mut_ptr(), 2) }
        } else {
            let mut args = [dir_v.as_ptr()];
            // SAFETY: on the runtime's thread; the builtin only reads its one
            // argument and keeps none.
            unsafe { sys::ray_get_splayed_fn(args.as_mut_ptr(), 1) }
        };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// Load a partitioned table named `name` rooted at `root`.
    pub fn load_parted(_rt: &Runtime, root: impl AsRef<Path>, name: &str) -> Result<Self> {
        assert_on_runtime_thread("Value::load_parted");
        let root_v = path_atom(root.as_ref())?;
        let name_v = Value::sym(name);
        let mut args = [root_v.as_ptr(), name_v.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_get_parted_fn`,
        // src/ops/system.c); both are live until the call returns.
        let r = unsafe { sys::ray_get_parted_fn(args.as_mut_ptr(), 2) };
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
    Ok(Value::string_bytes(c.as_bytes()))
}

/// Resolve a symbol id to an owned `String` via the global intern table.
///
/// # Safety
/// Called on the runtime's thread, while the runtime lives.
unsafe fn sym_id_to_string(id: i64) -> String {
    // SAFETY: on the runtime's thread; any id is accepted, and the answer is
    // the table's own atom, valid until the runtime is destroyed, or NULL.
    let s = unsafe { sys::ray_sym_str(id) };
    if s.is_null() {
        return String::new();
    }
    // SAFETY: `s` is a live string atom, which the core borrows.
    let p = unsafe { sys::ray_str_ptr(s) }.cast::<u8>();
    // SAFETY: `s` is still a live string atom; the length is read from it.
    let n = unsafe { sys::ray_str_len(s) };
    if p.is_null() || n == 0 {
        String::new()
    } else {
        // SAFETY: `p` points at the `n` bytes of `s`, which the symbol table
        // keeps for the runtime's life; the copy is made at once.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned()
    }
}
