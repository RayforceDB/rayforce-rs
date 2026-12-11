//! Helpers more than one module of this binary uses.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use rayforce::text::sym;
use rayforce::types::{Table, VecElem, Vector};
use rayforce::{Runtime, Value};
use std::path::PathBuf;

/// Three rows: `sym` symbols, `price` floats and `size` integers.
pub(crate) fn sample_table() -> Value<Table> {
    let sym: Value = Value::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")]).unwrap();
    let price = Value::try_from([101.5f64, 202.0, 303.25]).unwrap();
    let size = Value::try_from([10i64, 20, 30]).unwrap();
    Value::table(["sym", "price", "size"], [sym, price, size]).unwrap()
}

/// Column `name` of `t`, as a vector of `E`s.
pub(crate) fn col<E: VecElem>(t: &Value<Table>, name: &str) -> Value<Vector<E>>
where
    Value<Vector<E>>: TryFrom<Value, Error = rayforce::Error>,
{
    t.column(name).unwrap().unwrap().try_into().unwrap()
}

/// A fresh directory for one test, named by `tag` and the process.
pub(crate) fn fresh_dir(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("rayforce_rs_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    base
}

/// The bytes the core's heap holds, as `.sys.mem` reports them.
pub(crate) fn bytes_allocated(rt: &Runtime) -> i64 {
    i64::try_from(&rt.eval("(at (.sys.mem) 'bytes-allocated)").unwrap()).unwrap()
}

/// The core's symbol table size, as `.sys.mem` reports it.
pub(crate) fn sym_count(rt: &Runtime) -> rayforce::Result<i64> {
    i64::try_from(&rt.eval("(at (.sys.mem) 'sym-count)")?)
}
