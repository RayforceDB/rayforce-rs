# :material-format-text: String

A `String` value is a character vector — free-form text stored inline, byte for
byte. Unlike a [symbol](symbol.md) it is *not* interned, so strings suit unique
or high-cardinality text.

/// note | Assume a live runtime
```rust
use rayforce::{Runtime, Value, Str};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## Atoms

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let s = Value::string("a longer string value");
assert_eq!(s.as_string()?, "a longer string value");

// short and empty strings round-trip too
assert_eq!(Value::string("hi").as_string()?, "hi");
assert_eq!(Value::string("").as_string()?, "");
# Ok(())
# }).unwrap();
```

The empty string is the string null:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
assert!(Value::string("").is_null());
# Ok(())
# }).unwrap();
```

## The `Str` wrapper

No bare `&str` converts into a value. The `Str` wrapper converts into a
*string* atom with `From`, so it can go where a function takes any value.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::from(Str("str")).as_string()?, "str");
# Ok(())
# }).unwrap();
```

So `Value::string("x")` and `Value::from(Str("x"))` produce the same string
atom, while `Value::sym("x")` produces a symbol.

## Vectors

`Value::str_vec` builds a vector of strings of any length.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let strs = Value::str_vec(&["hello", "a longer value here", ""]);
assert_eq!(strs.len(), 3);
assert_eq!(strs.get(0)?.as_string()?, "hello");
assert_eq!(strs.get(1)?.as_string()?, "a longer value here");
# Ok(())
# }).unwrap();
```

!!! tip "Choose symbol or string deliberately"
    Reach for a [symbol](symbol.md) when the same values repeat (keys, tickers,
    categories); reach for a string when text is mostly unique or arbitrarily
    long. See the comparison table on the [Symbol](symbol.md#symbol-vs-string)
    page.
