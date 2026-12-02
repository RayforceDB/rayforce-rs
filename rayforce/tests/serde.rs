//! Phase 7: serialization round-trips.

use std::cell::RefCell;

use rayforce::env::{bind_unary, UnaryFn};
use rayforce::{get_global, sys, ErrorCode, Runtime, Table, Value};

fn roundtrip(v: &Value) -> Value {
    let bytes = v.serialize().unwrap();
    assert!(!bytes.is_empty());
    Value::deserialize(&bytes).unwrap()
}

#[test]
fn scalar_roundtrips() {
    Runtime::scope(|_rt| {
        assert_eq!(
            roundtrip(&Value::i64(123456789)).as_i64().unwrap(),
            123456789
        );
        assert_eq!(roundtrip(&Value::f64(123.456)).as_f64().unwrap(), 123.456);
        assert_eq!(roundtrip(&Value::sym("hello")).as_sym().unwrap(), "hello");
        assert_eq!(
            roundtrip(&Value::string("a string value"))
                .as_string()
                .unwrap(),
            "a string value"
        );
        assert!(roundtrip(&Value::bool(true)).as_bool().unwrap());
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_roundtrips() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[1i64, 2, 3, 4, 5]);
        assert_eq!(roundtrip(&v).as_slice::<i64>().unwrap(), &[1, 2, 3, 4, 5]);

        let f = Value::vec(&[1.5f64, 2.5, 3.5]);
        assert_eq!(roundtrip(&f).as_slice::<f64>().unwrap(), &[1.5, 2.5, 3.5]);

        let syms = Value::sym_vec(&["a", "bb", "ccc"]);
        let back = roundtrip(&syms);
        assert_eq!(back.len(), 3);
        assert_eq!(back.get(1).unwrap().as_sym().unwrap(), "bb");
        Ok(())
    })
    .unwrap();
}

#[test]
fn list_roundtrip() {
    Runtime::scope(|_rt| {
        let l = Value::list(&[Value::i64(1), Value::sym("two"), Value::f64(3.0)]);
        let back = roundtrip(&l);
        assert_eq!(back.len(), 3);
        assert_eq!(back.get(0).unwrap().as_i64().unwrap(), 1);
        assert_eq!(back.get(1).unwrap().as_sym().unwrap(), "two");
        Ok(())
    })
    .unwrap();
}

#[test]
fn dict_roundtrip() {
    Runtime::scope(|_rt| {
        let d = Value::dict(Value::sym_vec(&["x", "y"]), Value::vec(&[10i64, 20]));
        let back = roundtrip(&d);
        assert!(back.is_dict());
        assert_eq!(back.dict_len().unwrap(), 2);
        assert_eq!(
            back.dict_get(&Value::sym("y"))
                .unwrap()
                .unwrap()
                .as_i64()
                .unwrap(),
            20
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn table_roundtrip() {
    Runtime::scope(|_rt| {
        let t = Table::new(
            &["sym", "px"],
            &[
                Value::sym_vec(&["AAPL", "MSFT"]),
                Value::vec(&[100.0f64, 200.0]),
            ],
        )
        .unwrap();
        let back = roundtrip(t.as_value());
        assert!(back.is_table());
        let bt = back.as_table().unwrap();
        assert_eq!(bt.shape(), (2, 2));
        assert_eq!(
            bt.column("px").unwrap().as_slice::<f64>().unwrap(),
            &[100.0, 200.0]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn roundtrip_preserves_formatting() {
    Runtime::scope(|_rt| {
        let v = Value::vec(&[7i64, 8, 9]);
        assert_eq!(v.format(), roundtrip(&v).format());
        Ok(())
    })
    .unwrap();
}

#[test]
fn deserialize_garbage_errors() {
    Runtime::scope(|_rt| {
        // Random bytes are not a valid wire payload.
        let bad = [0u8, 1, 2, 3, 4, 5, 6, 7];
        assert!(Value::deserialize(&bad).is_err());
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
            Value::i64(7),
            Value::f64(1.25),
            Value::bool(false),
            Value::sym("s"),
            Value::string(""),
            Value::string("a string value"),
            Value::string(&"x".repeat(1 << 16)),
            Value::vec(&[1i64, 2, 3]),
            Value::vec::<i64>(&[]),
            Value::vec(&[1.5f64, 2.5]),
            Value::list(&[Value::i64(1), Value::string("two"), Value::sym("three")]),
            Value::list(&[]),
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
                (got.code, got.code_str.as_str()),
                (want.code, want.code_str.as_str()),
                "{name}: frame_len {got:?}, serialize {want:?}"
            );
            assert_eq!(
                got.message,
                format!("frame_len: {}", want.message),
                "{name}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// What [`PeekV`] saw of `v`.
struct Peeked {
    /// `v`'s type before `frame_len`.
    before: i64,
    len: Result<usize, ErrorCode>,
}

thread_local! {
    static PEEKED: RefCell<Option<Peeked>> = const { RefCell::new(None) };
}

/// Reads the global `v` from inside a running lambda and sizes it.
struct PeekV;
impl UnaryFn for PeekV {
    fn call(_arg: Value) -> Value {
        let v = get_global("v").expect("v is bound while the lambda runs");
        let before = i64::from(v.type_code());
        let len = v.frame_len().map_err(|e| e.code);
        PEEKED.with(|p| *p.borrow_mut() = Some(Peeked { before, len }));
        Value::i64(1)
    }
}

/// A lazy value reaches a `Value` through `get_global` (a lambda parameter bound to an
/// unforced DAG, read inside an `eval` window); `frame_len` refuses it rather than force it.
#[test]
fn frame_len_refuses_a_lazy_value() {
    Runtime::scope(|rt| {
        bind_unary::<PeekV>("peekv")?;
        rt.eval("((fn [v] (do (eval (quote (peekv 0))) (count v))) (distinct [1 2 1]))")?;
        let Peeked { before, len } = PEEKED.with(|p| p.borrow_mut().take()).expect("peekv ran");
        let lazy = i64::from(sys::RAY_LAZY);
        assert_eq!(
            before, lazy,
            "the core no longer hands this path a lazy value"
        );
        assert_eq!(len, Err(ErrorCode::Other));
        Ok(())
    })
    .unwrap();
}
