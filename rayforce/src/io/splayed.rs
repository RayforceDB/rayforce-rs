//! The splayed format.

use super::{check_path, path_atom};
use crate::error::{owned, Error, ErrorCode, Result};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::types::Table;
use crate::value::Value;
use rayforce_sys as sys;
use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

/// A table as a directory with a file per column. A load maps the column
/// files rather than reading them into memory.
///
/// A symbol column is written as positions in a symbol file, which a load
/// needs to read the symbols back, so save and load name the same one. It
/// is the file [`sym`](Self::sym) names, or else:
///
/// - with [`Splayed::new`], `<dir>/.sym`, the core's own default, for
///   `dir` given whole;
/// - with [`Splayed::in_db`], `<root>/.sym`, shared by every table under
///   the root, each at `<root>/<name>`.
///
/// A table with no symbol column needs no symbol file.
///
/// ```
/// use rayforce::io::Splayed;
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let base = std::env::temp_dir().join(format!("rayforce-doc-splay-{}", std::process::id()));
///     let t: Value<Table> = rt.eval("(table [k v] (list ['a 'b] [1 2]))")?.try_into()?;
///
///     let one = Splayed::new().sym(base.join("sym"));
///     one.save(&t, base.join("t"))?;
///     assert_eq!(one.load(rt, base.join("t"))?.to_string(), t.to_string());
///
///     let db = Splayed::in_db(base.join("db"));
///     db.save(&t, "trades")?;
///     assert_eq!(db.load(rt, "trades")?.to_string(), t.to_string());
///     # std::fs::remove_dir_all(&base).ok();
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Path lengths
///
/// The core holds a path in 1024 bytes with its NUL, so a path takes at
/// most 1023 bytes less what a save writes after it. For the table's
/// directory that is `/.write.lock`, or `/<column>.tmp` for the longest
/// column name if that is longer; a trailing `/` is not counted, as the
/// core drops it. For the symbol file it is `.tmp`. A load does not know
/// the columns before it reads them, so it checks the 1023 bytes alone,
/// and a directory too long for `<dir>/<column>` fails in the core, with
/// its own error. Paths are counted as given, but the core writes the symbol file
/// at its real path, which a relative path or a symlink (`/var` is one on
/// macOS) makes longer: when that does not fit, the core fails the save
/// with [`ErrorCode::Io`]. Overwriting a saved table writes into a new
/// generation directory under it, `.generations/g-<time>-<pid>-<n>`, which
/// the core refuses with [`ErrorCode::Range`] when it does not fit.
#[derive(Clone, Debug, Default)]
pub struct Splayed {
    root: Option<PathBuf>,
    sym: Option<PathBuf>,
}

