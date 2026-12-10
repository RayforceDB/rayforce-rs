# :material-format-text: String

A **String** is free-form text, stored as its bytes. Unlike a
[symbol](symbol.md) it is *not* interned, so strings suit unique or
high-cardinality text. A string atom is `Type::Atom(Elem::Str)`, and a vector
of strings is a `Value<Vector<Str>>`.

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

## Atoms

`string("x")` is text to write as a string, and `Value::try_from` builds the
atom. `String::try_from` copies its text out:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{string, Text};
# use rayforce::types::{Guid, Str, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let s = Value::try_from(string("a longer string value"))?;
assert_eq!(String::try_from(&s)?, "a longer string value");

// short strings round-trip too
assert_eq!(String::try_from(&Value::try_from(string("hi"))?)?, "hi");
# Ok(())
# }).unwrap();
```

## Bytes

The core's strings are bytes, UTF-8 or not, and a string from a file, a peer
or a frame may be anything. `string` takes raw bytes as well as `&str`.
`String::try_from` refuses bytes that are not UTF-8; `with_text` lends the
engine's bytes to a closure as `&Text`, without copying, and leaves the
decoding to you: `as_str()` refuses bytes that are not UTF-8, `as_bytes()`
gives them as they are, and `to_string_lossy()` replaces them. The borrow
lives for the closure's call only, so it cannot outlive the runtime.

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{string, Text};
# use rayforce::types::{Guid, Str, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let s = Value::try_from(string(&[b'a', 0xff][..]))?;
assert!(String::try_from(&s).is_err());
// written back unchanged, inside the closure that borrows the bytes
let again = s.with_text(|text| {
    let text = text.expect("not the null");
    assert_eq!(text.as_bytes(), b"a\xff");
    assert!(text.as_str().is_err());
    assert_eq!(text.to_string_lossy(), "a\u{fffd}");
    Value::try_from(string(text.as_bytes()))
})??;
assert!(again.with_text(|t| t.is_some_and(|t| t.as_bytes() == b"a\xff"))?);
# Ok(())
# }).unwrap();
```

## The empty string is the null

The core reads the empty string as its string null. A read gives `None` for
it, writing `string("")` fails, and `Str::NULL` writes the null:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{string, Text};
# use rayforce::types::{Guid, Str, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert!(Value::try_from(string("")).is_err());
let null = Value::try_from(Str::NULL)?;
assert!(null.is_null());
assert_eq!(Option::<String>::try_from(&null)?, None);
# Ok(())
# }).unwrap();
```

No bare `&str` converts into a value: `string("x")` writes a string, while
[`sym("x")`](symbol.md) writes a symbol.

## Vectors

An array or `Vec` of `string(..)` builds a `Value<Vector<Str>>` of strings of
any length. `get(i)`, which answers a `Result`, and `iter()` copy each
element's exact bytes out as a
`TextBuf`, the owned `Text`: `into_string()` gives a `String` or the buffer
back, and `to_string_lossy()` replaces bytes that are not UTF-8.
`with_text(i, f)` lends element `i`'s bytes to `f` without a copy.

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{string, Text};
# use rayforce::types::{Guid, Str, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let strs = Value::<Vector<Str>>::try_from([string("hello"), string("a longer value here"), Str::NULL])?;
assert_eq!(strs.len(), 3);
assert_eq!(strs.get(0)?.flatten().unwrap(), "hello");
assert_eq!(strs.with_text(1, |t| t.map(|t| t.as_bytes().len()))?, Some(Some(19)));
assert_eq!(strs.get(2)?, Some(None)); // the null
# Ok(())
# }).unwrap();
```

!!! tip "Choose symbol or string deliberately"
    Reach for a [symbol](symbol.md) when the same values repeat (keys, tickers,
    categories); reach for a string when text is mostly unique or arbitrarily
    long. See the comparison table on the [Symbol](symbol.md#symbol-vs-string)
    page.
