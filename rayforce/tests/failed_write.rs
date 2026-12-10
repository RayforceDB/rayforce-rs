//! A growing write that fails leaves the `Value` as it was.
//!
//! The core's growing writes (`ray_vec_append`, `ray_vec_set`,
//! `ray_list_append`) answer an error and leave their input untouched on a
//! failure: still the caller's, with its reference (core #1862). So a failed
//! `push`, `set` or `list_push` must keep `self`, and release nothing and leak
//! nothing. A builder that panics on a failed append releases what it built.
//! Two failures need no memory pressure, `push` on an atom and a string past
//! `u32::MAX` bytes, so they are the ones these tests drive; the others are an
//! `oom`.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod support;

use rayforce::{ErrorCode, Runtime, Value};
use support::panic_message;

#[test]
fn a_failed_push_keeps_the_value() {
    Runtime::scope(|_rt| {
        let mut v = Value::i64(5);
        let err = v.push(1i64).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        assert_eq!(err.code().as_str(), "type");
        assert!(err.to_string().starts_with("type: push"), "{err}");
        assert!(!v.is_null(), "the failed push emptied the value");
        assert_eq!(v.as_i64().unwrap(), 5);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_failed_push_releases_its_reference() {
    Runtime::scope(|_rt| {
        let a = Value::i64(123_456_789);
        let before = a.ref_count();
        for _ in 0..1000 {
            let mut b = a.clone();
            assert!(b.push(1i64).is_err());
        }
        assert_eq!(a.ref_count(), before, "each failed push kept a reference");
        Ok(())
    })
    .unwrap();
}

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
