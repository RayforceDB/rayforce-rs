//! The rule the build script removes a stale file by, `build/stale.rs`.

#[path = "../build/stale.rs"]
mod stale;

use std::fs;
use std::panic;
use std::path::{Path, PathBuf};

use stale::remove_stale;

/// A fresh, empty directory for one test.
fn fixture(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("stale")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A file a clean build never made, or one already removed, is not there to
/// leave behind.
#[test]
fn a_file_already_gone_is_no_failure() {
    remove_stale(&fixture("gone").join("librayforce.a"));
}

/// A path that stays, here a directory, which `remove_file` refuses
/// (PermissionDenied on macOS, IsADirectory on Linux), would build into the
/// library, so the build stops and names it.
#[test]
fn a_file_that_cannot_be_removed_stops_the_build_naming_it() {
    let path = fixture("stays").join("librayforce.a");
    fs::create_dir(&path).unwrap();
    let panic = panic::catch_unwind(|| remove_stale(&path)).unwrap_err();
    let message = panic.downcast_ref::<String>().unwrap();
    assert!(
        message.starts_with(&format!("failed to remove {}: ", path.display())),
        "{message}"
    );
}
