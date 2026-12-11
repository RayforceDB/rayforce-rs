//! The `RAY_VERSION_*` definitions the core's Makefile compiles with, asked of
//! `make` and turned into `#define` lines: the rule stays the Makefile's alone,
//! so the bindings cannot drift from the version the library was compiled with
//! when a core changes it.
//!
//! The build script and `tests/version_probe.rs` both include this file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The make goal that writes the answer.
pub const GOAL: &str = "ray-version-defs";

/// The environment variable that names the answer file to the goal's recipe.
const ANSWER_ENV: &str = "RAY_VERSION_DEFS";

/// A `make` command armed to answer the version it compiles with.
///
/// The probe writes the answer to a file, not to stdout: make's stdout also
/// carries whatever MAKEFLAGS asks of it, such as `--debug`'s trace.
pub struct VersionProbe {
    answer: PathBuf,
}

impl VersionProbe {
    /// Arm `make` to run in `core` and also make [`GOAL`], which writes the
    /// `-DRAY_VERSION_*` arguments in the Makefile's `DEFS` to a file in `dir`.
    /// The probe's makefile goes in `dir` too.
    ///
    /// The command reads the makefile make would read in `core` with none
    /// named, then the probe's, so the answer is the version the command's
    /// other goals compile with.
    pub fn arm(make: &mut Command, core: &Path, dir: &Path) -> Self {
        let probe = dir.join(format!("{GOAL}.mk"));
        fs::write(
            &probe,
            format!(
                ".PHONY: {GOAL}\n\
                 {GOAL}:\n\
                 \t@printf '%s\\n' $(filter -DRAY_VERSION_%,$(DEFS)) > \"$${ANSWER_ENV}\"\n"
            ),
        )
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", probe.display()));
        let answer = dir.join(GOAL);
        // A file an earlier build left would answer for a run that wrote none.
        if let Err(e) = fs::remove_file(&answer) {
            assert!(
                e.kind() == io::ErrorKind::NotFound,
                "failed to remove {}: {e}",
                answer.display()
            );
        }
        make.current_dir(core)
            .env(ANSWER_ENV, &answer)
            .args(["-f", makefile(core), "-f"])
            .arg(&probe)
            .arg(GOAL);
        Self { answer }
    }

    /// The answer, one `#define` line per argument, once `make` succeeded.
    ///
    /// Panics where the answer would bind no constant, or 0.0.0 against a
    /// library at its version: no answer file, no `-DRAY_VERSION_*` in it, an
    /// argument that is not `-DX=Y`, or an empty value.
    pub fn defines(&self) -> String {
        let defs = fs::read_to_string(&self.answer)
            .unwrap_or_else(|e| panic!("`make {GOAL}` wrote no {}: {e}", self.answer.display()));
        // One argument per line, as the compiler receives it. A core that
        // passes none in DEFS defines its version where the probe cannot see
        // it, and the bindings would read 0.0.0 against a library that
        // reports its version.
        assert!(
            !defs.trim().is_empty(),
            "the core's Makefile passes no -DRAY_VERSION_* in DEFS"
        );
        defs.lines()
            .map(|def| {
                let (name, value) = def
                    .strip_prefix("-D")
                    .and_then(|def| def.split_once('='))
                    .unwrap_or_else(|| panic!("`{def}` is no -DX=Y argument"));
                // `#define X` with nothing after it is no constant to bindgen.
                assert!(
                    !value.is_empty(),
                    "`{def}` has no value, as `RAY_VERSION=` on make's command line \
                     or in MAKEFLAGS leaves it"
                );
                format!("#define {name} {value}\n")
            })
            .collect()
    }
}

/// The makefile make reads in `core` when none is named: the first of
/// `GNUmakefile`, `makefile` and `Makefile` there. Naming it keeps a
/// checkout's GNUmakefile in force, as a plain `make lib` reads it.
fn makefile(core: &Path) -> &'static str {
    ["GNUmakefile", "makefile", "Makefile"]
        .into_iter()
        .find(|name| core.join(name).is_file())
        // None there: make names the missing file in its error.
        .unwrap_or("Makefile")
}
