# :material-swap-horizontal: Serialization

Any [`Value`](data-types/values.md) can be turned into a byte buffer and back.
This is useful for persistence, caching, and moving data between processes — and
it is the **same wire format** the [IPC](ipc.md) layer uses on the network.
The API reference is on docs.rs:
[`Value::serialize`](https://docs.rs/rayforce/2/rayforce/struct.Value.html#method.serialize) and
[`Value::deserialize`](https://docs.rs/rayforce/2/rayforce/struct.Value.html#method.deserialize).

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
- `Value::deserialize(rt, &[u8]) -> Result<Value>` decodes bytes back into a `Value`,
  taking the runtime token, since the bytes alone prove nothing about the thread.
- `value.frame_len() -> Result<usize>` gives the length of the bytes `serialize`
  would return, without building them.

```rust
use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let v = Value::try_from(123456789)?;
    let bytes = v.serialize()?;
    let restored = Value::deserialize(rt, &bytes)?;

    assert_eq!(i64::try_from(&restored)?, 123456789);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

A round-trip preserves the value exactly — including its formatting:

```rust
use rayforce::types::{Vector, I64};
use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let v = Value::<Vector<I64>>::try_from([7i64, 8, 9])?;
    let back = Value::deserialize(rt, &v.serialize()?)?;
    assert_eq!(v.to_string(), back.to_string());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-atom: Atoms

Every atom type round-trips:

```rust
use rayforce::text::{string, sym, Text};
use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let roundtrip = |v: &Value| Value::deserialize(rt, &v.serialize()?);

    assert_eq!(f64::try_from(&roundtrip(&Value::try_from(123.456)?)?)?, 123.456);
    assert_eq!(String::try_from(&roundtrip(&Value::try_from(sym("hello"))?)?)?, "hello");
    assert_eq!(String::try_from(&roundtrip(&Value::try_from(string("a string"))?)?)?, "a string");
    assert!(bool::try_from(&roundtrip(&Value::from(true))?)?);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-vector-line: Vectors

Vectors round-trip element-for-element; numeric vectors read back zero-copy:

```rust
use rayforce::text::sym;
use rayforce::types::{Sym, Vector, I64};
use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
    let back: Value<Vector<I64>> = Value::deserialize(rt, &v.serialize()?)?.try_into()?;
    assert_eq!(back.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(2), Some(3), Some(4), Some(5)]);

    let syms = Value::<Vector<Sym>>::try_from([sym("a"), sym("bb"), sym("ccc")])?;
    let back: Value<Vector<Sym>> = Value::deserialize(rt, &syms.serialize()?)?.try_into()?;
    assert_eq!(back.len(), 3);
    assert_eq!(back.get(1)?.flatten().unwrap(), "bb");
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-table: Tables

Tables (and lists and dicts) round-trip just the same. `deserialize` returns a
value of unknown kind; narrow it back to a table on the other side:

```rust
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector, F64};
use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    let t = Value::table(
        &["sym", "px"],
        &[
            Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?.into_any(),
            Value::try_from([100.0f64, 200.0])?,
        ],
    )?;

    let bytes = t.serialize()?;
    let restored: Value<Table> = Value::deserialize(rt, &bytes)?.try_into()?;

    assert_eq!(restored.shape(), (2, 2));
    let px: Value<Vector<F64>> = restored.column("px")?.expect("a px column").try_into()?;
    assert_eq!(px.iter().map(F64::get).collect::<Vec<_>>(), [Some(100.0), Some(200.0)]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

/// tip | Invalid input is an error, not a panic
`Value::deserialize` returns `Result`. Feeding it bytes that are not a valid
payload yields an `Err` rather than undefined behavior:

```rust
use rayforce::{Runtime, Value};
Runtime::scope(|rt| {
    assert!(Value::deserialize(rt, &[0u8, 1, 2, 3, 4, 5, 6, 7]).is_err());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## :material-arrow-right: See also

- [:material-network: IPC](ipc.md) — uses this exact format over the wire.
