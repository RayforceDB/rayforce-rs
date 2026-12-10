//! Phase 1: runtime lifecycle, eval, and Value basics.
//!
//! These run serialized (`RUST_TEST_THREADS=1`); each test opens its own
//! `Runtime::scope`, which also exercises create → destroy → recreate within one
//! process — the property the whole test suite relies on.

mod support;

use rayforce::{Elem, ErrorCode, Runtime, Type, Value};

#[test]
fn eval_arithmetic() {
    Runtime::scope(|rt| {
        let v = rt.eval("(+ 1 1)").unwrap();
        assert_eq!(v.to_string(), "2");
        Ok(())
    })
    .unwrap();
}

#[test]
fn recreate_runtime_after_scope() {
    assert!(!support::runtime_on_this_thread());
    Runtime::scope(|rt| {
        assert!(support::runtime_on_this_thread());
        assert_eq!(rt.eval("(* 6 7)").unwrap().to_string(), "42");
        Ok(())
    })
    .unwrap();
    assert!(!support::runtime_on_this_thread());
    // A second runtime in the same process must work (tests depend on this).
    Runtime::scope(|rt| {
        assert_eq!(rt.eval("(- 10 3)").unwrap().to_string(), "7");
        Ok(())
    })
    .unwrap();
}

#[test]
fn only_one_live_runtime() {
    // The core permits one live runtime at a time, so a nested scope must
    // refuse rather than tear the outer one's heap out from under it.
    let err = Runtime::scope(|_rt| match Runtime::scope(|_inner| Ok(())) {
        Ok(()) => panic!("a nested scope must not start a second runtime"),
        Err(e) => Ok(e),
    })
    .unwrap();
    assert!(
        err.to_string().contains("cannot be nested"),
        "expected a nesting error, got: {err}"
    );
}

#[test]
fn eval_error_is_surfaced() {
    Runtime::scope(|rt| {
        let err = rt.eval("(undefined_name_xyz)").unwrap_err();
        // Should be a categorized error, not a panic.
        assert_eq!(err.code(), ErrorCode::Name, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn value_type_inspection() {
    Runtime::scope(|rt| {
        let v = rt.eval("(+ 2 3)").unwrap();
        assert_eq!(v.ty(), Type::Atom(Elem::I64));
        assert!(!v.is_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_global_reports_the_cores_code_for_a_reserved_name() {
    Runtime::scope(|rt| {
        let err = rt
            .set_global(".sys.x", &rayforce::Value::i64(1))
            .unwrap_err();
        // The same refusal `(set .sys.x 1)` gets from eval.
        assert_eq!(err.code(), ErrorCode::Reserved, "{err}");
        assert_eq!(err.code().as_str(), "reserve");
        assert!(err.to_string().contains(".sys.x"), "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_unbound_global_is_none_until_it_is_set() {
    Runtime::scope(|rt| {
        assert!(rt.get_global("unbound_xyz")?.is_none());
        rt.set_global("unbound_xyz", &Value::i64(7))?;
        let bound = rt.get_global("unbound_xyz")?.expect("bound by set_global");
        assert_eq!(bound.as_i64()?, 7);
        Ok(())
    })
    .unwrap();
}
