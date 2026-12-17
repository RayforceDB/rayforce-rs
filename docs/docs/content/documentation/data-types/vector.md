# :material-vector-line: Vectors

A vector is a homogeneous, contiguous buffer of one element type — the workhorse
of a columnar engine. Rayforce vectors live in engine-owned memory, and the Rust
bindings give you **zero-copy** access to that memory wherever possible. This is
the page to read if you care about performance.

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

A vector's element type is part of its Rust type: a vector of the core's i64
is a `Value<Vector<I64>>`. The element types are the core's own values, one
newtype each: `B8`, `U8`, `I16`, `I32`, `I64`, `F32`, `F64`, `Date`, `Time`,
`Timestamp`, `Timespan` and `Guid`. An `I64` is a core i64, null included;
`get()` is the one way out to a Rust `i64`, answering `None` for the null (see
[Values](values.md#nulls)). Symbols and strings have their own constructors —
see [Symbol](symbol.md) and [String](string.md).

## Construction — a single memcpy

A vector builds from a `Vec`, an array or a slice, with one bulk copy of the
whole buffer, not an element-by-element loop:

- from newtypes with `From`, which checks nothing: `Value::<Vector<I32>>::from(xs)`;
- from `i64` or `f64` with `TryFrom`, which scans once and refuses the value
  the core reserves for its null (`i64::MIN`, NaN), naming its index;
- from `bool` with `From`.

```rust
# use rayforce::types::{Vector, B8, I32, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
assert_eq!(v.len(), 5);

let narrow = Value::<Vector<I32>>::from([I32::try_from(1)?, I32::try_from(2)?]);
assert_eq!(narrow.len(), 2);

let flags = Value::<Vector<B8>>::from([true, false]);
assert_eq!(flags.len(), 2);

let err = Value::<Vector<I64>>::try_from([1, i64::MIN]).unwrap_err();
assert_eq!(
    err.to_string(),
    "range: i64::MIN at index 1 is the core's I64 null; write I64::NULL to store a null"
);
# Ok(())
# }).unwrap();
```

A vector also collects from an iterator of its elements, and extends with
more of them: `let v: Value<Vector<I64>> = xs.into_iter().collect();`.

!!! tip "Name the vector's kind"
    `Value::try_from([1i64, 2, 3])` alone does not compile where nothing says
    which kind it builds, because both `Value` and `Value<Vector<I64>>` accept
    the array. Write the kind, `Value::<Vector<I64>>::try_from(..)`, or
    annotate the binding.

## Reads — `with_slice`, `get`, `iter`

`with_slice(f)` lends the engine buffer to `f` directly as `&[I64]` for a
`Vector<I64>`; nothing is copied, nothing is scanned, and the read cannot fail.
The slice lives for the call only, as `LocalKey::with` lends its value, so it
cannot outlive the runtime: a helper cannot return a view and a struct cannot
hold one. Pass the work in as a closure, or copy. `v.get(i)` copies element
`i`, `None` past the end only. `iter()` and `for x in &v` copy the elements
out, and run from either end.

```rust
# use rayforce::types::{Vector, I32, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v = Value::<Vector<I64>>::try_from([10i64, 20, 30])?;

let total: i64 = v.with_slice(|xs| xs.iter().filter_map(|x| x.get()).sum());
assert_eq!(total, 60);
assert_eq!(v.get(0).unwrap().get(), Some(10));
assert_eq!(v.get(3), None); // past the end
assert_eq!(v.iter().rev().map(I64::get).collect::<Vec<_>>(), [Some(30), Some(20), Some(10)]);

// A value of unknown kind is narrowed first, and a wrong element type is
// rejected there rather than its bytes reinterpreted.
let any: Value = v.into_any();
assert!(Value::<Vector<I32>>::try_from(any.clone()).is_err());
let back: Value<Vector<I64>> = any.try_into()?;
assert_eq!(back.len(), 3);
# Ok(())
# }).unwrap();
```

## Mutation — `set`, `push`

```rust
# use rayforce::types::{Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
v.set(1, I64::try_from(99)?)?;
v.push(I64::try_from(4)?)?;
assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(99), Some(3), Some(4)]);
# Ok(())
# }).unwrap();
```

Both take the vector's element type, so a value of the wrong type does not
compile, and an element can never be refused for its value. A failed `set` or
`push` leaves the value as it was, without corrupting or leaking it:

```rust
# use rayforce::types::{Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
assert!(v.set(5, I64::try_from(9)?).is_err()); // out of range
assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
# Ok(())
# }).unwrap();
```

## Slicing and concatenation

```rust
# use rayforce::types::{Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4, 5])?;
let s = v.slice(1..4)?; // a view, nothing copied
assert_eq!(s.iter().map(I64::get).collect::<Vec<_>>(), [Some(2), Some(3), Some(4)]);
assert!(v.slice(3..6).is_err()); // past the end: a range error, not clamped

let a = Value::<Vector<I64>>::try_from([1i64, 2])?;
let b = Value::<Vector<I64>>::try_from([3i64, 4])?;
let c = a.concat(&b)?;
assert_eq!(c.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(2), Some(3), Some(4)]);
# Ok(())
# }).unwrap();
```

## Nulls { #nulls }

Nulls live **in-band**: an element is null when it holds its type's reserved
value — `i16::MIN`, `i32::MIN`, `i64::MIN`, NaN, the all-zero GUID, the empty
symbol, the empty string. Each element type names its null, `I64::NULL`, and
its `get()` answers `None` for it. A `B8` or `U8` vector holds no null.

To build a column with missing values, put the null in the data:

```rust
# use rayforce::types::{Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v = Value::<Vector<I64>>::from([I64::try_from(1)?, I64::NULL, I64::try_from(3)?]);
assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), None, Some(3)]);

rt.set_global("xs", &v)?;
assert_eq!(i64::try_from(&rt.eval("(sum xs)")?)?, 4); // the engine skips the null
# Ok(())
# }).unwrap();
```

A null that `set` or `push` writes is a null to the core too, as the core's
own write raises the vector's null flag when it copies one; `set_null(idx)`
writes one at an index:

```rust
# use rayforce::types::{Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let mut v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
v.set(0, I64::NULL)?;
v.push(I64::NULL)?;
v.set_null(1)?;
assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [None, None, Some(3), None]);
# Ok(())
# }).unwrap();
```

An empty symbol or string element is the null of its type. A text vector has
no slice, as its elements vary in width: `get(i)` answers
`Result<Option<Option<TextBuf>>>`, `None` past the end and `Some(None)` for
the null, and iteration yields `Option<TextBuf>`, each a copy of the exact
bytes; `with_text(i, f)` lends element `i` to `f` as `&Text`. A read is an
error where the core cannot make a loaded symbol's text (`Oom`) or a string
vector is corrupt (`Corrupt`); the iterator panics there instead. `Str::NULL` and `Sym::NULL` write the null, where `string("")` is
refused:

```rust
# use rayforce::text::string;
# use rayforce::types::{Str, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let strs = Value::<Vector<Str>>::try_from([string("hello"), Str::NULL])?;
assert_eq!(strs.get(0)?.flatten().unwrap(), "hello");
assert_eq!(strs.get(1)?, Some(None));
assert_eq!(strs.get(2)?, None);
assert!(Value::<Vector<Str>>::try_from([string("")]).is_err());
# Ok(())
# }).unwrap();
```

!!! note "Clearing a null"
    There is no clearing call: the engine cannot know the value the null
    replaced. Overwrite the element with `set` to clear it.

## Constructed vectors match the engine

```rust
# use rayforce::types::{Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let v = Value::<Vector<I64>>::try_from([0i64, 1, 2, 3, 4])?;
assert_eq!(v.to_string(), rt.eval("(til 5)")?.to_string()); // "0 1 2 3 4"
# Ok(())
# }).unwrap();
```

For heterogeneous collections, see [Lists](list.md); for keyed data, see
[Dicts](dict.md).
