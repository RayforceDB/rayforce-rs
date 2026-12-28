//! The CSV format.

use super::path_atom;
use crate::error::{owned, Result};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::types::{Elem, Sym, Table, Type, Vector};
#[cfg(doc)]
use crate::types::{Str, B8, F64, I32, I64, U8};
use crate::value::Value;
use rayforce_sys as sys;
use std::path::Path;

/// A table as a CSV file: a header line of the column names, then a line
/// per row. A load parses the whole file into memory.
///
/// Without [`column_types`](Self::column_types) a load leaves the core to
/// detect each column's type by how its text looks, so a save and a load
/// keep a column's type only when `column_types` names it: a [`Str`] column
/// reads back as [`Sym`], a [`Sym`] that looks like a number, a date or a
/// boolean as that type, `007` as the [`I64`] 7, and an [`I32`] as an
/// `I64`. A whole-number [`F64`] reads back as one: a save writes it with
/// its `.0`, as `150.0`.
///
/// ```
/// use rayforce::io::Csv;
/// use rayforce::types::{Elem, Table};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let path = std::env::temp_dir().join(format!("rayforce-doc-{}.csv", std::process::id()));
///     let t: Value<Table> = rt.eval("(table [k v] (list ['a 'b] [1.5 2.5]))")?.try_into()?;
///     Csv::new().save(&t, &path)?;
///     let detected = Csv::new().load(rt, &path)?;
///     let named = Csv::new().column_types(&[Elem::Sym, Elem::F64]).load(rt, &path)?;
///     assert_eq!(detected.to_string(), t.to_string());
///     assert_eq!(named.to_string(), t.to_string());
///     # std::fs::remove_file(&path).ok();
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[derive(Clone, Debug, Default)]
pub struct Csv {
    column_types: Option<Vec<Elem>>,
}

impl Csv {
    /// The format, with the column types left to the core.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read each column as the element type at its position. Read side
    /// only: a save writes every column of the table and ignores this.
    ///
    /// An empty slice is passed to the core as given, which answers
    /// [`ErrorCode::Length`](crate::ErrorCode::Length).
    #[must_use]
    pub fn column_types(mut self, types: &[Elem]) -> Self {
        self.column_types = Some(types.to_vec());
        self
    }

    /// Read the table at `path`.
    ///
    /// The core reads leniently, and says nothing of a cell it could not
    /// keep: a cell that does not read as its column's type, or holds a
    /// number past the type's range, loads as a null, or as `false` in a
    /// [`B8`] column and `0` in a [`U8`] one, which have no null. A short
    /// row is padded with nulls, and cells past the last column are
    /// dropped.
    ///
    /// ```
    /// use rayforce::io::Csv;
    /// use rayforce::types::Elem;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let path = std::env::temp_dir().join(format!("rayforce-doc-lenient-{}.csv", std::process::id()));
    ///     std::fs::write(&path, "a,b\nabc,1\n2\n").expect("a temporary file");
    ///     let t = Csv::new().column_types(&[Elem::I64, Elem::I64]).load(rt, &path)?;
    ///     assert_eq!(t.column("a")?.to_string(), "[0Nl 2]");
    ///     assert_eq!(t.column("b")?.to_string(), "[1 0Nl]");
    ///     # std::fs::remove_file(&path).ok();
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`](crate::ErrorCode::Io) when the file cannot be
    /// read, an empty path included;
    /// [`ErrorCode::Length`](crate::ErrorCode::Length) when
    /// [`column_types`](Self::column_types) names another count of columns
    /// than the file has; [`ErrorCode::Domain`](crate::ErrorCode::Domain)
    /// for a path holding a NUL; [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    /// when the core cannot allocate the string that carries the path.
    pub fn load(&self, _rt: &Runtime, path: impl AsRef<Path>) -> Result<Value<Table>> {
        self.load_at(path.as_ref())
    }

    fn load_at(&self, path: &Path) -> Result<Value<Table>> {
        assert_on_runtime_thread("Csv::load");
        let path = path_atom(path)?;
        let r = if let Some(types) = &self.column_types {
            // The core's reader knows each vector type by the name it prints.
            let names: Vec<&str> = types.iter().map(|&e| Type::Vector(e).name()).collect();
            let schema = Value::<Vector<Sym>>::names(&names)?;
            let mut args = [schema.as_ptr(), path.as_ptr()];
            // SAFETY: on the runtime's thread (asserted above). The builtin
            // only reads its `n` arguments and keeps none (`ray_read_csv_fn`,
            // src/ops/builtins.c); both are live until the call returns.
            unsafe { sys::unstable::ray_read_csv_fn(args.as_mut_ptr(), 2) }
        } else {
            let mut args = [path.as_ptr()];
            // SAFETY: on the runtime's thread; the builtin only reads its one
            // argument and keeps none.
            unsafe { sys::unstable::ray_read_csv_fn(args.as_mut_ptr(), 1) }
        };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// Write `table` to `path`, replacing a file there.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`](crate::ErrorCode::Io) when the file cannot be
    /// written, its directory missing included;
    /// [`ErrorCode::Type`](crate::ErrorCode::Type), from the core, for an
    /// empty path and for a table with no columns;
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a path holding a
    /// NUL; [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the core cannot
    /// allocate the string that carries the path.
    pub fn save(&self, table: &Value<Table>, path: impl AsRef<Path>) -> Result<()> {
        Self::save_at(table, path.as_ref())
    }

    /// The save, which no setter changes: the column types are read side
    /// only.
    fn save_at(table: &Value<Table>, path: &Path) -> Result<()> {
        let path = path_atom(path)?;
        let mut args = [table.as_ptr(), path.as_ptr()];
        // SAFETY: on the runtime's thread (building the path atom asserted
        // it). The builtin only reads its `n` arguments and keeps none
        // (`ray_write_csv_fn`, src/ops/builtins.c); both are live until the
        // call returns.
        let r = unsafe { sys::unstable::ray_write_csv_fn(args.as_mut_ptr(), 2) };
        // The builtin answers a fresh `0` atom on success; release it.
        // SAFETY: that atom, or an owned error, not yet used, on this thread:
        // what `owned` takes.
        drop(unsafe { owned(r) }?);
        Ok(())
    }
}
