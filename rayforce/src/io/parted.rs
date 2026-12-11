//! The parted format.

use super::{check_path, path_atom};
use crate::error::{owned, Result};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::text::sym;
use crate::types::Table;
use crate::value::Value;
use rayforce_sys as sys;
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
    /// read, for an empty root or one past the longest path the core holds,
    /// as [`Splayed`'s lengths](super::Splayed#path-lengths) count it,
    /// and for an empty `name`, the symbol null;
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) for a root holding a
    /// NUL; the core's error for a name that is not a plain name and for
    /// partitions it cannot load; [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    /// when the core cannot allocate the string that carries the path.
    pub fn load(&self, _rt: &Runtime, name: &str) -> Result<Value<Table>> {
        assert_on_runtime_thread("Parted::load");
        check_path("Parted::load", "root", &self.root, 0)?;
        let root = path_atom(&self.root)?;
        let name = Value::try_from(sym(name))?;
        let mut args = [root.as_ptr(), name.as_ptr()];
        // SAFETY: on the runtime's thread (asserted above). The builtin only
        // reads its `n` arguments and keeps none (`ray_get_parted_fn`,
        // src/ops/system.c); both are live until the call returns.
        let r = unsafe { sys::unstable::ray_get_parted_fn(args.as_mut_ptr(), 2) };
        // SAFETY: the builtin answers an owned table or error, not yet used, on
        // this thread: what `owned` takes.
        unsafe { owned(r) }?.try_into()
    }
}
