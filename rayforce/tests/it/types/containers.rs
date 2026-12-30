//! Phase 3: vectors (zero-copy), lists, dicts.

use rayforce::text::{string, sym, TextBuf};
use rayforce::types::{
    Date, Dict, Guid, List, Str, Sym, Timestamp, Vector, WithCapacity, B8, F32, F64, I16, I32, I64,
    U8,
};
use rayforce::{ErrorCode, Runtime, Value};

#[test]
fn vector_zero_copy_slice() {
    Runtime::scope(|_rt| {
        let data = [1i64, 2, 3, 4, 5].map(|x| I64::try_from(x).unwrap());
        let v = Value::<Vector<I64>>::from(&data);
        assert_eq!(v.len(), 5);
        v.with_slice(|cells| assert_eq!(cells, &data));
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
        assert_eq!(
            Value::<Vector<U8>>::from([U8::from(1), U8::from(2), U8::from(3)])
                .iter()
                .map(U8::get)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            Value::<Vector<I16>>::from([I16::try_from(-1)?, I16::try_from(0)?, I16::try_from(1)?])
                .iter()
                .map(I16::get)
                .collect::<Vec<_>>(),
            [Some(-1), Some(0), Some(1)]
        );
        assert_eq!(
            Value::<Vector<I32>>::from([I32::try_from(10)?, I32::try_from(20)?])
                .iter()
                .map(I32::get)
                .collect::<Vec<_>>(),
            [Some(10), Some(20)]
        );
        assert_eq!(
            Value::<Vector<F32>>::from([F32::try_from(1.5)?, F32::try_from(2.5)?])
                .iter()
                .map(F32::get)
                .collect::<Vec<_>>(),
            [Some(1.5), Some(2.5)]
        );
        assert_eq!(
            Value::<Vector<F64>>::try_from([1.0f64, 2.0])?
                .iter()
                .map(F64::get)
                .collect::<Vec<_>>(),
            [Some(1.0), Some(2.0)]
        );
        assert_eq!(Value::<Vector<B8>>::from([true, false, true]).len(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_get_and_iter() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<I64>>::try_from([10i64, 20, 30])?;
        assert_eq!(v.get(0).and_then(I64::get), Some(10));
        assert_eq!(v.get(2).unwrap().get(), Some(30));
        assert_eq!(v.get(3), None, "past the end");
        let via_iter: Vec<Option<i64>> = (&v).into_iter().map(I64::get).collect();
        assert_eq!(via_iter, [Some(10), Some(20), Some(30)]);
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
        let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        v.set(1, I64::try_from(99)?).unwrap();
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(99), Some(3)]
        );
        v.push(I64::try_from(4)?).unwrap();
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(99), Some(3), Some(4)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_slice_and_concat() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
        let sliced = v.slice(1..4).unwrap();
        assert_eq!(
            sliced.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(2), Some(3), Some(4)]
        );
        assert_eq!(
            v.slice(..)
                .unwrap()
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(4), Some(5)]
        );
        assert_eq!(
            v.slice(3..=4)
                .unwrap()
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(4), Some(5)]
        );
        assert_eq!(
            v.slice(..2)
                .unwrap()
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(1), Some(2)]
        );
        assert!(
            v.slice(5..).unwrap().is_empty(),
            "an empty range at the end"
        );
        let a = Value::<Vector<I64>>::try_from([1i64, 2])?;
        let b = Value::<Vector<I64>>::try_from([3i64, 4])?;
        let joined = a.concat(&b).unwrap();
        assert_eq!(
            joined.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(4)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_slice_past_the_end_is_a_range_error() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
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
        let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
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
    Runtime::scope(|rt| {
        // A vector built from newtypes stores I64::NULL as the core's null,
        // with its flag raised: the engine's sum skips it.
        let raw = Value::<Vector<I64>>::from([I64::try_from(1)?, I64::NULL, I64::try_from(3)?]);
        assert_eq!(
            raw.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), None, Some(3)]
        );
        assert_eq!(raw.get(1).unwrap(), I64::NULL);
        rt.set_global("vector_nulls_raw", &raw)?;
        assert_eq!(i64::try_from(&rt.eval("(sum vector_nulls_raw)")?)?, 4);

        // Marking an element null through set_null.
        let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        assert_eq!(v.get(1).unwrap().get(), Some(2));
        v.set_null(1).unwrap();
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), None, Some(3)]
        );

        // Overwriting the element clears the null: the core cannot know the
        // value it replaced, so there is no clearing call.
        v.set(1, I64::try_from(2)?).unwrap();
        assert_eq!(v.get(1).unwrap().get(), Some(2));

        // A null written by set or push is one the core counts too.
        v.set(0, I64::NULL).unwrap();
        v.push(I64::NULL).unwrap();
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [None, Some(2), Some(3), None]
        );
        rt.set_global("vector_nulls_v", &v)?;
        assert_eq!(i64::try_from(&rt.eval("(sum vector_nulls_v)")?)?, 5);
        Ok(())
    })
    .unwrap();
}

