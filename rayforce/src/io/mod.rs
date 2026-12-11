//! How a table is kept on disk: one struct per storage format, each with
//! its own `load`, and a `save` on [`Csv`] and [`Splayed`]. [`Parted`] has
//! none in this release: each partition is a splayed table, which
//! [`Splayed::in_db`] writes.
//!
//! - [`Csv`]: a text file, a header line of column names and a line per
//!   row. A load parses the whole file into memory.
//! - [`Splayed`]: a directory with a file per column, and a symbol file for
//!   the symbol columns. A load maps the column files.
//! - [`Parted`]: a database root whose subdirectories, the partitions, each
//!   hold a splayed copy of a table, loaded as one table.
//!
//! A format value holds how the table is laid out (column types, the
//! symbol file, the database root); the path or name passed to `load` and
//! `save` says which table. Its setters take `self` and return it, so one
//! value, kept in a `let`, serves both directions, and save and load cannot
//! disagree on the layout.
//!
//! ```
//! use rayforce::io::{Csv, Splayed};
//! use rayforce::types::Table;
//! use rayforce::{Runtime, Value};
//!
//! Runtime::scope(|rt| {
//!     let db = std::env::temp_dir().join(format!("rayforce-doc-io-{}", std::process::id()));
//!     let t: Value<Table> = rt.eval("(table [sym px] (list ['a 'b] [1.5 2.5]))")?.try_into()?;
//!
//!     let tables = Splayed::in_db(&db); // db/<name>, symbols in db/.sym
//!     tables.save(&t, "trades")?;
//!     assert_eq!(tables.load(rt, "trades")?.to_string(), t.to_string());
//!
//!     Csv::new().save(&t, db.join("trades.csv"))?;
//!     assert_eq!(Csv::new().load(rt, db.join("trades.csv"))?.nrows(), 2);
//!     # std::fs::remove_dir_all(&db).ok();
//!     Ok(())
//! })
//! # .unwrap();
//! ```
//!
//! A path given to `load` or `save` is `impl AsRef<Path>`, and a root or a
//! symbol file a format keeps, given to `in_db` or `sym`, is
//! `impl Into<PathBuf>`. The core gets each path as its exact bytes.
//! A path with an interior NUL is refused with [`ErrorCode::Domain`], as
//! `std::fs` refuses it: the core opens a path as a C string, which would
//! end at the NUL and name another file.

mod csv;
mod parted;
mod splayed;

pub use csv::Csv;
pub use parted::Parted;
pub use splayed::Splayed;

use crate::error::{Error, ErrorCode, Result};
use crate::value::Value;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

assert_send_sync!(Csv, Splayed, Parted);

/// The symbol file's name, in a splayed table's directory or a database
/// root, as the core writes it (`splay_resolve_sym`, src/ops/system.c).
const SYM_FILE: &str = ".sym";

/// The deepest symbol file in a directory from `<root>/<first component of
/// name>` down to `<root>/<name>`, the root's own left out.
fn own_sym_file(root: &Path, name: &Path) -> Option<PathBuf> {
    let mut dir = root.to_path_buf();
    let mut found = None;
    for c in name.components() {
        if let Component::Normal(part) = c {
            dir.push(part);
            let sym = dir.join(SYM_FILE);
            if sym.exists() {
                found = Some(sym);
            }
        }
    }
    found
}

/// The longest path the core's splayed and parted builtins hold:
/// `char dir[1024]` and `char path[1024]` with the NUL (src/ops/system.c,
/// src/store/splay.c).
const CORE_PATH_MAX: usize = 1023;

/// Refuse, with [`ErrorCode::Range`], a path the core would misreport or
/// drop: empty, or past [`CORE_PATH_MAX`] bytes, or past it once the core
/// adds `room` bytes after it. The core drops a trailing `/` before it
/// appends, so those bytes are not counted against `room`. `call` and
/// `what` name the call and the path in the refusal.
fn check_path(call: &str, what: &str, path: &Path, room: usize) -> Result<()> {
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
            format!(" with the {room} bytes the core adds after it")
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
/// exactly: a path is bytes on the targets the crate builds for. A path
/// with an interior NUL is [`ErrorCode::Domain`], for the reason the
/// module's docs give.
fn path_atom(path: &Path) -> Result<Value> {
    let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| {
        let shown = path.as_os_str().as_bytes().escape_ascii();
        Error::nul(format!("path {shown} contains NUL"), e)
    })?;
    Value::string_bytes(c.as_bytes())
}
