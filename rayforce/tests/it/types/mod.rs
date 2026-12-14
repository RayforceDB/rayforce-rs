//! A value's `Type`, the null predicate, identity and printing; narrowing a
//! value of unknown kind to a typed handle, and widening it back.

mod containers;
mod elements;
mod failed_write;
mod lambda;
mod scalars;
mod serialization;
mod table;

use crate::common::sym_count;
use rayforce::text::sym;
use rayforce::types::{
    Any, Date, Dict, Elem, Guid, Lambda, List, Str, Sym, Table, Time, Timespan, Timestamp, Type,
    Vector, WithCapacity, B8, F32, F64, I16, I32, I64, U8,
};
use rayforce::{ErrorCode, Runtime, Value};

/// Every element type, with the core's spelling of its atom and its vector.
const ELEMS: [(Elem, &str, &str); 14] = [
    (Elem::B8, "b8", "B8"),
    (Elem::U8, "u8", "U8"),
    (Elem::I16, "i16", "I16"),
    (Elem::I32, "i32", "I32"),
    (Elem::I64, "i64", "I64"),
    (Elem::F32, "f32", "F32"),
    (Elem::F64, "f64", "F64"),
    (Elem::Date, "date", "DATE"),
    (Elem::Time, "time", "TIME"),
    (Elem::Timestamp, "timestamp", "TIMESTAMP"),
    (Elem::Timespan, "timespan", "TIMESPAN"),
    (Elem::Guid, "guid", "GUID"),
    (Elem::Sym, "sym", "SYM"),
    (Elem::Str, "str", "STR"),
];

/// An empty vector of `elem`, widened; none for an element type this file
/// does not know.
fn empty_vec(elem: Elem) -> Option<Value> {
    fn of<E: rayforce::types::VecElem>() -> Value {
        Value::<Vector<E>>::with_capacity(0).into_any()
    }
    Some(match elem {
        Elem::B8 => of::<B8>(),
        Elem::U8 => of::<U8>(),
        Elem::I16 => of::<I16>(),
        Elem::I32 => of::<I32>(),
        Elem::I64 => of::<I64>(),
        Elem::F32 => of::<F32>(),
        Elem::F64 => of::<F64>(),
        Elem::Date => of::<Date>(),
        Elem::Time => of::<Time>(),
        Elem::Timestamp => of::<Timestamp>(),
        Elem::Timespan => of::<Timespan>(),
        Elem::Guid => of::<Guid>(),
        Elem::Sym => of::<Sym>(),
        Elem::Str => of::<Str>(),
        _ => return None,
    })
}

/// What the core's `type` builtin reports for `v`.
fn core_type(rt: &Runtime, v: &Value) -> rayforce::Result<String> {
    rt.set_global("tyv", v)?;
    String::try_from(&rt.eval("(type tyv)")?)
}