#[test]
fn symbol_and_string_vectors() {
    Runtime::scope(|_rt| {
        let syms = Value::<Vector<Sym>>::try_from([sym("aaa"), sym("bbb"), sym("ccc")])?;
        assert_eq!(syms.len(), 3);
        assert_eq!(syms.get(1)?.flatten().unwrap(), "bbb");

        let strs = Value::<Vector<Str>>::try_from([
            string("hello"),
            string("a longer value here"),
            Str::NULL,
        ])?;
        assert_eq!(strs.len(), 3);
        assert_eq!(strs.get(0)?.flatten().unwrap(), "hello");
        assert_eq!(strs.get(1)?.flatten().unwrap(), "a longer value here");

        // The empty symbol / empty string is the type's in-band null (core
        // 2.6.0): it reads as `None`.
        let syms = Value::<Vector<Sym>>::try_from([sym("a"), Sym::NULL])?;
        assert_eq!(
            syms.iter()
                .map(|t| t.map(TextBuf::into_string))
                .collect::<Vec<_>>(),
            [Some(Ok("a".to_owned())), None]
        );
        assert_eq!(strs.get(2)?, Some(None));
        Ok(())
    })
    .unwrap();
}

#[test]
fn list_heterogeneous() {
    Runtime::scope(|_rt| {
        let items = [
            Value::try_from(42)?,
            Value::try_from(sym("x"))?,
            Value::try_from(3.5)?,
        ];
        let l = Value::<List>::try_from(&items[..])?;
        assert_eq!(l.len(), 3);
        assert_eq!(i64::try_from(&l.get(0).unwrap()).unwrap(), 42);
        assert_eq!(String::try_from(&l.get(1).unwrap())?, "x");
        assert_eq!(f64::try_from(&l.get(2).unwrap()).unwrap(), 3.5);

        // source values keep their own reference (list retained them)
        assert_eq!(i64::try_from(&items[0]).unwrap(), 42);
        Ok(())
    })
    .unwrap();
}

