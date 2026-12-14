# :material-identifier: GUID

A `GUID` is a 128-bit globally-unique identifier stored as 16 raw bytes — handy
for keys that must be unique across machines without coordination.

/// note | Assume a live runtime
```rust
use rayforce::types::Guid;
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## The `Guid` type

`Guid` is the core's GUID, null included. `Guid::try_from(bytes)` makes one
from `[u8; 16]`, `get()` gives the bytes back, and it prints and parses in the
8-4-4-4-12 form. `Value::from(g)` builds the atom and `Guid::try_from(&value)`
reads it.

```rust
# use rayforce::types::Guid;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let bytes = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef,
    0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
];
let g = Guid::try_from(bytes)?;
assert_eq!(g.to_string(), "01234567-89ab-cdef-fedc-ba9876543210");
assert_eq!("01234567-89ab-cdef-fedc-ba9876543210".parse::<Guid>()?, g);

let atom = Value::from(g);
assert_eq!(Guid::try_from(&atom)?.get(), Some(bytes));
# Ok(())
# }).unwrap();
```

## Null

The all-zero GUID is the null. `Guid::NULL` names it, its `get()` is `None`,
and `Guid::try_from([0; 16])` refuses it, so zeros meant as data never turn
into a null:

```rust
# use rayforce::types::Guid;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(Value::from(Guid::NULL).is_null());
assert_eq!(Guid::try_from(&Value::from(Guid::NULL))?.get(), None);
assert!(Guid::try_from([0u8; 16]).is_err());
# Ok(())
# }).unwrap();
```

## Vectors { #vectors }

A GUID vector, a `Value<Vector<Guid>>`, is contiguous 16-byte cells. It builds
from a `Vec`, array or slice of `Guid`s with a single `memcpy`, and its
`with_slice` lends the engine buffer to a closure as `&[Guid]` without copying —
the way to move a column of keys in and out in bulk. A `Guid::NULL` in it is a null.

```rust
# use rayforce::types::{Guid, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let a = Guid::try_from([0x11u8; 16])?;
let b = Guid::try_from([0x22u8; 16])?;
let mut v = Value::<Vector<Guid>>::from([a, Guid::NULL]);
v.push(b)?;
v.with_slice(|ids| assert_eq!(ids, &[a, Guid::NULL, b]));
assert_eq!(
    v.iter().map(Guid::get).collect::<Vec<_>>(),
    [Some([0x11; 16]), None, Some([0x22; 16])]
);
# Ok(())
# }).unwrap();
```
