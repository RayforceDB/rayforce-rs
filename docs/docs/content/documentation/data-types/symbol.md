# :material-tag: Symbol

A `Symbol` is an *interned* string: the engine stores each distinct symbol once
and refers to it by a small integer id. Symbols are ideal for repeated, low-
cardinality labels — ticker codes, column names, enum-like tags — because
comparison and storage operate on the id, not the characters.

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

`sym("hello")` is text to write as a symbol, and `Value::try_from` builds the
atom. `String::try_from` copies its text out of the engine's symbol table,
and `with_text` lends it to a closure as `&Text`, without copying:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{sym, Text};
# use rayforce::types::{Guid, Sym, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let s = Value::try_from(sym("hello"))?;
assert_eq!(String::try_from(&s)?, "hello"); // fails on bytes that are not UTF-8
assert!(s.with_text(|t| t.is_some_and(|t| t == "hello"))?);
# Ok(())
# }).unwrap();
```

`Text` decodes as the caller chooses: `as_str()` refuses bytes that are not
UTF-8, `as_bytes()` gives them as they are, and `to_string_lossy()` replaces
them, as `OsStr` does. It lives for the closure's call only, so it cannot
outlive the runtime. The same reads take a symbol or a [string](string.md)
atom; `ty()` tells which it was.

## The empty symbol is the null

The core reads the empty symbol as its symbol null. A read gives `None` for it,
and writing `sym("")` fails, so text meant as data is never stored as a missing
value. `Sym::NULL` writes the null:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{sym, Text};
# use rayforce::types::{Guid, Sym, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let err = Value::try_from(sym("")).unwrap_err();
assert_eq!(
    err.to_string(),
    "range: an empty symbol is the core's Sym null; write Sym::NULL to store a null"
);
let null = Value::try_from(Sym::NULL)?;
assert_eq!(Option::<String>::try_from(&null)?, None);
# Ok(())
# }).unwrap();
```

## Vectors

An array or `Vec` of `sym(..)` builds a `Value<Vector<Sym>>`, interning each
entry and storing the ids contiguously.

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{sym, Text};
# use rayforce::types::{Guid, Sym, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let syms = Value::<Vector<Sym>>::try_from([sym("aaa"), sym("bbb"), sym("ccc")])?;
assert_eq!(syms.len(), 3);
assert_eq!(syms.get(1)?.flatten().unwrap(), "bbb");
assert_eq!(syms.get(3)?, None); // past the end
# Ok(())
# }).unwrap();
```

`get(i)` is `Ok(None)` past the end only, and `Ok(Some(None))` for the null,
and an `Err` only where the core cannot make the symbol's text. It copies
the symbol's exact bytes out as a `TextBuf`, the owned `Text`, which compares
with `&str` and gives a `String` through `into_string()`; `with_text(i, f)`
lends the text to `f` with no copy. Iterating yields `Option<TextBuf>`:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::text::{sym, Text};
# use rayforce::types::{Guid, Sym, Table, Vector};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let syms = Value::<Vector<Sym>>::try_from([sym("alpha"), Sym::NULL, sym("beta")])?;
let names: Vec<_> = syms.iter().collect();
assert_eq!(names.len(), 3);
assert_eq!(names[0].as_ref().unwrap(), "alpha");
assert_eq!(names[1], None);
let beta: String = names[2].clone().unwrap().into_string().unwrap();
assert_eq!(beta, "beta");
# Ok(())
# }).unwrap();
```

## Symbol vs String

Symbols and [strings](string.md) are different types with different trade-offs:

| | Symbol | String |
|---|--------|--------|
| Storage | interned id, deduplicated | bytes per value |
| Best for | repeated labels, keys | free-form, unique text |
| Written as | `sym("x")` | `string("x")`, or `string(bytes)` |
| Null | `Sym::NULL` | `Str::NULL` |
| Read as | `TextBuf`, or `&Text` in `with_text` | `TextBuf`, or `&Text` in `with_text` |

!!! tip "A bare `&str` is no value"
    No bare `&str` converts into a value: write a symbol with `sym("x")`, or a
    string with [`string("x")`](string.md). Query expressions take the same
    `sym("x")` and `string("x")`, and a symbol there is compared as a value,
    never looked up as a column.

Dictionary and table keys are typically symbol vectors — see [Dict](dict.md).
