//! Tables (`RAY_TABLE`) — a schema (column-name symbols) paired with a list of
//! equal-length column vectors.
//!
//! [`Table`] is a thin newtype over [`Value`] carrying table-specific
//! construction, accessors, and on-disk / CSV I/O. Richer query operations
//! (select / where / by / joins) build on the expression layer (later phases).

use crate::error::{check, owned, Error, ErrorCode, Result};
use crate::raw;
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::value::Value;
use rayforce_sys as sys;

/// A RayforceDB table.
#[derive(Clone)]
pub struct Table {
    value: Value,
}

impl Table {
    // ---- construction ----

    /// Build a table from column names and their column vectors.
    ///
    /// Each column is retained by the table; the caller's `Value`s remain valid.
    /// Errors if the counts differ or a name/column is invalid.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn new<S: AsRef<str>>(names: &[S], columns: &[Value]) -> Result<Self> {
        assert_on_runtime_thread("Table::new");
        if names.len() != columns.len() {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("table: {} names but {} columns", names.len(), columns.len()),
            ));
        }
        for (i, c) in columns.iter().enumerate() {
            if !c.is_vec() && !c.is_list() {
                return Err(Error::msg(
                    ErrorCode::Type,
                    format!(
                        "table: column {i} is not a vector or list (type tag {})",
                        c.type_code()
                    ),
                ));
            }
        }
        // All columns must share a row count.
        if let Some(first) = columns.first() {
            let nrows = first.len();
            if let Some((i, c)) = columns.iter().enumerate().find(|(_, c)| c.len() != nrows) {
                return Err(Error::msg(
                    ErrorCode::Other,
                    format!("table: column {i} has {} rows, expected {nrows}", c.len()),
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
        Ok(Self {
            // SAFETY: `tbl` is an owned, non-error table; its reference passes
            // to the `Value`.
            value: unsafe { Value::from_owned(tbl) },
        })
    }

    /// Wrap a [`Value`] that is a table (errors otherwise).
    pub fn from_value(value: Value) -> Result<Self> {
        if value.type_code() != raw::type_id(sys::RAY_TABLE) {
            return Err(Error::mismatch("TABLE", value.type_code()));
        }
        Ok(Self { value })
    }

    /// Borrow the underlying [`Value`].
    pub fn as_value(&self) -> &Value {
        &self.value
    }

    /// Consume into the underlying [`Value`].
    pub fn into_value(self) -> Value {
        self.value
    }

    // ---- accessors ----

    /// Number of columns.
    pub fn ncols(&self) -> usize {
        // SAFETY: `self.value` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_ncols(self.value.as_ptr()) })
    }

    /// Number of rows.
    pub fn nrows(&self) -> usize {
        // SAFETY: `self.value` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_nrows(self.value.as_ptr()) })
    }

    /// `(rows, cols)`.
    pub fn shape(&self) -> (usize, usize) {
        (self.nrows(), self.ncols())
    }

    /// Column names in order.
    pub fn column_names(&self) -> Vec<String> {
        let n = self.ncols();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            // SAFETY: `self.value` is live, and the core borrows it; an index
            // past the columns answers -1, not a read.
            let id = unsafe { sys::ray_table_col_name(self.value.as_ptr(), raw::to_i64(i)) };
            // SAFETY: on the runtime's thread, where `self.value` lives.
            out.push(unsafe { sym_id_to_string(id) });
        }
        out
    }

    /// Borrowed view of a column by name.
    pub fn column(&self, name: &str) -> Result<Value> {
        // SAFETY: the core reads the `name.len()` bytes at `name` during the call.
        let id = unsafe { sys::ray_sym_intern(name.as_ptr().cast(), name.len()) };
        // SAFETY: `self.value` is live, and the core borrows it; the answer is
        // borrowed from the table, or NULL.
        let col = unsafe { sys::ray_table_get_col(self.value.as_ptr(), id) };
        // SAFETY: `col` is not NULL past the first test, and live while the
        // table holds it.
        if col.is_null() || unsafe { raw::is_err(col) } {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("column not found: {name}"),
            ));
        }
        // SAFETY: the table's own reference to a live column, valid while
        // `self` holds it; the `Value` takes one of its own, on the runtime's
        // thread (`self` holds a `Value`).
        Ok(unsafe { Value::from_borrowed(col) })
    }

    /// Borrowed view of a column by position.
    pub fn column_at(&self, idx: usize) -> Result<Value> {
        if idx >= self.ncols() {
            return Err(Error::msg(
                ErrorCode::Range,
                format!("column index {idx} out of range ({} columns)", self.ncols()),
            ));
        }
        // SAFETY: `self.value` is live, and the core borrows it; the answer is
        // borrowed from the table, or NULL.
        let col = unsafe { sys::ray_table_get_col_idx(self.value.as_ptr(), raw::to_i64(idx)) };
        // SAFETY: `col` is not NULL past the first test, and live while the
        // table holds it.
        if col.is_null() || unsafe { raw::is_err(col) } {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("column at {idx} is unavailable"),
            ));
        }
        // SAFETY: the table's own reference to a live column, valid while
        // `self` holds it; the `Value` takes one of its own, on the runtime's
        // thread (`self` holds a `Value`).
        Ok(unsafe { Value::from_borrowed(col) })
    }

    /// All column vectors in order.
    pub fn columns(&self) -> Result<Vec<Value>> {
        (0..self.ncols()).map(|i| self.column_at(i)).collect()
    }

    // ---- CSV / on-disk I/O ----

    /// Read a CSV file with an explicit column schema (type names like
    /// `"I64"`, `"F64"`, `"SYMBOL"`, `"STR"`, `"DATE"`, `"TIME"`,
    /// `"TIMESTAMP"`, `"B8"`, `"GUID"`, `"I32"`, `"I16"`, `"U8"`).
    pub fn read_csv<S: AsRef<str>>(_rt: &Runtime, column_types: &[S], path: &str) -> Result<Self> {
        assert_on_runtime_thread("Table::read_csv");
        let upper: Vec<String> = column_types
            .iter()
            .map(|t| normalize_type_token(t.as_ref()))
            .collect();
        let schema = Value::sym_vec(&upper);
        let path_v = Value::string(path);
        let mut args = [schema.as_ptr(), path_v.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_read_csv_fn`,
        // src/ops/builtins.c); both are live until the call returns.
        let r = unsafe { sys::ray_read_csv_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        Self::from_value(unsafe { owned(r) }?)
    }

    /// Write this table to a CSV file.
    pub fn write_csv(&self, path: &str) -> Result<()> {
        let path_v = Value::string(path);
        let mut args = [self.value.as_ptr(), path_v.as_ptr()];
        // SAFETY: on the runtime's thread (`Value::string` asserted it). The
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
    /// symbol-file path may be supplied for enumerated symbol columns.
    pub fn save_splayed(&self, dir: &str, sym_path: Option<&str>) -> Result<()> {
        let dir_v = Value::string(dir);
        let sym_v = sym_path.map(Value::string);
        let r = if let Some(s) = &sym_v {
            let mut args = [dir_v.as_ptr(), self.value.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (`Value::string` asserted it). The
            // builtin only reads its `n` arguments, and keeps the table only by
            // a reference it takes (`ray_set_splayed_fn`, src/ops/system.c);
            // all are live until it returns.
            unsafe { sys::ray_set_splayed_fn(args.as_mut_ptr(), 3) }
        } else {
            let mut args = [dir_v.as_ptr(), self.value.as_ptr()];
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

    /// Load a splayed table from `dir`.
    pub fn load_splayed(_rt: &Runtime, dir: &str, sym_path: Option<&str>) -> Result<Self> {
        assert_on_runtime_thread("Table::load_splayed");
        let dir_v = Value::string(dir);
        let sym_v = sym_path.map(Value::string);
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
        Self::from_value(unsafe { owned(r) }?)
    }

    /// Load a partitioned table named `name` rooted at `root`.
    pub fn load_parted(_rt: &Runtime, root: &str, name: &str) -> Result<Self> {
        assert_on_runtime_thread("Table::load_parted");
        let root_v = Value::string(root);
        let name_v = Value::sym(name);
        let mut args = [root_v.as_ptr(), name_v.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_get_parted_fn`,
        // src/ops/system.c); both are live until the call returns.
        let r = unsafe { sys::ray_get_parted_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        Self::from_value(unsafe { owned(r) }?)
    }
}

impl std::fmt::Display for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.value.format())
    }
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Table{:?}\n{}", self.column_names(), self.value.format())
    }
}

impl Value {
    /// True if this value is a table.
    pub fn is_table(&self) -> bool {
        self.type_code() == raw::type_id(sys::RAY_TABLE)
    }

    /// Interpret this value as a [`Table`] (cloning the handle).
    pub fn as_table(&self) -> Result<Table> {
        Table::from_value(self.clone())
    }
}

/// Normalize a user-supplied CSV column-type token to the engine's canonical
/// uppercase name, accepting common aliases.
fn normalize_type_token(t: &str) -> String {
    let u = t.to_uppercase();
    match u.as_str() {
        "SYM" => "SYMBOL".to_string(),
        "STRING" => "STR".to_string(),
        "BOOL" | "BOOLEAN" => "B8".to_string(),
        _ => u,
    }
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
