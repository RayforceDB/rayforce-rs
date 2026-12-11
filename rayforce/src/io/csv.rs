//! The CSV format.

use super::path_atom;
use crate::error::{owned, Result};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::types::{Elem, Sym, Table, Type, Vector};
use crate::value::Value;
use rayforce_sys as sys;
use std::path::Path;

/// A table as a CSV file: a header line of the column names, then a line
/// per row. A load parses the whole file into memory.
///
/// Without [`column_types`](Self::column_types) a load leaves the core to
/// detect each column's type, and text reads back as [`Sym`]; name the
/// types to keep a [`Str`](crate::types::Str) column.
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
    pub fn column_types(self, types: &[Elem]) -> Self {
        Self {
            column_types: Some(types.to_vec()),
        }
    }

    /// Read the table at `path`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`](crate::ErrorCode::Io) when the file cannot be
    /// read; [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a path
    /// holding a NUL; the core's error for a file it cannot parse, or not
    /// as the column types named;
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the core cannot
    /// allocate the string that carries the path.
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
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a path holding a
    /// NUL; [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the core cannot
    /// allocate the string that carries the path.
    pub fn save(&self, table: &Value<Table>, path: impl AsRef<Path>) -> Result<()> {
        let path = path_atom(path.as_ref())?;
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
