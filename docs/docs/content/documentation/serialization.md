# :material-swap-horizontal: Serialization

Any [`Value`](data-types/values.md) can be turned into a byte buffer and back.
This is useful for persistence, caching, and moving data between processes — and
it is the **same wire format** the [IPC](ipc.md) layer uses on the network.

/// note | Assume a live runtime
```rust
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## :material-export: Serialize and deserialize

- `value.serialize() -> Result<Vec<u8>>` encodes a `Value` into bytes.
- `Value::deserialize(&[u8]) -> Result<Value>` decodes bytes back into a `Value`.
- `value.frame_len() -> Result<usize>` gives the length of the bytes `serialize`
  would return, without building them.

```rust
use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    let v = Value::try_from(123456789)?;
    let bytes = v.serialize()?;
    let restored = Value::deserialize(&bytes)?;

    assert_eq!(restored.as_i64()?, 123456789);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

A round-trip preserves the value exactly — including its formatting:

```rust
use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    let v = Value::vec(&[7i64, 8, 9]);
    let back = Value::deserialize(&v.serialize()?)?;
    assert_eq!(v.to_string(), back.to_string());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-atom: Atoms

Every atom type round-trips:

```rust
use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    fn roundtrip(v: &Value) -> rayforce::Result<Value> {
        Value::deserialize(&v.serialize()?)
    }

    assert_eq!(roundtrip(&Value::try_from(123.456)?)?.as_f64()?, 123.456);
    assert_eq!(roundtrip(&Value::sym("hello"))?.as_sym()?, "hello");
    assert_eq!(roundtrip(&Value::string("a string"))?.as_string()?, "a string");
    assert!(roundtrip(&Value::from(true))?.as_bool()?);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-vector-line: Vectors

Vectors round-trip element-for-element; numeric vectors read back zero-copy:

```rust
use rayforce::{Runtime, Sym, Value, Vector, I64};
Runtime::scope(|_rt| {
    let v = Value::vec(&[1i64, 2, 3, 4, 5]);
    let back: Value<Vector<I64>> = Value::deserialize(&v.serialize()?)?.try_into()?;
    assert_eq!(back.as_slice(), &[1, 2, 3, 4, 5]);

    let syms = Value::sym_vec(&["a", "bb", "ccc"]);
    let back: Value<Vector<Sym>> = Value::deserialize(&syms.serialize()?)?.try_into()?;
    assert_eq!(back.len(), 3);
    assert_eq!(back.get(1)?.as_sym()?, "bb");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-table: Tables

Tables (and lists and dicts) round-trip just the same. `deserialize` returns a
value of unknown kind; narrow it back to a table on the other side:

```rust
use rayforce::{Runtime, Table, Value, Vector, F64};
Runtime::scope(|_rt| {
    let t = Value::table(
        &["sym", "px"],
        &[
            Value::sym_vec(&["AAPL", "MSFT"]).into_any(),
            Value::vec(&[100.0f64, 200.0]).into_any(),
        ],
    )?;

    let bytes = t.serialize()?;
    let restored: Value<Table> = Value::deserialize(&bytes)?.try_into()?;

    assert_eq!(restored.shape(), (2, 2));
    let px: Value<Vector<F64>> = restored.column("px")?.expect("a px column").try_into()?;
    assert_eq!(px.as_slice(), &[100.0, 200.0]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

/// tip | Invalid input is an error, not a panic
`Value::deserialize` returns `Result`. Feeding it bytes that are not a valid
payload yields an `Err` rather than undefined behavior:

```rust
use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    assert!(Value::deserialize(&[0u8, 1, 2, 3, 4, 5, 6, 7]).is_err());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## :material-arrow-right: See also

- [:material-network: IPC](ipc.md) — uses this exact format over the wire.