// Past the end is `None`, as for `slice::get` and a vector's `get`.
#[test]
fn list_get_past_the_end_is_none() {
    Runtime::scope(|_rt| {
        let l = Value::<List>::try_from(&[Value::try_from(1)?, Value::try_from(2)?][..])?;
        assert!(l.get(1).is_some());
        assert!(l.get(2).is_none(), "past the end");
        assert!(l.get(usize::MAX).is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn list_push() {
    Runtime::scope(|_rt| {
        let mut l = Value::<List>::with_capacity(2);
        l.push(Value::try_from(1)?).unwrap();
        l.push(Value::try_from(sym("two"))?).unwrap();
        // a typed handle goes in as it is
        l.push(Value::<Vector<I64>>::try_from([3i64])?).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(String::try_from(&l.get(1).unwrap())?, "two");
        let third: Value<Vector<I64>> = l.get(2).unwrap().try_into()?;
        assert_eq!(third.iter().map(I64::get).collect::<Vec<_>>(), [Some(3)]);
        Ok(())
    })
    .unwrap();
}

// The core answers `domain` for keys and values of different lengths, and
// Value::dict panicked on it.
#[test]
fn dict_with_a_count_mismatch_is_a_domain_error() {
    Runtime::scope(|_rt| {
        let err = Value::dict(
            Value::<Vector<I64>>::try_from([1i64, 2, 3])?,
            Value::<Vector<I64>>::try_from([1i64, 2])?,
        )
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let err =
            Value::dict(Value::try_from(1)?, Value::<Vector<I64>>::try_from([1i64])?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let d = Value::dict(
            Value::<Vector<I64>>::try_from([1i64, 2])?,
            Value::<Vector<I64>>::try_from([1i64, 2])?,
        )?;
        assert_eq!(d.len(), 2);
        Ok(())
    })
    .unwrap();
}

/// A key used twice is refused, as the core's `dict` refuses it
/// (RayforceDB/rayforce#2607); `ray_dict_new` would keep both. Equal by the
/// core's own rule, so two nulls and two equal items of a list count.
#[test]
fn dict_refuses_a_duplicate_key() {
    Runtime::scope(|rt| {
        for (keys, n) in [
            (Value::try_from([sym("a"), sym("b"), sym("a")])?, 3),
            (Value::try_from([1i64, 2, 1])?, 3),
            (
                Value::<Vector<F64>>::from([F64::NULL, F64::NULL]).into_any(),
                2,
            ),
            (Value::try_from([string("x"), string("x")])?, 2),
            (rt.eval("(list 'a 1 'a)")?, 3),
        ] {
            let err = Value::dict(keys, vec![1i64; n]).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        }
        let d = Value::dict(rt.eval("(list 'a 1 \"a\")")?, [1i64, 2, 3])?;
        assert_eq!(d.len(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn dict_construction_and_lookup() {
    Runtime::scope(|_rt| {
        let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?;
        let vals = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let d = Value::dict(keys, vals).unwrap();
        assert_eq!(d.len(), 3);
        let keys: Value<Vector<Sym>> = d.keys().try_into()?;
        assert_eq!(keys.get(0)?.flatten().unwrap(), "a");
        let values: Value<Vector<I64>> = d.values().try_into()?;
        assert_eq!(
            values.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );

        let got = d.get(&Value::try_from(sym("b"))?).unwrap();
        assert_eq!(i64::try_from(&got.unwrap()).unwrap(), 2);
        assert!(d.get(&Value::try_from(sym("missing"))?).unwrap().is_none());
        // A key is anything that converts into a value, by the argument rule.
        assert_eq!(i64::try_from(&d.get(sym("c"))?.unwrap())?, 3);
        assert!(d.get(1_i64)?.is_none());
        assert_eq!(d.get(i64::MIN).unwrap_err().code(), ErrorCode::Range);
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
        let b = Value::<Vector<B8>>::from([true, false, true]);
        assert_eq!(
            b.iter().map(B8::get).collect::<Vec<_>>(),
            [Some(true), Some(false), Some(true)]
        );

        let dates = Value::<Vector<Date>>::with_capacity(0);
        dates.with_slice(|cells| assert_eq!(cells, &[] as &[Date]));
        // a plain i64 vector is no date or timestamp vector
        let v = Value::try_from([1i64, 2, 3])?;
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
        let syms = Value::<Vector<Sym>>::try_from([sym("alpha"), sym("beta")])?;
        assert_eq!(syms.get(0)?.flatten().unwrap(), "alpha");
        assert_eq!(syms.get(1)?.flatten().unwrap(), "beta");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_out_of_range_errors_no_leak() {
    Runtime::scope(|_rt| {
        let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        assert!(v.set(5, I64::try_from(9)?).is_err());
        // vector is still usable and unchanged
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_matches_engine() {
    Runtime::scope(|rt| {
        // A constructed i64 vector formats like the engine's `(til 5)` (0 1 2 3 4).
        let v = Value::<Vector<I64>>::try_from([0i64, 1, 2, 3, 4])?;
        assert_eq!(v.to_string(), rt.eval("(til 5)").unwrap().to_string());
        Ok(())
    })
    .unwrap();
}

/// Two GUIDs, as 16 bytes each.
const G1: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
];
const G2: [u8; 16] = [0xA5; 16];

#[expect(
    clippy::unwrap_used,
    reason = "a test helper outside #[test], which clippy.toml's test allowances do not reach"
)]
fn guid(bytes: [u8; 16]) -> Guid {
    Guid::try_from(bytes).unwrap()
}

#[test]
fn guid_vector_construction_and_zero_copy_slice() {
    Runtime::scope(|_rt| {
        let data = [guid(G1), Guid::NULL, guid(G2)];
        let v = Value::<Vector<Guid>>::from(&data);
        assert_eq!(v.len(), 3);
        v.with_slice(|cells| assert_eq!(cells, &data));
        // a GUID vector is not an i64 one, nor the other way round
        assert!(v.as_any().downcast_ref::<Vector<I64>>().is_none());
        assert!(Value::<Vector<I64>>::try_from([1i64, 2])?
            .as_any()
            .downcast_ref::<Vector<Guid>>()
            .is_none());
        // the empty vector
        let empty = Value::<Vector<Guid>>::from(Vec::new());
        assert_eq!(empty.len(), 0);
        empty.with_slice(|cells| assert_eq!(cells, &[] as &[Guid]));
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_vector_nulls_and_boxed_access() {
    Runtime::scope(|_rt| {
        // The all-zero cell is the null, and reads None.
        let v = Value::<Vector<Guid>>::from([guid(G1), Guid::NULL, guid(G2)]);
        assert_eq!(
            v.iter().map(Guid::get).collect::<Vec<_>>(),
            [Some(G1), None, Some(G2)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_vector_mutation() {
    Runtime::scope(|_rt| {
        let mut v = Value::<Vector<Guid>>::from([guid(G1)]);
        v.push(guid(G2)).unwrap();
        v.set(0, guid(G2)).unwrap();
        assert_eq!(
            v.iter().map(Guid::get).collect::<Vec<_>>(),
            [Some(G2), Some(G2)]
        );
        assert!(v.set(2, guid(G1)).is_err(), "out of range");
        v.set_null(1).unwrap();
        assert_eq!(v.get(1).unwrap(), Guid::NULL);
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_vector_matches_engine() {
    Runtime::scope(|rt| {
        // The engine's own GUID vector of the same two values, built from
        // their text: a vector built from bytes is the same vector.
        let ours = Value::<Vector<Guid>>::from([guid(G1), guid(G2)]);
        let theirs: Value<Vector<Guid>> = rt
            .eval(
                "(concat (enlist (as 'guid \"01234567-89ab-cdef-fedc-ba9876543210\")) \
                     (enlist (as 'guid \"a5a5a5a5-a5a5-a5a5-a5a5-a5a5a5a5a5a5\")))",
            )?
            .try_into()?;
        assert_eq!(
            theirs.iter().map(Guid::get).collect::<Vec<_>>(),
            [Some(G1), Some(G2)]
        );
        assert_eq!(ours.to_string(), theirs.to_string());
        // and it travels through the engine's serialization whole
        rt.set_global("guid_vec_test", &ours).unwrap();
        let back: Value<Vector<Guid>> = rt.eval("(de (ser guid_vec_test))")?.try_into()?;
        assert_eq!(
            back.iter().map(Guid::get).collect::<Vec<_>>(),
            [Some(G1), Some(G2)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_reports_the_cores_code() {
    Runtime::scope(|_rt| {
        let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let err = v.set_null(3).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert_eq!(err.code().as_str(), "range");
        let mut b = Value::<Vector<B8>>::from([true]);
        let err = b.set_null(0).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_on_a_clone_leaves_the_original() {
    Runtime::scope(|_rt| {
        let a = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let mut b = a.clone();
        b.set_null(0)?;
        assert_eq!(b.get(0).unwrap().get(), None);
        assert_eq!(
            a.get(0).unwrap().get(),
            Some(1),
            "the original changed with its clone"
        );
        assert_eq!(
            a.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_refused_set_null_on_a_clone_copies_nothing() {
    Runtime::scope(|_rt| {
        let a = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let mut b = a.clone();
        let err = b.set_null(3).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert_eq!(a.ref_count(), 2, "the refused call detached the clone");
        let a = Value::<Vector<B8>>::from([true]);
        let mut b = a.clone();
        let err = b.set_null(0).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        assert_eq!(a.ref_count(), 2, "the refused call detached the clone");
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_past_the_end_of_a_shared_slice_answers_type() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4])?;
        let s = v.slice(1..3)?;
        let mut t = s.clone();
        let err = t.set_null(5).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        assert_eq!(s.ref_count(), 2, "the refused call detached the clone");
        Ok(())
    })
    .unwrap();
}

/// A text vector's null reaches this value alone too, and an index the
/// vector carries does not go on finding the text that was there.
#[test]
fn set_null_on_an_indexed_text_vector_leaves_no_trace_of_the_old_text() {
    Runtime::scope(|rt| {
        rt.eval("(set strs (.idx.hash [\"a\" \"a string past twelve\" \"c\"]))")?;
        rt.eval("(set syms (.idx.hash ['a 'b 'c]))")?;
        let mut strs: Value<Vector<Str>> = rt.get_global("strs")?.try_into()?;
        let mut syms: Value<Vector<Sym>> = rt.get_global("syms")?.try_into()?;
        strs.set_null(1)?;
        syms.set_null(1)?;
        assert_eq!(strs.get(1)?, Some(None));
        assert_eq!(syms.get(1)?, Some(None));
        rt.set_global("changed", &strs)?;
        let found = |q: &str| rt.eval(q).map(|v| v.to_string());
        assert_eq!(found("(.idx.has? changed)")?, "false");
        assert_eq!(found("(map nil? changed)")?, "[false true false]");
        assert_eq!(found("(.idx.has? strs)")?, "true");
        assert_eq!(found("(map nil? strs)")?, "[false false false]");
        assert_eq!(found("(map nil? syms)")?, "[false false false]");
        Ok(())
    })
    .unwrap();
}

/// A null written to a text vector that carries a hash index, held alone or
/// shared: the index goes, `find` answers from the cells, and dropping the
/// index afterwards puts back no old text (RayforceDB/rayforce#3394).
#[test]
fn set_null_on_an_indexed_text_vector_keeps_every_other_cell() {
    const TEXT: [&str; 3] = ["a", "a string past twelve", "another one past twelve"];
    Runtime::scope(|rt| {
        for shared in [false, true] {
            for null in 0..TEXT.len() {
                let mut v: Value<Vector<Str>> = rt
                    .eval(&format!("(.idx.hash {TEXT:?})").replace(',', ""))?
                    .try_into()?;
                let other = shared.then(|| v.clone());
                v.set_null(null)?;
                drop(other);
                // Text in fresh blocks, over any the write let go of.
                let _fresh: Vec<Value<Vector<Str>>> = (0..64)
                    .map(|_| [string("################################"); 8].try_into())
                    .collect::<rayforce::Result<_>>()?;
                rt.set_global("written", &v)?;
                let dropped: Value<Vector<Str>> = rt.eval("(.idx.drop written)")?.try_into()?;
                for (i, text) in TEXT.into_iter().enumerate() {
                    let case = format!("shared {shared}, null {null}, cell {i}");
                    let want = (i != null).then(|| TextBuf::from(text));
                    assert_eq!(v.get(i)?, Some(want.clone()), "{case}");
                    assert_eq!(dropped.get(i)?, Some(want), "{case}, dropped");
                    let found = rt.eval(&format!("(find written {text:?})"))?;
                    let at = (i != null).then(|| i64::try_from(i).unwrap());
                    assert_eq!(Option::<i64>::try_from(found)?, at, "{case}, find");
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

/// A null is an empty cell, so writing one copies none of the text the vector
/// shares with the column it was taken from.
#[test]
fn set_null_on_a_query_result_copies_no_text() {
    let rows: Vec<String> = (0..10_000).map(|i| format!("{i:0100}")).collect();
    Runtime::scope(|rt| {
        let column: Value<Vector<Str>> = rows
            .iter()
            .map(|s| string(s))
            .collect::<Vec<_>>()
            .try_into()?;
        rt.set_global("shared_text", &column)?;
        let mut few: Value<Vector<Str>> = rt.eval("(take shared_text 3)")?.try_into()?;
        let allocated = || i64::try_from(&rt.eval("(at (.sys.mem) 'bytes-allocated)")?);
        let before = allocated()?;
        few.set_null(0)?;
        let grown = allocated()? - before;
        assert!(grown < 100_000, "one null allocated {grown} bytes");
        assert_eq!(few.get(0)?, Some(None));
        assert_eq!(few.get(1)?, Some(Some(TextBuf::from(rows[1].as_str()))));
        assert_eq!(column.get(0)?, Some(Some(TextBuf::from(rows[0].as_str()))));
        Ok(())
    })
    .unwrap();
}

#[test]
fn set_null_on_a_global_leaves_the_environment() {
    Runtime::scope(|rt| {
        rt.eval("(set set_null_cow_gx [1 2 3])")?;
        let mut g: Value<Vector<I64>> = rt.get_global("set_null_cow_gx")?.try_into()?;
        g.set_null(1)?;
        assert_eq!(g.get(1).unwrap().get(), None);
        let bound: Value<Vector<I64>> = rt.eval("set_null_cow_gx")?.try_into()?;
        assert_eq!(
            bound.get(1).unwrap().get(),
            Some(2),
            "the global changed with its copy"
        );
        assert_eq!(
            bound.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_list_builds_from_values_by_try_from() {
    Runtime::scope(|rt| {
        let typed = Value::<Vector<I64>>::try_from([3, 4])?;
        let items = vec![
            Value::try_from(1i64)?,
            Value::try_from(sym("two"))?,
            typed.into_any(),
        ];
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

/// `with_capacity` is one trait's method on both kinds, so the annotation
/// picks the kind, as it picks `Vec`'s element type: two inherent methods of
/// that name were ambiguous to a bare `Value::with_capacity` (E0034).
#[test]
fn with_capacity_infers_its_kind_from_the_annotation() {
    Runtime::scope(|_rt| {
        let mut v: Value<Vector<I64>> = Value::with_capacity(8);
        v.push(I64::try_from(1)?)?;
        let mut l: Value<List> = Value::with_capacity(2);
        l.push(1)?;
        assert_eq!(
            (v.to_string(), l.to_string()),
            ("[1]".to_owned(), "(1)".to_owned())
        );
        Ok(())
    })
    .unwrap();
}

/// `0..n` as `I64`s, with `nulls` (indices) written as the null.
fn i64s(n: usize, nulls: &[usize]) -> Vec<I64> {
    (0i64..)
        .take(n)
        .enumerate()
        .map(|(i, x)| {
            if nulls.contains(&i) {
                I64::NULL
            } else {
                I64::try_from(x).unwrap_or(I64::NULL)
            }
        })
        .collect()
}

/// `collect` and `extend` append the elements a stack chunk of 256 at a
/// time: across the chunk boundaries every element lands once, in order.
#[test]
fn collect_and_extend_keep_every_element_across_chunk_boundaries() {
    Runtime::scope(|_rt| {
        for n in [0, 1, 255, 256, 257, 3 * 256 + 7] {
            let want = i64s(n, &[]);
            let got: Value<Vector<I64>> = want.iter().copied().collect();
            assert_eq!(got.iter().collect::<Vec<_>>(), want, "collect of {n}");
            let mut ext = Value::<Vector<I64>>::try_from([-1i64])?;
            ext.extend(want.iter().copied());
            assert_eq!(ext.len(), n + 1, "extend of {n}");
            assert_eq!(
                ext.iter().skip(1).collect::<Vec<_>>(),
                want,
                "extend of {n}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// The blocks the core's allocator gave out while `f` ran, the reading's own
/// among them.
fn core_allocations(rt: &Runtime, f: impl FnOnce()) -> rayforce::Result<i64> {
    let count = || i64::try_from(&rt.eval("(at (.sys.mem) 'alloc-count)")?);
    let before = count()?;
    f();
    Ok(count()? - before)
}

/// `extend` makes room once for what the iterator's size hint promises, so a
/// long one allocates as often as a short one; a hint past what the core
/// can hold is only a hint.
#[test]
fn extend_makes_room_once_for_the_size_hint() {
    Runtime::scope(|rt| {
        let allocations = |elements: &[I64]| {
            let mut v = Value::<Vector<I64>>::from([I64::NULL]);
            core_allocations(rt, || v.extend(elements.iter().copied()))
        };
        let elements = vec![I64::NULL; 100_000];
        assert_eq!(allocations(&elements)?, allocations(&elements[..100])?);

        let mut v = Value::<Vector<I64>>::from([I64::NULL]);
        v.extend(Lying {
            next: 0,
            n: 3,
            hint: (usize::MAX, None),
        });
        assert_eq!(v.to_string(), "[0Nl 0 1 2]");
        Ok(())
    })
    .unwrap();
}

/// `collect` and `extend` append a chunk at a time, and the core's raw
/// append raises the null flag for a null in any chunk, not only the first
/// (RayforceDB/rayforce#2594), so Rayfall reads it as null.
#[test]
fn a_null_in_a_later_chunk_reads_null_in_rayfall() {
    Runtime::scope(|rt| {
        let v: Value<Vector<I64>> = i64s(600, &[300]).into_iter().collect();
        rt.set_global("collected", &v)?;
        let mut w = Value::<Vector<I64>>::try_from([0i64])?;
        w.extend(i64s(600, &[520]));
        rt.set_global("extended", &w)?;
        assert!(bool::try_from(&rt.eval("(nil? (at collected 300))")?)?);
        assert!(bool::try_from(&rt.eval("(nil? (at extended 521))")?)?);
        let nulls = |name: &str| rt.eval(&format!("(count (where (nil? {name})))"));
        assert_eq!(i64::try_from(&nulls("collected")?)?, 1);
        assert_eq!(i64::try_from(&nulls("extended")?)?, 1);
        Ok(())
    })
    .unwrap();
}

/// Yields `n` elements whatever its size hint says.
struct Lying {
    next: i64,
    n: i64,
    hint: (usize, Option<usize>),
}

impl Iterator for Lying {
    type Item = I64;
    fn next(&mut self) -> Option<I64> {
        (self.next < self.n).then(|| {
            self.next += 1;
            I64::try_from(self.next - 1).unwrap_or(I64::NULL)
        })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.hint
    }
}

#[test]
fn collect_takes_what_the_iterator_yields_whatever_its_size_hint_says() {
    Runtime::scope(|_rt| {
        for hint in [(0, Some(0)), (10_000, None), (3, Some(3))] {
            let v: Value<Vector<I64>> = Lying {
                next: 0,
                n: 700,
                hint,
            }
            .collect();
            assert_eq!(v.len(), 700, "{hint:?}");
            assert_eq!(v.get(699).and_then(I64::get), Some(699), "{hint:?}");
        }
        Ok(())
    })
    .unwrap();
}

/// An iterator may evaluate Rayfall for each element: the engine allocates
/// meanwhile, while no chunk of the vector is held.
#[test]
fn an_iterator_that_evaluates_rayfall_per_element_collects() {
    Runtime::scope(|rt| {
        let mut w = Value::<Vector<I64>>::try_from([0i64])?;
        let next = |i: i64| -> I64 {
            let v = rt.eval(&format!("(* {i} 2)")).unwrap();
            I64::try_from(i64::try_from(&v).unwrap()).unwrap()
        };
        let v: Value<Vector<I64>> = (0..600).map(next).collect();
        w.extend((0..600).map(next));
        assert_eq!(v.get(599).and_then(I64::get), Some(1198));
        assert_eq!(w.get(600).and_then(I64::get), Some(1198));
        Ok(())
    })
    .unwrap();
}

/// An iterator that panics leaves the vector valid, holding a prefix of what
/// it yielded, as `Vec::extend` leaves one; the elements of the chunk being
/// gathered are lost.
#[test]
fn an_iterator_that_panics_leaves_a_valid_prefix() {
    Runtime::scope(|rt| {
        let mut v = Value::<Vector<I64>>::with_capacity(0);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            v.extend((0..1000).map(|i| {
                assert!(i != 600, "the iterator fails at 600");
                I64::try_from(i).unwrap()
            }));
        }));
        assert!(caught.is_err());
        let n = v.len();
        assert!(n <= 600, "{n} elements");
        let want: Vec<I64> = (0..i64::try_from(n).unwrap())
            .map(|i| I64::try_from(i).unwrap())
            .collect();
        assert_eq!(v.iter().collect::<Vec<_>>(), want);
        v.push(I64::try_from(7)?)?;
        rt.set_global("prefix", &v)?;
        assert_eq!(
            i64::try_from(&rt.eval("(count prefix)")?)?,
            i64::try_from(n + 1).unwrap()
        );
        Ok(())
    })
    .unwrap();
}

/// The byte types have no null, so no chunk of theirs raises a null flag,
/// which the core refuses for them.
#[test]
fn byte_vectors_collect_and_extend() {
    Runtime::scope(|_rt| {
        let bytes: Value<Vector<U8>> = (0..=255u8).cycle().take(600).map(U8::from).collect();
        assert_eq!(bytes.get(599).and_then(U8::get), Some(87));
        let mut flags = Value::<Vector<B8>>::from([true]);
        flags.extend((0..600).map(|i| B8::from(i % 2 == 0)));
        assert_eq!(flags.len(), 601);
        assert_eq!(flags.get(600).and_then(B8::get), Some(false));
        Ok(())
    })
    .unwrap();
}

/// `cells` yields each item of a vector or a list as a `Value`, nulls
/// included, for a dump that does not know the kind it reads.
#[test]
fn cells_box_each_item_of_a_vector_or_a_list() {
    Runtime::scope(|rt| {
        let longs = rt.eval("[1 0Nl 3]")?.cells()?;
        let read: Vec<Option<i64>> = longs
            .map(|c| Option::<i64>::try_from(c?))
            .collect::<rayforce::Result<_>>()?;
        assert_eq!(read, [Some(1), None, Some(3)]);

        let syms = rt.eval("['a 'b]")?.cells()?;
        let texts: Vec<String> = syms
            .map(|c| String::try_from(c?))
            .collect::<rayforce::Result<_>>()?;
        assert_eq!(texts, ["a", "b"]);

        let mixed = rt.eval("(list 1 'a \"s\")")?.cells()?;
        let shown: Vec<String> = mixed
            .map(|c| c.map(|v| v.to_string()))
            .collect::<rayforce::Result<_>>()?;
        assert_eq!(shown, ["1", "a", "\"s\""]);

        assert_eq!(rt.eval("(til 0)")?.cells()?.len(), 0);
        Ok(())
    })
    .unwrap();
}

/// `cells` is a view: its length is the item count before any item is
/// boxed, and it reads from either end.
#[test]
fn cells_is_a_lazy_view_from_either_end() {
    Runtime::scope(|rt| {
        let mut cells = rt.eval("[10 20 30 40]")?.cells()?;
        assert_eq!(cells.len(), 4);
        assert_eq!(i64::try_from(cells.next_back().unwrap()?)?, 40);
        assert_eq!(i64::try_from(cells.next().unwrap()?)?, 10);
        assert_eq!(cells.len(), 2);
        let rest = cells.clone();
        assert_eq!(i64::try_from(cells.next_back().unwrap()?)?, 30);
        assert_eq!(i64::try_from(cells.next().unwrap()?)?, 20);
        assert!(cells.next().is_none() && cells.next_back().is_none());
        assert_eq!(rest.len(), 2);
        Ok(())
    })
    .unwrap();
}

/// An atom, a dict or a table has no cells: `cells` refuses it.
#[test]
fn cells_refuse_anything_but_a_vector_or_a_list() {
    Runtime::scope(|rt| {
        for src in ["1", "(dict [a] [1])", "(table [a] (list [1]))"] {
            let err = rt.eval(src)?.cells().unwrap_err();
            assert_eq!(err.code(), ErrorCode::Type, "{src}: {err}");
        }
        Ok(())
    })
    .unwrap();
}