impl Splayed {
    /// The format for a table at a directory given whole, its symbol file
    /// at `<dir>/.sym` unless [`sym`](Self::sym) names another.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The format for the tables of a database folder: each table at
    /// `<root>/<name>`, and one symbol file, `<root>/.sym`, which they all
    /// share, unless [`sym`](Self::sym) names another. A name may hold
    /// several components, such as `2024.01.15/trades`, a partition that
    /// [`Parted`](super::Parted) reads.
    ///
    /// `<root>/.sym` is not the `<dir>/.sym` that [`Splayed::new`] uses for
    /// the same directory, so a table saved with `Splayed::new()` at
    /// `<root>/<name>` keeps its own symbol file, which a load through
    /// `in_db` refuses rather than decode with the root's.
    #[must_use]
    pub fn in_db(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
            sym: None,
        }
    }

    /// Keep the symbols in the file at `path`, on save and on load, in place
    /// of the default.
    #[must_use]
    pub fn sym(self, path: impl Into<PathBuf>) -> Self {
        Self {
            sym: Some(path.into()),
            ..self
        }
    }

    /// Save `table` at `dir`: the directory itself with
    /// [`Splayed::new`], or a name under the root with
    /// [`Splayed::in_db`].
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when a file cannot be written;
    /// [`ErrorCode::Range`], before anything is written, for an empty path
    /// or one past the [lengths](Self#path-lengths);
    /// [`ErrorCode::Domain`] for a path holding a NUL, and under `in_db`
    /// for a name that is empty, absolute or climbs out of the root with
    /// `..`; [`ErrorCode::Oom`] when the core cannot allocate the string
    /// that carries a path or make the text of a column name; the core's
    /// error for a path it refuses.
    pub fn save(&self, table: &Value<Table>, dir: impl AsRef<Path>) -> Result<()> {
        self.save_at(table, dir.as_ref())
    }

    fn save_at(&self, table: &Value<Table>, dir: &Path) -> Result<()> {
        let (dir, sym) = self.paths("Splayed::save", dir)?;
        // What the save writes after `dir`: `/.write.lock`, and each column
        // as `/<name>.tmp` before it is renamed (src/store/splay.c, col.c).
        let longest = table
            .column_names()?
            .iter()
            .map(|name| name.as_bytes().len())
            .max()
            .unwrap_or(0);
        let room = "/".len() + ".write.lock".len().max(longest + ".tmp".len());
        check_path("Splayed::save", "dir", &dir, room)?;
        if let Some(sym) = &sym {
            check_path("Splayed::save", "symbol file", sym, ".tmp".len())?;
        }
        let dir = path_atom(&dir)?;
        let sym = sym.as_deref().map(path_atom).transpose()?;
        let r = if let Some(s) = &sym {
            let mut args = [dir.as_ptr(), table.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (building the path atom
            // asserted it). The builtin only reads its `n` arguments, and
            // keeps the table only by a reference it takes
            // (`ray_set_splayed_fn`, src/ops/system.c); all are live until it
            // returns.
            unsafe { sys::unstable::ray_set_splayed_fn(args.as_mut_ptr(), 3) }
        } else {
            let mut args = [dir.as_ptr(), table.as_ptr()];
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

    /// Load the table at `dir`: the directory itself with
    /// [`Splayed::new`], or a name under the root with
    /// [`Splayed::in_db`].
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`] when `dir` or a column file cannot be read;
    /// [`ErrorCode::Range`], before anything is read, for an empty path or
    /// one past the [lengths](Self#path-lengths); [`ErrorCode::Domain`] for
    /// a path holding a NUL,
    /// under `in_db` for a name that is empty, absolute or climbs out of the
    /// root with `..`, and under `in_db` with no [`sym`](Self::sym) for a
    /// table that has its own `<root>/<name>/.sym`, saved with
    /// [`Splayed::new`]; the core's error for a path it refuses and for files
    /// that are not a splayed table; [`ErrorCode::Oom`] when the core cannot
    /// allocate the string that carries a path.
    pub fn load(&self, _rt: &Runtime, dir: impl AsRef<Path>) -> Result<Value<Table>> {
        self.load_at(dir.as_ref())
    }

    fn load_at(&self, dir: &Path) -> Result<Value<Table>> {
        assert_on_runtime_thread("Splayed::load");
        let (dir, sym) = self.paths("Splayed::load", dir)?;
        if self.root.is_some() && self.sym.is_none() && dir.join(".sym").exists() {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!(
                    "Splayed::load: {} has its own symbol file, so it was saved with \
                     Splayed::new(), and the root's .sym would decode its symbols wrongly; \
                     load it with Splayed::new(), or name its .sym with sym()",
                    dir.display()
                ),
            ));
        }
        check_path("Splayed::load", "dir", &dir, 0)?;
        if let Some(sym) = &sym {
            check_path("Splayed::load", "symbol file", sym, 0)?;
        }
        let dir = path_atom(&dir)?;
        let sym = sym.as_deref().map(path_atom).transpose()?;
        let r = if let Some(s) = &sym {
            let mut args = [dir.as_ptr(), s.as_ptr()];
            // SAFETY: on the runtime's thread (asserted above). The builtin
            // only reads its `n` arguments and keeps none (`ray_get_splayed_fn`,
            // src/ops/system.c); both are live until the call returns.
            unsafe { sys::unstable::ray_get_splayed_fn(args.as_mut_ptr(), 2) }
        } else {
            let mut args = [dir.as_ptr()];
            // SAFETY: on the runtime's thread; the builtin only reads its one
            // argument and keeps none.
            unsafe { sys::unstable::ray_get_splayed_fn(args.as_mut_ptr(), 1) }
        };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// The table's directory and its symbol file, `None` for the core's
    /// default: `dir` itself, or `<root>/<dir>` under `in_db`, whose name
    /// must stay under the root.
    fn paths<'a>(
        &'a self,
        call: &str,
        dir: &'a Path,
    ) -> Result<(Cow<'a, Path>, Option<Cow<'a, Path>>)> {
        let named = self.sym.as_deref().map(Cow::Borrowed);
        let Some(root) = &self.root else {
            return Ok((Cow::Borrowed(dir), named));
        };
        let refused = if dir.is_absolute() {
            "is absolute"
        } else if dir.components().any(|c| c == Component::ParentDir) {
            "climbs out with `..`"
        } else if !dir.components().any(|c| matches!(c, Component::Normal(_))) {
            "is empty"
        } else {
            let sym = named.unwrap_or_else(|| Cow::Owned(root.join(".sym")));
            return Ok((Cow::Owned(root.join(dir)), Some(sym)));
        };
        Err(Error::msg(
            ErrorCode::Domain,
            format!(
                "{call}: the table name {:?} {refused}; under Splayed::in_db a name \
                 stays under the root",
                dir.display().to_string()
            ),
        ))
    }
}
