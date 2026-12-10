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
atom. A read borrows the text from the engine's symbol table as a `&Text`,
without copying it:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Sym, Table, Text, Value, Vector};
# Runtime::scope(|rt| {
let s = Value::try_from(sym("hello"))?;
let text = <&Text>::try_from(&s)?;
assert_eq!(text, "hello");
assert_eq!(text.as_str()?, "hello"); // fails on bytes that are not UTF-8
# Ok(())
# }).unwrap();
```

`Text` decodes as the caller chooses: `as_str()` refuses bytes that are not
UTF-8, `as_bytes()` gives them as they are, and `to_string_lossy()` replaces
them, as `OsStr` does. The same read takes a symbol or a
[string](string.md) atom; `ty()` tells which it was.

## The empty symbol is the null

The core reads the empty symbol as its symbol null. A read gives `None` for it,
and writing `sym("")` fails, so text meant as data is never stored as a missing
value. `Sym::NULL` writes the null:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Sym, Table, Text, Value, Vector};
# Runtime::scope(|rt| {
let err = Value::try_from(sym("")).unwrap_err();
assert_eq!(
    err.to_string(),
    "range: an empty symbol is the core's Sym null; write Sym::NULL to store a null"
);
let null = Value::try_from(Sym::NULL)?;
assert_eq!(Option::<&Text>::try_from(&null)?, None);
# Ok(())
# }).unwrap();
```

## Vectors

An array or `Vec` of `sym(..)` builds a `Value<Vector<Sym>>`, interning each
entry and storing the ids contiguously.

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Sym, Table, Text, Value, Vector};
# Runtime::scope(|rt| {
let syms = Value::<Vector<Sym>>::try_from([sym("aaa"), sym("bbb"), sym("ccc")])?;
assert_eq!(syms.len(), 3);
assert_eq!(syms.get(1).flatten().unwrap(), "bbb");
assert_eq!(syms.get(3), None); // past the end
# Ok(())
# }).unwrap();
```

`get(i)` is `None` past the end only, and `Some(None)` for the null. Reading is
lossless and cheap: it borrows the symbol's text from its id with no copy.
Iterating yields `Option<&Text>`:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Guid, Operation, Runtime, Sym, Table, Text, Value, Vector};
# Runtime::scope(|rt| {
let syms = Value::<Vector<Sym>>::try_from([sym("alpha"), Sym::NULL, sym("beta")])?;
let names: Vec<_> = syms.iter().map(|t| t.map(Text::to_string_lossy)).collect();
assert_eq!(names, [Some("alpha".into()), None, Some("beta".into())]);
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
| Read as | `&Text` | `&Text` |

!!! tip "A bare `&str` is no value"
    No bare `&str` converts into a value: write a symbol with `sym("x")`, or a
    string with [`string("x")`](string.md). Query expressions take the same
    `sym("x")` and `string("x")`, and a symbol there is compared as a value,
    never looked up as a column.

Dictionary and table keys are typically symbol vectors — see [Dict](dict.md).
