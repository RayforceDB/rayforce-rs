//! The parted format.

use super::{check_path, path_atom, SYM_FILE};
use crate::error::{owned, Error, ErrorCode, Result};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::text::sym;
use crate::types::Table;
use crate::value::Value;
use rayforce_sys as sys;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// A table kept in partitions: each subdirectory of a database root, such
/// as `2024.01.15`, holds a splayed copy of the table, and the root's
/// `.sym` holds the symbols they share. A load maps every partition and
/// answers them as one table. It has no save in this release; write each
/// partition with [`Splayed::in_db`](super::Splayed::in_db), whose symbol
/// file is the root's:
///
/// ```
/// use rayforce::io::{Parted, Splayed};
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let db = std::env::temp_dir().join(format!("rayforce-doc-parted-{}", std::process::id()));
///     let day: Value<Table> = rt.eval("(table [sym px] (list ['a 'b] [1.5 2.5]))")?.try_into()?;
///     Splayed::in_db(&db).save(&day, "2024.01.15/trades")?;
///     Splayed::in_db(&db).save(&day, "2024.01.16/trades")?;
///     assert_eq!(Parted::in_db(&db).load(rt, "trades")?.nrows(), 4);
///     # std::fs::remove_dir_all(&db).ok();
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[derive(Clone, Debug)]
pub struct Parted {
    root: PathBuf,
}

impl Parted {
    /// The format for the partitions under `root`.
    #[must_use]
    pub fn in_db(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Load the table `name` from every partition under the root, as one
    /// table.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Io`](crate::ErrorCode::Io) when the root cannot be read
    /// or holds no partition;
    /// [`ErrorCode::Range`](crate::ErrorCode::Range), before anything is
    /// read, for an empty root or one with no room for the `/.sym` the core
    /// adds to it in the longest path it holds, as
    /// [`Splayed`'s lengths](super::Splayed#path-lengths) count it, and for
    /// an empty `name`, the symbol null;
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a root or a
    /// `name` holding a NUL, and for a partition holding a symbol file of
    /// its own, at `<partition>/.sym` or `<partition>/<name>/.sym`, as
    /// [`Splayed::in_db`](super::Splayed::in_db) on the partition writes:
    /// the core decodes every partition with the root's `.sym`, which would
    /// read its symbols wrongly; the core's error for a name that is not a
    /// plain name and for partitions it cannot load;
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the core cannot
    /// allocate the string that carries the path.
    pub fn load(&self, _rt: &Runtime, name: &str) -> Result<Value<Table>> {
        assert_on_runtime_thread("Parted::load");
        // The core builds `<root>/.sym` in the longest path it holds.
        check_path(
            "Parted::load",
            "root",
            &self.root,
            "/".len() + SYM_FILE.len(),
        )?;
        let root = path_atom(&self.root)?;
        // The core copies the name whole, but its checks and its lookup stop
        // at a NUL: `trades\0junk` would load `trades`.
        CString::new(name).map_err(|e| {
            Error::nul(format!("Parted::load: table name {name:?} contains NUL"), e)
        })?;
        let name_sym = Value::try_from(sym(name))?;
        if let Some(own) = self.partition_sym_file(name) {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!(
                    "Parted::load: {} is a symbol file inside a partition, but the core \
                     decodes every partition with {}, which would read its symbols wrongly; \
                     a partition written with Splayed::in_db on the root keeps none of its own",
                    own.display(),
                    self.root.join(SYM_FILE).display()
                ),
            ));
        }
        let mut args = [root.as_ptr(), name_sym.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_get_parted_fn`,
        // src/ops/system.c); both are live until the call returns.
        let r = unsafe { sys::unstable::ray_get_parted_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }

    /// A symbol file at `<partition>/.sym` or `<partition>/<name>/.sym`, for
    /// each entry of the root the core reads as a partition: a name of
    /// digits and dots (`collect_part_dirs`, src/store/part.c). `None` when
    /// the root cannot be read, or `name` is not one the core takes, which
    /// the core then reports: it refuses a name with a `/`, a `\` or a `..`,
    /// or that starts with `.` (`ray_read_parted`, src/store/part.c), and
    /// `<partition>/../.sym` would be the root's own.
    fn partition_sym_file(&self, name: &str) -> Option<PathBuf> {
        if name.contains(['/', '\\']) || name.contains("..") || name.starts_with('.') {
            return None;
        }
        for entry in std::fs::read_dir(&self.root).ok()?.flatten() {
            let part = entry.file_name();
            let bytes = part.as_bytes();
            let partition = bytes.first().is_some_and(|&b| b != b'.')
                && bytes.iter().all(|&b| b == b'.' || b.is_ascii_digit());
            if !partition {
                continue;
            }
            let dir = self.root.join(&part);
            for sym in [dir.join(SYM_FILE), dir.join(name).join(SYM_FILE)] {
                if sym.exists() {
                    return Some(sym);
                }
            }
        }
        None
    }
}
