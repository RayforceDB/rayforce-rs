//! A growing write that fails leaves the `Value` as it was.
//!
//! The core's growing writes (`ray_vec_append`, `ray_vec_set`,
//! `ray_list_append`) answer an error and leave their input untouched on a
//! failure: still the caller's, with its reference (core #1862). So a failed
//! `push`, `set` or a list's `push` must keep `self`, and release nothing and
//! leak nothing. A builder that panics on a failed append releases what it
//! built. A string past `u32::MAX` bytes is the one failure that needs no
//! memory pressure, so it is the one this test drives; the others are an `oom`.
//! (`push` on an atom, which the core refused with `type`, no longer compiles;
//! the install path a failed write takes is unit-tested in `vector.rs`.) A
//! capacity the core cannot allocate panics, as `Vec::with_capacity` does.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod support;

use rayforce::{List, Runtime, Value, Vector, I64};
use support::panic_message;

/// The bytes the core's heap holds, as `.sys.mem` reports them.
fn bytes_allocated(rt: &Runtime) -> i64 {
    rt.eval("(at (.sys.mem) 'bytes-allocated)")
        .unwrap()
        .as_i64()
        .unwrap()
}

#[test]
fn a_builder_that_panics_releases_what_it_built() {
    Runtime::scope(|rt| {
        // A string past u32::MAX bytes is the one append failure that needs
        // no memory pressure: ray_str_vec_append answers `range` before it
        // reads a byte. `vec!` of zeros is calloc, so the 4 GiB are reserved
        // and never touched.
        let huge = vec![0u8; u32::MAX as usize + 1];
        // SAFETY: zero bytes are valid UTF-8.
        let huge = unsafe { std::str::from_utf8_unchecked(&huge) };
        let mut items = vec!["a string long enough to need a pool block"; 1000];
        items.push(huge);

        let before = bytes_allocated(rt);
        let built = std::panic::catch_unwind(|| Value::str_vec(&items));
        let panic = built.expect_err("the append past u32::MAX did not fail");
        let msg = panic_message(&*panic);
        assert!(msg.starts_with("rayforce: Value::str_vec: range"), "{msg}");
        assert_eq!(bytes_allocated(rt), before, "the half-built vector leaked");
        Ok(())
    })
    .unwrap();
}

/// A capacity past what the core can allocate panics as `Vec::with_capacity`
/// does, with the constructor's message, in a debug build as in a release
/// one; it took a negative `i64` capacity before, which also panicked.
#[test]
fn a_capacity_past_the_core_panics_naming_the_allocation() {
    Runtime::scope(|_rt| {
        let vec = std::panic::catch_unwind(|| Value::<Vector<I64>>::with_capacity(usize::MAX));
        let vec = vec.expect_err("usize::MAX of room was allocated");
        let msg = panic_message(&*vec);
        assert!(
            msg.starts_with("rayforce: failed to allocate vector"),
            "{msg}"
        );
        let list = std::panic::catch_unwind(|| Value::<List>::with_capacity(usize::MAX));
        let list = list.expect_err("usize::MAX of room was allocated");
        let msg = panic_message(&*list);
        assert!(
            msg.starts_with("rayforce: failed to allocate list"),
            "{msg}"
        );
        Ok(())
    })
    .unwrap();
}
