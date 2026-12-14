//! Phase 1: runtime lifecycle, eval, and Value basics.
//!
//! These run serialized (`RUST_TEST_THREADS=1`); each test opens its own
//! `Runtime::scope`, which also exercises create → destroy → recreate within one
//! process — the property the whole test suite relies on.

mod env;
mod error;
mod lifecycle;
mod soundness;

use crate::support;

use rayforce::types::{Elem, Type, Vector, B8, F64, I64};
use rayforce::{ErrorCode, Result, Runtime, Value};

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
    // A nested scope is a bug, never worth a retry.
    assert_eq!(err.code(), ErrorCode::Other, "{err}");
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
        let err = rt.set_global(".sys.x", 1).unwrap_err();
        // The same refusal `(set .sys.x 1)` gets from eval.
        assert_eq!(err.code(), ErrorCode::Reserved, "{err}");
        assert_eq!(err.code().as_str(), "reserve");
        assert!(err.to_string().contains(".sys.x"), "{err}");
        Ok(())
    })
    .unwrap();
}

struct Id;
impl rayforce::env::UnaryFn for Id {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        Ok(arg)
    }
}

struct Ids;
impl rayforce::env::VaryFn for Ids {
    fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
        Ok(args.first().cloned().unwrap_or_else(Value::null))
    }
}

/// One rule for a global's name, whichever call writes or reads it: the
/// empty name is refused with `domain` by all four, and a name under `.`,
/// the system namespaces, with `reserve` by the three that write.
#[test]
fn every_global_call_takes_the_same_names() {
    Runtime::scope(|rt| {
        let empty = [
            rt.bind_unary::<Id>("").unwrap_err(),
            rt.bind_vary::<Ids>("").unwrap_err(),
            rt.set_global("", 1).unwrap_err(),
            rt.get_global("").unwrap_err(),
        ];
        for err in &empty {
            assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        }
        let reserved = [
            rt.bind_unary::<Id>(".mine").unwrap_err(),
            rt.bind_vary::<Ids>(".mine").unwrap_err(),
            rt.set_global(".mine", 1).unwrap_err(),
        ];
        for err in &reserved {
            assert_eq!(err.code(), ErrorCode::Reserved, "{err}");
            assert!(err.to_string().contains(".mine"), "{err}");
        }
        assert_eq!(rt.get_global(".mine").unwrap_err().code(), ErrorCode::Name);
        // The five connection hooks are the core's exception, for all three.
        rt.set_global(".ipc.on.open", rt.eval("(fn [h] h)")?)?;
        rt.bind_unary::<Id>(".ipc.on.close")?;
        rt.bind_vary::<Ids>(".ipc.on.async")?;
        Ok(())
    })
    .unwrap();
}

/// An unbound name is refused with `name`, as the engine refuses it in an
/// expression; once set, the global reads and types with `try_into`.
#[test]
fn an_unbound_global_is_a_name_error_until_it_is_set() {
    Runtime::scope(|rt| {
        let err = rt.get_global("unbound_xyz").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Name, "{err}");
        assert_eq!(err.to_string(), "name: global not found: unbound_xyz");
        rt.set_global("unbound_xyz", 7)?;
        let bound: i64 = rt.get_global("unbound_xyz")?.try_into()?;
        assert_eq!(bound, 7);
        Ok(())
    })
    .unwrap();
}

/// What `set_global` stored for `arg`, read back.
fn stored(rt: &Runtime, arg: impl TryInto<Value, Error: Into<rayforce::Error>>) -> Result<Value> {
    rt.set_global("arg_x", arg)?;
    rt.get_global("arg_x")
}

#[test]
#[expect(
    clippy::needless_borrows_for_generic_args,
    reason = "the borrowed forms are what this test passes"
)]
fn set_global_takes_a_value_in_every_accepted_form() {
    Runtime::scope(|rt| {
        let typed = Value::<Vector<I64>>::try_from(vec![1, 2, 3])?;
        assert_eq!(stored(rt, &typed)?.to_string(), "[1 2 3]");
        assert_eq!(stored(rt, typed)?.to_string(), "[1 2 3]");
        let any = rt.eval("'a")?;
        assert_eq!(stored(rt, &any)?.ty(), Type::Atom(Elem::Sym));
        assert_eq!(stored(rt, any)?.ty(), Type::Atom(Elem::Sym));

        assert_eq!(stored(rt, true)?.ty(), Type::Atom(Elem::B8));
        assert_eq!(stored(rt, 4.5)?.ty(), Type::Atom(Elem::F64));

        let xs = vec![1i64, 2, 3];
        for v in [
            stored(rt, vec![1, 2, 3])?,
            stored(rt, [1, 2, 3])?,
            stored(rt, &[1, 2, 3])?,
            stored(rt, &xs)?,
            stored(rt, &xs[..])?,
        ] {
            assert_eq!(v.ty(), Type::Vector(Elem::I64));
            assert_eq!(v.to_string(), "[1 2 3]");
        }
        let fs = vec![1.5, 2.5];
        for v in [
            stored(rt, vec![1.5, 2.5])?,
            stored(rt, [1.5, 2.5])?,
            stored(rt, &[1.5, 2.5])?,
            stored(rt, &fs)?,
            stored(rt, &fs[..])?,
        ] {
            assert_eq!(v.ty(), Type::Vector(Elem::F64));
        }
        let bs = vec![true, false];
        for v in [
            stored(rt, vec![true, false])?,
            stored(rt, [true, false])?,
            stored(rt, &[true, false])?,
            stored(rt, &bs)?,
            stored(rt, &bs[..])?,
        ] {
            assert_eq!(v.ty(), Type::Vector(Elem::B8));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_bulk_argument_holding_a_reserved_value_is_refused_by_index() {
    Runtime::scope(|rt| {
        let err = rt.set_global("arg_x", vec![1, i64::MIN]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert_eq!(
            err.to_string(),
            "range: i64::MIN at index 1 is the core's I64 null; write I64::NULL to store a null"
        );
        let err = rt.set_global("arg_x", &[f64::NAN][..]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "range: NaN at index 0 is the core's F64 null; write F64::NULL to store a null"
        );
        assert_eq!(rt.get_global("arg_x").unwrap_err().code(), ErrorCode::Name);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_typed_vector_builds_from_native_data_by_naming_its_kind() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<F64>>::try_from(vec![1.0, 2.0])?;
        assert_eq!(
            v.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(1.0), Some(2.0)]
        );
        let v = Value::<Vector<I64>>::try_from(&[1, 2, 3][..])?;
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        let v = Value::<Vector<B8>>::from([true, false]);
        assert_eq!(
            v.iter().map(B8::get).collect::<Vec<_>>(),
            [Some(true), Some(false)]
        );
        let err = Value::<Vector<I64>>::try_from([0, i64::MIN]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        Ok(())
    })
    .unwrap();
}
