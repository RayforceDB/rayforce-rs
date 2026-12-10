//! A value's `Type`, the null predicate, identity and printing.

use rayforce::{Elem, Runtime, Type, Value};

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

/// What the core's `type` builtin reports for `v`.
fn core_type(rt: &Runtime, v: &Value) -> rayforce::Result<String> {
    rt.set_global("tyv", v)?;
    rt.eval("(type tyv)")?.as_sym()
}

#[test]
fn an_atom_and_a_vector_of_each_element_type_print_as_the_core_names_them() {
    Runtime::scope(|rt| {
        for (elem, atom, vector) in ELEMS {
            let a = Value::typed_null(elem)?;
            assert_eq!(a.ty(), Type::Atom(elem));
            assert_eq!(a.ty().to_string(), atom);
            assert_eq!(core_type(rt, &a)?, atom);

            let v = Value::empty_vec(elem, 0);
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
fn is_null_is_false_for_a_value_and_for_every_container() {
    Runtime::scope(|rt| {
        assert!(!Value::i64(0).is_null());
        // A vector holding a null is not itself one.
        let holes = Value::vec(&[1i64, i64::MIN]);
        assert!(holes.is_null_at(1));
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
        let a = Value::vec(&[1i64, 2, 3]);
        let b = Value::vec(&[1i64, 2, 3]);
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
        assert_eq!(Value::vec(&[1i64, 2, 3]).to_string(), "[1 2 3]");
        assert_eq!(Value::null().to_string(), "null");
        assert_eq!(format!("{:?}", Value::i64(7)), "Value(type=i64, 7)");
        Ok(())
    })
    .unwrap();
}