#[test]
fn an_atom_and_a_vector_of_each_element_type_print_as_the_core_names_them() {
    Runtime::scope(|rt| {
        for (elem, atom, vector) in ELEMS {
            let a = Value::typed_null(elem)?;
            assert_eq!(a.ty(), Type::Atom(elem));
            assert_eq!(a.ty().to_string(), atom);
            assert_eq!(core_type(rt, &a)?, atom);

            let v = empty_vec(elem).expect("a marker for every element type");
            assert_eq!(v.ty(), Type::Vector(elem));
            assert_eq!(v.ty().to_string(), vector);
            assert_eq!(core_type(rt, &v)?, vector);
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn containers_null_and_a_builtin_print_as_the_core_names_them() {
    Runtime::scope(|rt| {
        let cases = [
            ("(list 1 'a)", Type::List, "LIST"),
            ("(dict [a b] (list 1 2))", Type::Dict, "DICT"),
            ("(table [a] (list [1 2]))", Type::Table, "TABLE"),
            ("(fn [x] x)", Type::Lambda, "LAMBDA"),
        ];
        for (src, ty, name) in cases {
            let v = rt.eval(src)?;
            assert_eq!(v.ty(), ty, "{src}");
            assert_eq!(v.ty().to_string(), name, "{src}");
            assert_eq!(core_type(rt, &v)?, name, "{src}");
        }

        let null = Value::null();
        assert_eq!(null.ty(), Type::Null);
        assert_eq!(null.ty().to_string(), "null");
        assert_eq!(core_type(rt, &null)?, "null");

        // A builtin is no kind the crate models; the core names it, `Type` cannot.
        let plus = rt.eval("+")?;
        assert_eq!(core_type(rt, &plus)?, "BINARY");
        assert_eq!(plus.ty(), Type::Other);
        assert_eq!(plus.ty().to_string(), "?");
        Ok(())
    })
    .unwrap();
}

#[test]
fn is_null_holds_for_the_singleton_and_every_typed_null_atom() {
    Runtime::scope(|_rt| {
        assert!(Value::null().is_null());
        for (elem, ..) in ELEMS {
            assert!(Value::typed_null(elem)?.is_null(), "{elem:?}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_default_value_is_the_untyped_null() {
    let v = Value::default();
    assert!(v.is_null());
    assert_eq!(v.ty(), Type::Null);
}

#[test]
fn is_null_is_false_for_a_value_and_for_every_container() {
    Runtime::scope(|rt| {
        assert!(!Value::try_from(0)?.is_null());
        // A vector holding a null is not itself one.
        let holes = Value::<Vector<I64>>::from([I64::try_from(1)?, I64::NULL]);
        assert_eq!(holes.get(1).unwrap().get(), None);
        assert!(!holes.is_null());
        for src in [
            "(list)",
            "(dict [a] (list 1))",
            "(table [a] (list [1]))",
            "[]",
        ] {
            assert!(!rt.eval(src)?.is_null(), "{src}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn ptr_eq_tells_a_clone_from_an_equal_value() {
    Runtime::scope(|_rt| {
        let a = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let b = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        assert!(Value::ptr_eq(&a, &a.clone()));
        assert!(!Value::ptr_eq(&a, &b));
        assert!(Value::ptr_eq(&Value::null(), &Value::null()));
        Ok(())
    })
    .unwrap();
}

#[test]
fn display_writes_the_cores_text() {
    Runtime::scope(|rt| {
        assert_eq!(rt.eval("(+ 1 1)")?.to_string(), "2");
        assert_eq!(
            Value::<Vector<I64>>::try_from([1i64, 2, 3])?.to_string(),
            "[1 2 3]"
        );
        assert_eq!(Value::null().to_string(), "null");
        Ok(())
    })
    .unwrap();
}

#[test]
fn debug_names_the_handle_the_type_the_length_and_the_text() {
    Runtime::scope(|rt| {
        assert_eq!(format!("{:?}", Value::try_from(7)?), r#"Value(i64, "7")"#);
        assert_eq!(
            format!("{:?}", Value::<Vector<I64>>::try_from([1i64, 2, 3])?),
            r#"Value<Vector<I64>>(I64, len 3, "[1 2 3]")"#
        );
        assert_eq!(format!("{:?}", Value::null()), r#"Value(null, "null")"#);
        let list = Value::<List>::try_from([Value::try_from(1)?])?;
        assert!(format!("{list:?}").starts_with("Value<List>(LIST, len 1, "));
        let t: Value<Table> = rt.eval("(table [a] (list [1 2]))")?.try_into()?;
        assert!(format!("{t:?}").starts_with("Value<Table>(TABLE, len 2, "));
        let d: Value<Dict> = rt.eval("(dict [a b] (list 1 2))")?.try_into()?;
        assert!(format!("{d:?}").starts_with("Value<Dict>(DICT, len 2, "));
        Ok(())
    })
    .unwrap();
}

#[test]
fn debug_of_a_large_table_stays_short() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt
            .eval("(table [a b] (list (til 1000000) (til 1000000)))")?
            .try_into()?;
        let text = format!("{t:?}");
        assert!(
            text.starts_with("Value<Table>(TABLE, len 1000000, "),
            "{text}"
        );
        assert!(text.chars().count() < 200, "{} chars", text.chars().count());
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_value_narrows_to_its_own_kind() {
    Runtime::scope(|rt| {
        let table: Value<Table> = rt.eval("(table [a] (list [1 2]))")?.try_into()?;
        assert_eq!(table.nrows(), 2);
        let dict: Value<Dict> = rt.eval("(dict [a b] (list 1 2))")?.try_into()?;
        assert_eq!(dict.len(), 2);
        let list: Value<List> = rt.eval("(list 1 'a)")?.try_into()?;
        assert_eq!(list.len(), 2);
        let lambda: Value<Lambda> = rt.eval("(fn [x] x)")?.try_into()?;
        assert_eq!(lambda.ty(), Type::Lambda);
        let ints: Value<Vector<I64>> = rt.eval("[1 2 3]")?.try_into()?;
        assert_eq!(
            ints.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        let syms: Value<Vector<Sym>> = rt.eval("[a b]")?.try_into()?;
        assert_eq!(syms.len(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_narrowing_to_another_kind_names_what_it_expected_and_found() {
    Runtime::scope(|rt| {
        let cases: [(&str, Narrow, &str); 6] = [
            (
                "(dict [a] (list 1))",
                |v| Value::<Table>::try_from(v).map(drop),
                "expected TABLE, found DICT",
            ),
            (
                "(table [a] (list [1]))",
                |v| Value::<Dict>::try_from(v).map(drop),
                "expected DICT, found TABLE",
            ),
            (
                "[1 2]",
                |v| Value::<List>::try_from(v).map(drop),
                "expected LIST, found I64",
            ),
            (
                "(list 1)",
                |v| Value::<Lambda>::try_from(v).map(drop),
                "expected LAMBDA, found LIST",
            ),
            (
                "'x",
                |v| Value::<Vector<I64>>::try_from(v).map(drop),
                "expected I64, found sym",
            ),
            (
                "[1.5]",
                |v| Value::<Vector<I64>>::try_from(v).map(drop),
                "expected I64, found F64",
            ),
        ];
        for (src, narrow, msg) in cases {
            let err = narrow(rt.eval(src)?).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Type, "{src}: {err}");
            assert_eq!(err.to_string(), format!("type: {msg}"), "{src}");
            // the borrowed form refuses the same way
        }
        let x = rt.eval("'x")?;
        let err = <&Value<Vector<I64>>>::try_from(&x).unwrap_err();
        assert_eq!(err.to_string(), "type: expected I64, found sym");
        Ok(())
    })
    .unwrap();
}

#[test]
fn downcast_ref_hits_its_kind_and_misses_every_other() {
    Runtime::scope(|rt| {
        let t = rt.eval("(table [a] (list [1 2]))")?;
        assert_eq!(
            t.downcast_ref::<Table>().map(Value::<Table>::nrows),
            Some(2)
        );
        assert!(t.downcast_ref::<Dict>().is_none());
        assert!(t.downcast_ref::<List>().is_none());
        assert!(t.downcast_ref::<Vector<I64>>().is_none());

        let v = rt.eval("[1 2 3]")?;
        assert_eq!(
            v.downcast_ref::<Vector<I64>>()
                .map(|v| v.iter().map(I64::get).collect::<Vec<_>>()),
            Some(vec![Some(1), Some(2), Some(3)])
        );
        assert!(v.downcast_ref::<Vector<I32>>().is_none());
        assert!(v.downcast_ref::<List>().is_none());

        let l = rt.eval("(list 1 'a)")?;
        assert!(l.downcast_ref::<List>().is_some());
        assert!(l.downcast_ref::<Vector<I64>>().is_none());
        let f = rt.eval("(fn [x] x)")?;
        assert!(f.downcast_ref::<Lambda>().is_some());
        assert!(f.downcast_ref::<Table>().is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_typed_handle_widens_back_to_the_same_object() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<I64>>::try_from([1i64, 2])?;
        let by_ref: &Value = v.as_any();
        assert!(Value::ptr_eq(by_ref, &v.clone().into_any()));
        let cloned = Value::from(&v);
        assert!(Value::ptr_eq(&cloned, by_ref));
        let into: Value = v.clone().into();
        assert!(Value::ptr_eq(&into, by_ref));
        let any: Value<Any> = v.into_any();
        assert!(Value::ptr_eq(&any, &into));
        assert_eq!(any.ty(), Type::Vector(Elem::I64));
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_null_singleton_is_no_kind() {
    Runtime::scope(|_rt| {
        let null = Value::null();
        assert_eq!(null.ty(), Type::Null);
        assert!(null.downcast_ref::<Table>().is_none());
        assert!(null.downcast_ref::<Dict>().is_none());
        assert!(null.downcast_ref::<List>().is_none());
        assert!(null.downcast_ref::<Lambda>().is_none());
        assert!(null.downcast_ref::<Vector<I64>>().is_none());
        assert!(null.downcast_ref::<Vector<Sym>>().is_none());
        assert!(null.downcast_ref::<rayforce::q::KeyedTable>().is_none());
        let err = Value::<Table>::try_from(Value::null()).unwrap_err();
        assert_eq!(err.to_string(), "type: expected TABLE, found null");
        let err = Value::<Vector<I64>>::try_from(Value::null()).unwrap_err();
        assert_eq!(err.to_string(), "type: expected I64, found null");
        // Read as an atom of any type, it is `None`, and a plain read fails.
        assert_eq!(Option::<bool>::try_from(&null)?, None);
        assert_eq!(Option::<u8>::try_from(&null)?, None);
        assert_eq!(Option::<i16>::try_from(&null)?, None);
        assert_eq!(Option::<i32>::try_from(&null)?, None);
        assert_eq!(Option::<i64>::try_from(&null)?, None);
        assert_eq!(Option::<f32>::try_from(&null)?, None);
        assert_eq!(Option::<f64>::try_from(&null)?, None);
        let err = i64::try_from(&null).unwrap_err();
        assert_eq!(err.to_string(), "type: expected i64, found null");
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_empty_untyped_list_narrows_to_an_empty_vector_only_when_owned() {
    Runtime::scope(|rt| {
        let empty = rt.eval("(list)")?;
        assert_eq!(empty.ty(), Type::List);
        let err = <&Value<Vector<I64>>>::try_from(&empty).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        assert!(empty.downcast_ref::<Vector<I64>>().is_none());
        let held = empty.clone();
        let v: Value<Vector<I64>> = empty.try_into()?;
        assert_eq!(v.ty(), Type::Vector(Elem::I64));
        assert!(v.is_empty());
        // a new object, not the list another holder sees
        assert!(!Value::ptr_eq(v.as_any(), &held));
        // a list that holds something is no vector
        let err = Value::<Vector<I64>>::try_from(rt.eval("(list 1)")?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_dict_lookup_miss_is_none() {
    Runtime::scope(|rt| {
        let d: Value<Dict> = rt.eval("(dict [a b] (list 1 2))")?.try_into()?;
        assert_eq!(
            d.get(&Value::try_from(sym("a"))?)?
                .map(|v| i64::try_from(&v))
                .transpose()?,
            Some(1)
        );
        assert!(d.get(&Value::try_from(sym("zz_missing"))?)?.is_none());
        Ok(())
    })
    .unwrap();
}

/// A narrowing of a value of unknown kind, its result dropped.
type Narrow = fn(Value) -> rayforce::Result<()>;

#[test]
fn a_column_lookup_miss_is_a_name_error_and_interns_nothing() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [a] (list [1 2]))")?.try_into()?;
        let hit: Value<Vector<I64>> = t.column("a")?.try_into()?;
        assert_eq!(
            hit.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2)]
        );
        // The first `.sys.mem` interns its own key names; the second reads a
        // count that reading does not change.
        sym_count(rt)?;
        let before = sym_count(rt)?;
        assert_eq!(sym_count(rt)?, before, "reading the count changed it");
        let err = t.column("never_interned_column_name").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Name, "{err}");
        assert_eq!(
            err.to_string(),
            "name: column not found: never_interned_column_name"
        );
        assert_eq!(sym_count(rt)?, before, "the miss interned its name");
        // the control: a new name the engine sees does move the count
        rt.eval("'interned_by_the_control")?;
        assert_eq!(sym_count(rt)?, before + 1, "the count missed an intern");
        Ok(())
    })
    .unwrap();
}
