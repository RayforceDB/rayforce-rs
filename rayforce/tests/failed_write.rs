//! A growing write that fails leaves the `Value` as it was.
//!
//! The core's growing writes (`ray_vec_append`, `ray_vec_set`,
//! `ray_list_append`) answer an error and leave their input untouched on a
//! failure: still the caller's, with its reference (core #1862). So a failed
//! `push`, `set` or `list_push` must keep `self`, and release nothing and leak
//! nothing. Only `push` on an atom fails without memory pressure, so it is the
//! one these tests drive; the other failures are an `oom`.

use rayforce::{eval, set_global, Runtime, Value};

/// The reference count of the global `name`, as the core reports it.
fn rc_of(name: &str) -> i64 {
    eval(&format!("(rc {name})")).unwrap().as_i64().unwrap()
}

#[test]
fn a_failed_push_keeps_the_value() {
    Runtime::scope(|_rt| {
        let mut v = Value::i64(5);
        let err = v.push(1i64).unwrap_err();
        assert!(err.to_string().contains("type"), "{err}");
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
        set_global("a", &a)?;
        let before = rc_of("a");
        for _ in 0..1000 {
            let mut b = a.clone();
            assert!(b.push(1i64).is_err());
        }
        assert_eq!(rc_of("a"), before, "each failed push kept a reference");
        Ok(())
    })
    .unwrap();
}
