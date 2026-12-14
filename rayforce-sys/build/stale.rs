//! The one rule for removing a file an earlier build left.
//!
//! The build script, `tests/version_probe.rs` and `tests/stale.rs` include this
//! file; `version_probe.rs` calls it.

use std::fs;
use std::io;
use std::path::Path;

/// Remove `path`, a file an earlier build left, which may be gone already. Any
/// other failure panics naming the path: the file left behind would pass for
/// one this build made.
pub fn remove_stale(path: &Path) {
    if let Err(e) = fs::remove_file(path) {
        assert!(
            e.kind() == io::ErrorKind::NotFound,
            "failed to remove {}: {e}",
            path.display()
        );
    }
}
