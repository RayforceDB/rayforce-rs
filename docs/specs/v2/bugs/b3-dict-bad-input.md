# fix(dict)!: Value::dict panics on a key and value count mismatch

`Value::dict(keys, values)` (`rayforce/src/dict.rs:13`) panics on any error from `ray_dict_new`. The core reports
`domain` for input the caller controls: keys and values of different lengths, or a side that is not a vector or a
list. So `Value::dict(Value::vec(&[1i64, 2, 3]), Value::vec(&[1i64, 2]))` panics instead of returning an error.

Expected: `Value::dict` returns `Result<Value>`, carrying the core's error code, as `Table::new` already does. The
signature change is breaking, and lands in 2.0.

Test: the mismatched call above returns `Err`, with code `Domain`. A well-formed dict still builds.

[S07](../07-value-kinds-and-conversions.md) (Value kinds and conversions) later moves this constructor to the `Dict` kind; the error behaviour carries over.

Blocks: [S07](../07-value-kinds-and-conversions.md) (Value kinds and conversions).
