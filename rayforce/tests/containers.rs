//! Phase 3: vectors (zero-copy), lists, dicts.

use rayforce::{
    Date, Dict, ErrorCode, Guid, List, Runtime, Sym, Timestamp, Value, Vector, I32, I64,
};

#[test]
fn vector_zero_copy_slice() {
    Runtime::scope(|_rt| {
        let data = [1i64, 2, 3, 4, 5];
        let v = Value::vec(&data);
        assert_eq!(v.len(), 5);
        assert_eq!(v.as_slice(), &data);
        // a vector of another element type is refused
        let err = Value::<Vector<I32>>::try_from(v.into_any()).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        assert_eq!(err.to_string(), "type: expected I32, found I64");
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_all_numeric_types() {
    Runtime::scope(|_rt| {
        assert_eq!(Value::vec(&[1u8, 2, 3]).as_slice(), &[1, 2, 3]);
        assert_eq!(Value::vec(&[-1i16, 0, 1]).as_slice(), &[-1, 0, 1]);
        assert_eq!(Value::vec(&[10i32, 20]).as_slice(), &[10, 20]);
        assert_eq!(Value::vec(&[1.5f32, 2.5]).as_slice(), &[1.5, 2.5]);
        assert_eq!(Value::vec(&[1.0f64, 2.0]).as_slice(), &[1.0, 2.0]);
        assert_eq!(Value::bool_vec(&[true, false, true]).len(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_get_and_iter() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[10i64, 20, 30]);
        assert_eq!(v.get(0).unwrap().as_i64().unwrap(), 10);
        assert_eq!(v.get(2).unwrap().as_i64().unwrap(), 30);
        assert!(v.get(3).is_err());
        let collected: Vec<i64> = v.to_vec().unwrap();
        assert_eq!(collected, vec![10, 20, 30]);
        let via_iter: Vec<i64> = v.iter().map(|r| r.unwrap().as_i64().unwrap()).collect();
        assert_eq!(via_iter, vec![10, 20, 30]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_atom_narrows_to_no_collection() {
    Runtime::scope(|_rt| {
        let atom = Value::try_from(42)?;
        assert!(atom.downcast_ref::<Vector<I64>>().is_none());
        assert!(atom.downcast_ref::<List>().is_none());
        let err = Value::<Vector<I64>>::try_from(atom).unwrap_err();
        assert_eq!(err.to_string(), "type: expected I64, found i64");
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_mutation() {
    Runtime::scope(|_rt| {
        let mut v = Value::vec(&[1i64, 2, 3]);
        v.set(1, 99).unwrap();
        assert_eq!(v.as_slice(), &[1, 99, 3]);
        v.push(4).unwrap();
        assert_eq!(v.as_slice(), &[1, 99, 3, 4]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_slice_and_concat() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[1i64, 2, 3, 4, 5]);
        let sliced = v.slice(1..4).unwrap();
        assert_eq!(sliced.as_slice(), &[2, 3, 4]);
        assert_eq!(v.slice(..).unwrap().as_slice(), &[1, 2, 3, 4, 5]);
        assert_eq!(v.slice(3..=4).unwrap().as_slice(), &[4, 5]);
        assert_eq!(v.slice(..2).unwrap().as_slice(), &[1, 2]);
        assert!(
            v.slice(5..).unwrap().is_empty(),
            "an empty range at the end"
        );
        let a = Value::vec(&[1i64, 2]);
        let b = Value::vec(&[3i64, 4]);
        let joined = a.concat(&b).unwrap();
        assert_eq!(joined.as_slice(), &[1, 2, 3, 4]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_slice_past_the_end_is_a_range_error() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[1i64, 2, 3, 4, 5]);
        for err in [
            v.slice(3..6).unwrap_err(),
            v.slice(..=5).unwrap_err(),
            v.slice(6..).unwrap_err(),
        ] {
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
        }
        assert_eq!(
            v.slice(3..6).unwrap_err().to_string(),
            "range: slice: range ends at 6, past the vector's length 5"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_slice_whose_start_exceeds_its_end_is_a_range_error() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[1i64, 2, 3, 4, 5]);
        #[expect(
            clippy::reversed_empty_ranges,
            reason = "the reversed range is the case under test"
        )]
        let err = v.slice(3..2).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert_eq!(
            err.to_string(),
            "range: slice: range starts at 3 but ends at 2"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_nulls() {
    Runtime::scope(|_rt| {
        // A raw buffer carrying a sentinel is null from construction: the core
        // scans the payload once in ray_vec_from_raw and raises HAS_NULLS.
        let raw = Value::vec(&[1i64, i64::MIN, 3]);
        assert!(raw.is_null_at(1));
        assert!(!raw.is_null_at(0) && !raw.is_null_at(2));
        assert!(raw.get(1).unwrap().is_null());
        assert_eq!(raw.get(2).unwrap().as_i64().unwrap(), 3);
        // The payload itself is untouched.
        assert_eq!(raw.as_slice(), &[1, i64::MIN, 3]);
        assert_eq!(
            raw.to_vec::<Option<i64>>().unwrap(),
            vec![Some(1), None, Some(3)]
        );

        // Explicitly marking an element null is still the supported path.
        let mut v = Value::vec(&[1i64, 2, 3]);
        assert!(!v.is_null_at(1));
        v.set_null(1, true).unwrap();
        assert!(v.is_null_at(1));
        assert!(v.get(1).unwrap().is_null());
        // set_null writes the sentinel; neighbours are untouched.
        assert_eq!(v.as_slice(), &[1, i64::MIN, 3]);
        assert_eq!(v.get(0).unwrap().as_i64().unwrap(), 1);

        // Clearing is a no-op in the core; overwriting the element un-nulls it.
        v.set_null(1, false).unwrap();
        assert!(v.is_null_at(1));
        v.set(1, 2).unwrap();
        assert!(!v.is_null_at(1));
        assert_eq!(v.get(1).unwrap().as_i64().unwrap(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn symbol_and_string_vectors() {
    Runtime::scope(|_rt| {
        let syms = Value::sym_vec(&["aaa", "bbb", "ccc"]);
        assert_eq!(syms.len(), 3);
        assert_eq!(syms.get(1).unwrap().as_sym().unwrap(), "bbb");

        let strs = Value::str_vec(&["hello", "a longer value here", ""]);
        assert_eq!(strs.len(), 3);
        assert_eq!(strs.get(0).unwrap().as_string().unwrap(), "hello");
        assert_eq!(
            strs.get(1).unwrap().as_string().unwrap(),
            "a longer value here"
        );

        // The empty symbol / empty string is the type's in-band null (core
        // 2.6.0): is_null_at reports it, get() still hands back the empty atom
        // so String extraction works and Option<String> sees None.
        let syms = Value::sym_vec(&["a", ""]);
        assert!(!syms.is_null_at(0));
        assert!(syms.is_null_at(1));
        let e = syms.get(1).unwrap();
        assert!(e.is_null());
        assert_eq!(e.as_sym().unwrap(), "");
        assert_eq!(
            syms.to_vec::<String>().unwrap(),
            vec!["a".to_string(), String::new()]
        );
        assert_eq!(
            syms.to_vec::<Option<String>>().unwrap(),
            vec![Some("a".to_string()), None]
        );

        let strs = Value::str_vec(&["hello", ""]);
        assert!(!strs.is_null_at(0));
        assert!(strs.is_null_at(1));
        let e = strs.get(1).unwrap();
        assert!(e.is_null());
        assert_eq!(e.as_string().unwrap(), "");
        assert_eq!(
            strs.to_vec::<String>().unwrap(),
            vec!["hello".to_string(), String::new()]
        );
        assert_eq!(
            strs.to_vec::<Option<String>>().unwrap(),
            vec![Some("hello".to_string()), None]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn list_heterogeneous() {
    Runtime::scope(|_rt| {
        let items = [Value::try_from(42)?, Value::sym("x"), Value::try_from(3.5)?];
        let l = Value::<List>::try_from(&items[..])?;
        assert_eq!(l.len(), 3);
        assert_eq!(l.get(0).unwrap().as_i64().unwrap(), 42);
        assert_eq!(l.get(1).unwrap().as_sym().unwrap(), "x");
        assert_eq!(l.get(2).unwrap().as_f64().unwrap(), 3.5);

        // source values keep their own reference (list retained them)
        assert_eq!(items[0].as_i64().unwrap(), 42);
        Ok(())
    })
    .unwrap();
}

#[test]
fn list_push() {
    Runtime::scope(|_rt| {
        let mut l = Value::<List>::with_capacity(2);
        l.push(Value::try_from(1)?).unwrap();
        l.push(Value::sym("two")).unwrap();
        // a typed handle goes in as it is
        l.push(Value::vec(&[3i64])).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l.get(1).unwrap().as_sym().unwrap(), "two");
        let third: Value<Vector<I64>> = l.get(2)?.try_into()?;
        assert_eq!(third.as_slice(), &[3]);
        Ok(())
    })
    .unwrap();
}

// The core answers `domain` for keys and values of different lengths, and
// Value::dict panicked on it.
#[test]
fn dict_with_a_count_mismatch_is_a_domain_error() {
    Runtime::scope(|_rt| {
        let err = Value::dict(Value::vec(&[1i64, 2, 3]), Value::vec(&[1i64, 2])).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let err = Value::dict(Value::try_from(1)?, Value::vec(&[1i64])).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let d = Value::dict(Value::vec(&[1i64, 2]), Value::vec(&[1i64, 2]))?;
        assert_eq!(d.len(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn dict_construction_and_lookup() {
    Runtime::scope(|_rt| {
        let keys = Value::sym_vec(&["a", "b", "c"]);
        let vals = Value::vec(&[1i64, 2, 3]);
        let d = Value::dict(keys, vals).unwrap();
        assert_eq!(d.len(), 3);
        let keys: Value<Vector<Sym>> = d.keys().try_into()?;
        assert_eq!(keys.get(0).unwrap().as_sym().unwrap(), "a");
        let values: Value<Vector<I64>> = d.values().try_into()?;
        assert_eq!(values.as_slice(), &[1, 2, 3]);

        let got = d.get(&Value::sym("b")).unwrap();
        assert_eq!(got.unwrap().as_i64().unwrap(), 2);
        assert!(d.get(&Value::sym("missing")).unwrap().is_none());
        // a dict narrows from a value of unknown kind
        let any = d.into_any();
        assert!(any.downcast_ref::<Dict>().is_some());
        Ok(())
    })
    .unwrap();
}

#[test]
fn bool_and_temporal_slices() {
    Runtime::scope(|_rt| {
        let b = Value::bool_vec(&[true, false, true]);
        assert_eq!(b.as_slice(), &[1u8, 0, 1]);

        let dates = Value::<Vector<Date>>::with_capacity(0);
        assert_eq!(dates.as_slice(), &[] as &[i32]);
        // a plain i64 vector is no date or timestamp vector
        let v = Value::vec(&[1i64, 2, 3]).into_any();
        assert!(v.downcast_ref::<Vector<Date>>().is_none());
        assert!(v.downcast_ref::<Vector<Timestamp>>().is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn sym_get_is_lossless() {
    Runtime::scope(|_rt| {
        // get() boxes a symbol directly from its id (no string round-trip).
        let syms = Value::sym_vec(&["alpha", "beta"]);
        assert_eq!(syms.get(0).unwrap().as_sym().unwrap(), "alpha");
        assert_eq!(syms.get(1).unwrap().as_sym().unwrap(), "beta");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_out_of_range_errors_no_leak() {
    Runtime::scope(|_rt| {
        let mut v = Value::vec(&[1i64, 2, 3]);
        assert!(v.set(5, 9).is_err());
        // vector is still usable and unchanged
        assert_eq!(v.as_slice(), &[1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_matches_engine() {
    Runtime::scope(|rt| {
        // A constructed i64 vector formats like the engine's `(til 5)` (0 1 2 3 4).
        let v = Value::vec(&[0i64, 1, 2, 3, 4]);
        assert_eq!(v.to_string(), rt.eval("(til 5)").unwrap().to_string());
        Ok(())
    })
    .unwrap();
}

/// Two GUIDs and the null between them, as 16-byte cells.
const G1: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
];
const G2: [u8; 16] = [0xA5; 16];

#[test]
fn guid_vector_construction_and_zero_copy_slice() {
    Runtime::scope(|_rt| {
        let data = [G1, [0u8; 16], G2];
        let v = Value::guid_vec(&data);
        assert_eq!(v.len(), 3);
        assert_eq!(v.as_slice(), &data);
        // the generic path is the same call
        assert_eq!(Value::vec(&data).as_slice(), &data);
        // a GUID vector is not an i64 one, nor the other way round
        assert!(v.as_any().downcast_ref::<Vector<I64>>().is_none());
        assert!(Value::vec(&[1i64, 2])
            .as_any()
            .downcast_ref::<Vector<Guid>>()
            .is_none());
        // the empty vector
        assert_eq!(Value::guid_vec(&[]).len(), 0);
        assert_eq!(Value::guid_vec(&[]).as_slice(), &[] as &[[u8; 16]]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_vector_nulls_and_boxed_access() {
    Runtime::scope(|_rt| {
        // The all-zero cell is the null from construction (HAS_NULLS raised
        // by the core's scan in ray_vec_from_raw); its payload is untouched.
        let v = Value::guid_vec(&[G1, [0u8; 16], G2]);
        assert!(!v.is_null_at(0) && v.is_null_at(1) && !v.is_null_at(2));
        assert!(v.get(1).unwrap().is_null());
        assert_eq!(v.get(0).unwrap().as_guid().unwrap(), G1);
        assert_eq!(
            v.to_vec::<Option<Guid>>().unwrap(),
            vec![Some(Guid(G1)), None, Some(Guid(G2))]
        );
        // A vector with no zero cell carries no null.
        let clean = Value::guid_vec(&[G1, G2]);
        assert!(!clean.is_null_at(0) && !clean.is_null_at(1));
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_vector_mutation() {
    Runtime::scope(|_rt| {
        let mut v = Value::guid_vec(&[G1]);
        v.push(G2).unwrap();
        v.set(0, G2).unwrap();
        assert_eq!(v.as_slice(), &[G2, G2]);
        assert!(v.set(2, G1).is_err(), "out of range");
        v.set_null(1, true).unwrap();
        assert!(v.is_null_at(1));
        assert_eq!(v.as_slice()[1], [0u8; 16]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_vector_matches_engine() {
    Runtime::scope(|rt| {
        // The engine's own GUID vector of the same two values, built from
        // their text: a vector built from bytes is the same vector.
        let ours = Value::guid_vec(&[G1, G2]);
        let theirs: Value<Vector<Guid>> = rt
            .eval(
                "(concat (enlist (as 'guid \"01234567-89ab-cdef-fedc-ba9876543210\")) \
                     (enlist (as 'guid \"a5a5a5a5-a5a5-a5a5-a5a5-a5a5a5a5a5a5\")))",
            )?
            .try_into()?;
        assert_eq!(theirs.as_slice(), &[G1, G2]);
        assert_eq!(ours.to_string(), theirs.to_string());
        // and it travels through the engine's serialization whole
        rt.set_global("guid_vec_test", &ours).unwrap();
        let back: Value<Vector<Guid>> = rt.eval("(de (ser guid_vec_test))")?.try_into()?;
        assert_eq!(back.as_slice(), &[G1, G2]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_reports_the_cores_code() {
    Runtime::scope(|_rt| {
        let mut v = Value::vec(&[1i64, 2, 3]);
        let err = v.set_null(3, true).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert_eq!(err.code().as_str(), "range");
        let mut b = Value::bool_vec(&[true]);
        let err = b.set_null(0, true).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_on_a_clone_leaves_the_original() {
    Runtime::scope(|_rt| {
        let a = Value::vec(&[1i64, 2, 3]);
        let mut b = a.clone();
        b.set_null(0, true)?;
        assert!(b.is_null_at(0));
        assert!(!a.is_null_at(0), "the original changed with its clone");
        assert_eq!(a.as_slice(), &[1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_refused_set_null_on_a_clone_copies_nothing() {
    Runtime::scope(|_rt| {
        let a = Value::vec(&[1i64, 2, 3]);
        let mut b = a.clone();
        let err = b.set_null(3, true).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert_eq!(a.ref_count(), 2, "the refused call detached the clone");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_past_the_end_of_a_shared_slice_answers_type() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[1i64, 2, 3, 4]);
        let s = v.slice(1..3)?;
        let mut t = s.clone();
        let err = t.set_null(5, true).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        assert_eq!(s.ref_count(), 2, "the refused call detached the clone");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_on_a_global_leaves_the_environment() {
    Runtime::scope(|rt| {
        rt.eval("(set set_null_cow_gx [1 2 3])")?;
        let mut g: Value<Vector<I64>> = rt
            .get_global("set_null_cow_gx")?
            .expect("bound")
            .try_into()?;
        g.set_null(1, true)?;
        assert!(g.is_null_at(1));
        let bound: Value<Vector<I64>> = rt.eval("set_null_cow_gx")?.try_into()?;
        assert!(!bound.is_null_at(1), "the global changed with its copy");
        assert_eq!(bound.as_slice(), &[1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_list_builds_from_values_by_try_from() {
    Runtime::scope(|rt| {
        let typed = Value::<Vector<I64>>::try_from([3, 4])?;
        let items = vec![Value::try_from(1i64)?, Value::sym("two"), typed.into_any()];
        let l = Value::<List>::try_from(&items[..])?;
        assert_eq!(l.to_string(), rt.eval("(list 1 'two [3 4])")?.to_string());
        let l = Value::<List>::try_from(items)?;
        assert_eq!(l.len(), 3);
        let l = Value::<List>::try_from([Value::from(true), Value::null()])?;
        assert_eq!(l.len(), 2);
        assert_eq!(Value::<List>::try_from(Vec::new())?.len(), 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn push_and_dict_take_any_accepted_argument() {
    Runtime::scope(|_rt| {
        let mut l = Value::<List>::with_capacity(0);
        l.push(1)?;
        l.push(2.5)?;
        l.push(true)?;
        l.push([1, 2])?;
        assert_eq!(l.len(), 4);
        let err = l.push(i64::MIN).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert_eq!(l.len(), 4);
        let d = Value::dict(vec![1, 2], [10.5, 20.5])?;
        assert_eq!(d.len(), 2);
        let err = Value::dict(vec![1, 2], vec![0, i64::MIN]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        Ok(())
    })
    .unwrap();
}
