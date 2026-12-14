//! The version probe the build script runs, against real `make`. Each test
//! arms a `make` command as build.rs does, in a fresh core directory of its
//! own, and makes the probe's goal alone: no core is compiled.
//!
//! Where the core's version rule matters, the core is a copy of the vendored
//! core's own Makefile. Each test sets `RAY_VERSION`, or the copy would read
//! the newest tag of the repository around it.

#[path = "../build/stale.rs"]
mod stale;
#[path = "../build/version_probe.rs"]
mod version_probe;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use version_probe::{VersionProbe, GOAL};

const CORE_MAKEFILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/vendor/rayforce/Makefile");

/// A fresh directory for one test: `core/` holding `files`, and an empty
/// `out/` for the probe, as build.rs uses OUT_DIR.
fn fixture(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("version_probe")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(dir.join("core")).unwrap();
    fs::create_dir_all(dir.join("out")).unwrap();
    for (name, text) in files {
        fs::write(dir.join("core").join(name), text).unwrap();
    }
    dir
}

fn core_makefile() -> String {
    fs::read_to_string(CORE_MAKEFILE).unwrap()
}

/// The probe's answer in `dir`'s core. MAKEFLAGS and `RAY_VERSION` start
/// unset; `setup` adds the test's own environment and arguments.
fn answer(dir: &Path, setup: impl FnOnce(&mut Command)) -> String {
    let mut make = Command::new("make");
    make.env_remove("MAKEFLAGS")
        .env_remove("MFLAGS")
        .env_remove("RAY_VERSION");
    setup(&mut make);
    let probe = VersionProbe::arm(&mut make, &dir.join("core"), &dir.join("out"));
    let out = make.output().unwrap();
    assert!(
        out.status.success(),
        "`make {GOAL}` failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    probe.defines()
}

/// `--debug` puts make's trace on its stdout, which the answer does not
/// pass through.
#[test]
fn a_make_trace_leaves_the_answer_alone() {
    let dir = fixture("make_trace", &[("Makefile", &core_makefile())]);
    let defines = answer(&dir, |make| {
        make.env("MAKEFLAGS", "--debug=b").arg("RAY_VERSION=3.5.0");
    });
    assert_eq!(
        defines,
        "#define RAY_VERSION_MAJOR 3\n\
         #define RAY_VERSION_MINOR 5\n\
         #define RAY_VERSION_PATCH 0\n"
    );
}

/// The core reads a set but empty `RAY_VERSION` in the environment as 0.0.0.
#[test]
fn an_empty_version_in_the_environment_is_zero() {
    let dir = fixture("empty_env_version", &[("Makefile", &core_makefile())]);
    let defines = answer(&dir, |make| {
        make.env("RAY_VERSION", "");
    });
    assert_eq!(
        defines,
        "#define RAY_VERSION_MAJOR 0\n\
         #define RAY_VERSION_MINOR 0\n\
         #define RAY_VERSION_PATCH 0\n"
    );
}

/// A GNUmakefile in the core is the makefile `make lib` reads, so the probe
/// reads it too.
#[test]
fn a_gnumakefile_sets_the_version() {
    let dir = fixture(
        "gnumakefile",
        &[
            ("Makefile", &core_makefile()),
            ("GNUmakefile", "RAY_VERSION := 9.9.9\ninclude Makefile\n"),
        ],
    );
    let defines = answer(&dir, |make| {
        make.env("RAY_VERSION", "1.2.3");
    });
    assert_eq!(
        defines,
        "#define RAY_VERSION_MAJOR 9\n\
         #define RAY_VERSION_MINOR 9\n\
         #define RAY_VERSION_PATCH 9\n"
    );
}

/// `RAY_VERSION=` on make's command line, as `make test RAY_VERSION=` passes
/// it on through MAKEFLAGS, beats the core's 0.0.0 fallback and leaves each
/// definition empty, which defines no constant.
#[test]
#[should_panic(expected = "`-DRAY_VERSION_MAJOR=` has no value")]
fn an_empty_version_on_the_command_line_is_refused() {
    let dir = fixture(
        "empty_command_line_version",
        &[("Makefile", &core_makefile())],
    );
    answer(&dir, |make| {
        make.arg("RAY_VERSION=");
    });
}

/// A core that defines its version outside DEFS is refused: the bindings
/// would read 0.0.0 against a library at its version.
#[test]
#[should_panic(expected = "the core's Makefile passes no -DRAY_VERSION_* in DEFS")]
fn a_version_outside_defs_is_refused() {
    let dir = fixture(
        "version_outside_defs",
        &[(
            "Makefile",
            "DEFS = -DRAYFORCE_VERSION=\\\"1.2.3\\\"\n\
             INCLUDES = -DRAY_VERSION_MAJOR=1 -DRAY_VERSION_MINOR=2 -DRAY_VERSION_PATCH=3\n",
        )],
    );
    answer(&dir, |_| {});
}

/// An argument without `=` is refused, naming it: the compiler would read it
/// as 1.
#[test]
#[should_panic(expected = "`-DRAY_VERSION_MAJOR` is no -DX=Y argument")]
fn an_argument_without_a_value_is_refused() {
    let dir = fixture(
        "argument_without_value",
        &[(
            "Makefile",
            "DEFS = -DRAY_VERSION_MAJOR -DRAY_VERSION_MINOR=2 -DRAY_VERSION_PATCH=3\n",
        )],
    );
    answer(&dir, |_| {});
}

/// The answer an earlier run left does not answer for a run that wrote none,
/// here a make that runs no recipe.
#[test]
#[should_panic(expected = "wrote no")]
fn a_run_that_writes_no_answer_is_refused() {
    let dir = fixture("no_answer", &[("Makefile", &core_makefile())]);
    answer(&dir, |make| {
        make.env("RAY_VERSION", "1.2.3");
    });
    answer(&dir, |make| {
        make.env("RAY_VERSION", "1.2.3").env("MAKEFLAGS", "n");
    });
}
