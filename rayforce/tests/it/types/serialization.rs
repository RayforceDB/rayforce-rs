//! Phase 7: serialization round-trips.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use std::cell::RefCell;

use crate::common::col;
use rayforce::env::UnaryFn;
use rayforce::text::{string, sym};
use rayforce::types::{Dict, Kind, List, Str, Sym, Table, Type, Vector, WithCapacity, F64, I64};
use rayforce::{ErrorCode, Runtime, Value};
use rayforce_sys as sys;

fn roundtrip<K: Kind>(rt: &Runtime, v: &Value<K>) -> Value {
    let bytes = v.serialize().unwrap();
    assert_ne!(bytes, [] as [u8; 0]);
    Value::deserialize(rt, &bytes).unwrap()
}

#[test]
fn scalar_roundtrips() {
    Runtime::scope(|rt| {
        assert_eq!(
            i64::try_from(&roundtrip(rt, &Value::try_from(123_456_789)?)).unwrap(),
            123_456_789
        );
        assert_eq!(
            f64::try_from(&roundtrip(rt, &Value::try_from(123.456)?)).unwrap(),
            123.456
        );
        assert_eq!(
            String::try_from(&roundtrip(rt, &Value::try_from(sym("hello"))?))?,
            "hello"
        );
        assert_eq!(
            String::try_from(&roundtrip(rt, &Value::try_from(string("a string value"))?))?,
            "a string value"
        );
        assert!(bool::try_from(&roundtrip(rt, &Value::from(true))).unwrap());
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_roundtrips() {
    Runtime::scope(|rt| {
        let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
        let back: Value<Vector<I64>> = roundtrip(rt, &v).try_into().unwrap();
        assert_eq!(
            back.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(4), Some(5)]
        );

        let f = Value::<Vector<F64>>::try_from([1.5f64, 2.5, 3.5])?;
        let back: Value<Vector<F64>> = roundtrip(rt, &f).try_into().unwrap();
        assert_eq!(
            back.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(1.5), Some(2.5), Some(3.5)]
        );

        let syms = Value::<Vector<Sym>>::try_from([sym("a"), sym("bb"), sym("ccc")])?;
        let back: Value<Vector<Sym>> = roundtrip(rt, &syms).try_into().unwrap();
        assert_eq!(back.len(), 3);
        assert_eq!(back.get(1)?.flatten().unwrap(), "bb");
        Ok(())
    })
    .unwrap();
}

/// `bytes` with the one occurrence of `b"ab"` turned into `a` and the byte
/// `0xff`, which is not UTF-8.
fn break_utf8_in_ab(mut bytes: Vec<u8>) -> Vec<u8> {
    let at: Vec<usize> = bytes
        .windows(2)
        .enumerate()
        .filter(|(_, w)| *w == b"ab")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(at.len(), 1, "`ab` occurs once in the frame: {bytes:?}");
    bytes[at[0] + 1] = 0xff;
    bytes
}

// A string that is not UTF-8 arrives from a peer, a file or a frame, so the
// element's bytes are patched in the frame. `get` copied them through
// `String::from_utf8_lossy`, which writes U+FFFD in place of the 0xff; the
// read is the stored bytes now.
#[test]
fn a_string_element_keeps_bytes_that_are_not_utf8() {
    Runtime::scope(|rt| {
        let frame = break_utf8_in_ab(Value::<Vector<Str>>::try_from([string("ab")])?.serialize()?);
        let back: Value<Vector<Str>> = Value::deserialize(rt, &frame)?.try_into()?;
        let element = back.with_text(0, |t| t.map(|t| t.as_bytes().to_vec()))?;
        assert_eq!(element, Some(Some(b"a\xff".to_vec())));
        Ok(())
    })
    .unwrap();
}

#[test]
fn list_roundtrip() {
    Runtime::scope(|rt| {
        let l = Value::<List>::try_from([
            Value::try_from(1)?,
            Value::try_from(sym("two"))?,
            Value::try_from(3.0)?,
        ])?;
        let back: Value<List> = roundtrip(rt, &l).try_into().unwrap();
        assert_eq!(back.len(), 3);
        assert_eq!(i64::try_from(&back.get(0).unwrap()).unwrap(), 1);
        assert_eq!(String::try_from(&back.get(1).unwrap())?, "two");
        Ok(())
    })
    .unwrap();
}

#[test]
fn dict_roundtrip() {
    Runtime::scope(|rt| {
        let d = Value::dict(
            Value::<Vector<Sym>>::try_from([sym("x"), sym("y")])?,
            Value::<Vector<I64>>::try_from([10i64, 20])?,
        )
        .unwrap();
        let back: Value<Dict> = roundtrip(rt, &d).try_into().unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(
            i64::try_from(&back.get(&Value::try_from(sym("y"))?).unwrap().unwrap()).unwrap(),
            20
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn table_roundtrip() {
    Runtime::scope(|rt| {
        let t = Value::table(
            ["sym", "px"],
            [
                Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?.into_any(),
                Value::try_from([100.0f64, 200.0])?,
            ],
        )
        .unwrap();
        let bt: Value<Table> = roundtrip(rt, &t).try_into().unwrap();
        assert_eq!(bt.shape(), (2, 2));
        let px = col::<F64>(&bt, "px");
        assert_eq!(
            px.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(100.0), Some(200.0)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn roundtrip_preserves_formatting() {
    Runtime::scope(|rt| {
        let v = Value::<Vector<I64>>::try_from([7i64, 8, 9])?;
        assert_eq!(v.to_string(), roundtrip(rt, &v).to_string());
        Ok(())
    })
    .unwrap();
}

#[test]
fn deserialize_garbage_errors() {
    Runtime::scope(|rt| {
        // Random bytes are not a valid wire payload.
        let bad = [0u8, 1, 2, 3, 4, 5, 6, 7];
        assert!(Value::deserialize(rt, &bad).is_err());
        Ok(())
    })
    .unwrap();
}

/// `frame_len` equals `serialize().len()` for atoms, vectors, lists, a dict, a table, a nested
/// list, and a list with shared parts.
#[test]
fn frame_len_matches_serialize() {
    Runtime::scope(|rt| {
        let mut values = vec![
            Value::try_from(7)?,
            Value::try_from(1.25)?,
            Value::from(false),
            Value::try_from(sym("s"))?,
            Value::try_from(Str::NULL)?,
            Value::try_from(string("a string value"))?,
            Value::try_from(string(&"x".repeat(1 << 16)))?,
            Value::try_from([1i64, 2, 3])?,
            Value::<Vector<I64>>::with_capacity(0).into_any(),
            Value::try_from([1.5f64, 2.5])?,
            Value::<List>::try_from([
                Value::try_from(1)?,
                Value::try_from(string("two"))?,
                Value::try_from(sym("three"))?,
            ])?
            .into_any(),
            Value::<List>::try_from([])?.into_any(),
        ];
        values.push(rt.eval("(dict [a b] (list 1 \"x\"))").unwrap());
        values.push(
            rt.eval("(table [a b c] (list [1 2 3] ['x 'y 'z] (list \"p\" \"q\" \"r\")))")
                .unwrap(),
        );
        values.push(rt.eval("(list (list 1 (list 2 \"deep\")) [4 5])").unwrap());
        // Each level holds the one below twice: the size pass charges a shared part's bytes
        // again on each later visit, as the write pass writes them again.
        rt.eval("(set S (list 1))")?;
        rt.eval("(times 3 (set S (list S S)))")?;
        values.push(rt.eval("S")?);
        for v in &values {
            let bytes = v.serialize().unwrap();
            assert_eq!(v.frame_len().unwrap(), bytes.len(), "{v:?}");
        }
        Ok(())
    })
    .unwrap();
}

/// `frame_len` refuses what `serialize` refuses, with the core's code `serialize` reports.
#[test]
fn frame_len_fails_as_serialize_does() {
    Runtime::scope(|rt| {
        // A graph is a process-local handle: no wire form.
        rt.eval("(set WEdges (table [src dst w] (list [0 1] [1 2] [1.0 2.0])))")?;
        rt.eval("(set Wg (.graph.build WEdges 'src 'dst 'w))")?;
        // Shared 30 levels deep: 4^30 copies once written out, past the size budget.
        rt.eval("(set X (list 1))")?;
        rt.eval("(times 30 (set X (dict [a b] (list (list X X) (list X X)))))")?;
        let cases = [
            ("graph", rt.eval("Wg")?),
            ("graph in a list", rt.eval("(list Wg)")?),
            ("graph in a dict", rt.eval("(dict ['g] (list Wg))")?),
            ("shared past the budget", rt.eval("X")?),
        ];
        for (name, v) in &cases {
            let want = v.serialize().unwrap_err();
            let got = v.frame_len().unwrap_err();
            assert_eq!(
                got.code(),
                want.code(),
                "{name}: frame_len {got:?}, serialize {want:?}"
            );
            // serialize's text, with frame_len named after the code.
            let want = want.to_string();
            let text = match want.split_once(": ") {
                Some((code, message)) => format!("{code}: frame_len: {message}"),
                None => format!("{want}: frame_len"),
            };
            assert_eq!(got.to_string(), text, "{name}");
        }
        Ok(())
    })
    .unwrap();
}

/// Answers its argument.
struct Echo;
impl UnaryFn for Echo {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        Ok(arg)
    }
}

/// A handler goes on the wire as the name of a global that holds it, and a
/// builtin's name stands for the builtin alone: one bound only under such a
/// name has no wire form, and one bound under a name of its own has.
#[test]
fn a_handler_bound_only_under_a_builtins_name_has_no_wire_form() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Echo>("upper")?;
        let handler = rt.get_global("upper")?;
        for refused in [
            handler.serialize().map(drop).unwrap_err(),
            handler.frame_len().map(drop).unwrap_err(),
        ] {
            assert_eq!(refused.code(), ErrorCode::Domain, "{refused}");
            assert!(refused.to_string().contains("'upper'"), "{refused}");
        }

        rt.bind_unary::<Echo>("echo")?;
        let handler = rt.get_global("echo")?;
        assert_eq!(roundtrip(rt, &handler).to_string(), "<echo>");
        Ok(())
    })
    .unwrap();
}

/// A builtin that arrives as a function value is the core's own, whatever
/// is bound under its name here; the name as a symbol is what is bound.
#[test]
fn a_received_builtin_is_the_cores_own_whatever_is_bound_here() {
    Runtime::scope(|rt| {
        let by_value = rt.eval("(list upper \"ab\")")?.serialize()?;
        let by_name = rt.eval("(list 'upper \"ab\")")?.serialize()?;
        rt.bind_unary::<Echo>("upper")?;
        let run = |bytes: &[u8]| {
            rt.eval_value(&Value::deserialize(rt, bytes)?)
                .and_then(|v| String::try_from(&v))
        };
        assert_eq!(run(&by_value)?, "AB");
        assert_eq!(run(&by_name)?, "ab");
        Ok(())
    })
    .unwrap();
}

/// What [`PeekV`] saw: `get_global("v")`'s result, as `v`'s type before `frame_len` and
/// `frame_len`'s result. The test body asserts on it; a panic in the handler would be
/// swallowed and turned into a null reply.
type Peeked = rayforce::Result<(Type, rayforce::Result<usize>)>;

thread_local! {
    static PEEKED: RefCell<Option<Peeked>> = const { RefCell::new(None) };
}

/// Reads the global `v` from inside a running lambda and sizes it.
struct PeekV;
impl UnaryFn for PeekV {
    fn call(rt: &Runtime, _arg: Value) -> rayforce::Result<Value> {
        let seen = rt.get_global("v").map(|v| (v.ty(), v.frame_len()));
        PEEKED.with(|p| *p.borrow_mut() = Some(seen));
        Ok(Value::from(true))
    }
}

/// A lazy value reaches a `Value` through `get_global` (a lambda parameter bound to an
/// unforced DAG, read inside an `eval` window); `frame_len` refuses it rather than force it.
#[test]
fn frame_len_refuses_a_lazy_value() {
    Runtime::scope(|rt| {
        rt.bind_unary::<PeekV>("peekv")?;
        rt.eval("((fn [v] (do (eval (quote (peekv 0))) (count v))) (distinct [1 2 1]))")?;
        let seen = PEEKED.with(|p| p.borrow_mut().take()).expect("peekv ran");
        let (before, len) = seen.expect("get_global resolves the lambda's parameter v");
        // A lazy value is no type the crate models; the error below names it.
        assert_eq!(
            before,
            Type::Other,
            "the core no longer hands this path a lazy value"
        );
        let err = len.expect_err("frame_len refuses a lazy value");
        assert_eq!(err.code(), ErrorCode::Other, "{err:?}");
        assert!(err.to_string().contains("lazy value"), "{err:?}");
        Ok(())
    })
    .unwrap();
}

/// Bytes of the encoded columns' whole-column decodes the core keeps (`.sys.mem`).
fn decode_cache_bytes(rt: &Runtime) -> rayforce::Result<i64> {
    i64::try_from(&rt.eval("(at (.sys.mem) 'decode-cache-bytes)")?)
}

/// A size pass that fails on a transient `oom` while materializing an encoded column fails
/// `frame_len` with that error. `frame_len` does not retry through `serialize`, whose own
/// size pass would then materialize the column and build the whole frame.
#[test]
fn frame_len_reports_a_failed_materialization_without_building_the_frame() {
    Runtime::scope(|rt| {
        let dir =
            std::env::temp_dir().join(format!("rayforce_rs_frame_len_enc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = dir.to_str().expect("temp dir is UTF-8").to_owned();
        rt.eval(&format!(
            "(.db.splayed.set \"{dir}\" (table [a] (list (til 3000))) {{compress:true}})"
        ))?;
        let t = rt.eval(&format!("(.db.splayed.get \"{dir}\")"))?;
        assert_eq!(
            decode_cache_bytes(rt)?,
            0,
            "column `a` is not materialized yet"
        );

        // SAFETY: a test hook; it only counts the core's decode allocations.
        unsafe { sys::unstable::ray_enccol_test_fail_alloc(1) };
        let got = t.frame_len();
        // SAFETY: as above; 0 disarms.
        unsafe { sys::unstable::ray_enccol_test_fail_alloc(0) };
        let err = got.expect_err("the size pass failed to materialize column `a`");
        assert_eq!(err.code(), ErrorCode::Oom, "{err:?}");
        // The core's message for the failed decode, naming frame_len.
        assert_eq!(
            err.to_string(),
            format!("oom: frame_len: column {dir}/a: materialize")
        );
        // A frame needs a size pass, which needs column `a` decoded: still none, so the
        // serializer's own pass never ran and no frame was built.
        assert_eq!(
            decode_cache_bytes(rt)?,
            0,
            "frame_len decoded column `a` after all"
        );

        let len = t.frame_len()?;
        assert_eq!(len, t.serialize()?.len());
        // The probe sees a decode: the 0 above is not vacuous.
        assert!(decode_cache_bytes(rt)? > 0, "column `a` decoded once sized");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    })
    .unwrap();
}
