# :material-swap-horizontal: Values & Conversions

`Value` is the universal handle for everything the engine holds. It is a cheap,
reference-counted pointer: `clone()` bumps a refcount, and the payload lives in
engine-owned memory. `Value` is `!Send`/`!Sync` — it stays on the thread that
owns the [`Runtime`](../../get-started/overview.md).

/// note | Assume a live runtime
```rust
use rayforce::{Runtime, Value, ToValue, FromValue, Str, Guid};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## Inspecting a value

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# use rayforce::{Elem, Type};
# Runtime::scope(|rt| {
let v = Value::i64(42);
assert_eq!(v.ty(), Type::Atom(Elem::I64));
assert_eq!(v.ty().to_string(), "i64"); // the engine's name for the type
assert!(matches!(v.ty(), Type::Atom(_))); // an atom, not a vector
v.is_null();   // false
v.ref_count(); // current handle count
println!("{v}"); // engine's textual form
# Ok(())
# }).unwrap();
```

## ToValue / FromValue

The `ToValue` trait converts a native Rust value into a `Value`; `FromValue`
goes the other way via `Value::extract`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let v: Value = 42i64.to_value();        // or Value::new(42i64)
let n: i64 = v.extract::<i64>()?;
assert_eq!(n, 42);
# Ok(())
# }).unwrap();
```

`Value::new(x)` is shorthand for `x.to_value()`. The supported native types are
`bool`, `u8`, `i16`, `i32`, `i64`, `f32`, `f64`, `&str`, `String`, `Str`,
`Guid`, `Option<T>`, and `Value` itself.

## `&str` → symbol vs `Str(..)` → string

This is the one conversion nuance worth memorizing. In the `ToValue` path a bare
string slice becomes an **interned symbol**, while the `Str` wrapper produces a
**string atom** (a character vector).

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert_eq!("sym".to_value().as_sym()?, "sym");       // &str  -> SYMBOL
assert_eq!(Str("str").to_value().as_string()?, "str"); // Str  -> STRING
# Ok(())
# }).unwrap();
```

See [Symbols](symbol.md) and [Strings](string.md) for why the two differ.

!!! tip "In query expressions the rule flips"
    Inside the query DSL a bare `&str` compiles to a *string* atom so that
    `col("sym").eq("MSFT")` reads naturally. The symbol-by-default rule here
    applies to the general `ToValue` conversion path, not to expressions.

## Nullability with `Option<T>`

`Option<T>` is the idiomatic bridge to engine nulls. `None` serializes to a typed
null, and extracting an `Option<T>` turns a null back into `None`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let none: Option<i64> = None;
assert!(none.to_value().is_null());

assert_eq!(Value::i64(7).extract::<Option<i64>>()?, Some(7));
assert_eq!(Value::i64(i64::MIN).extract::<Option<i64>>()?, None);
# Ok(())
# }).unwrap();
```

## Guid

A 16-byte globally-unique identifier is carried by the `Guid([u8; 16])` wrapper,
which implements both `ToValue` and `FromValue`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
let g = Guid([7u8; 16]);
assert_eq!(g.to_value().extract::<Guid>()?, g);
# Ok(())
# }).unwrap();
```

See the [GUID](guid.md) page for the dedicated `Value::guid` constructor.

## Constructed values match the engine

Values you build in Rust are bit-for-bit the same as ones the engine produces, so
they format identically:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, FromValue, Guid, IntoExpr, Operation, Runtime, Str, Table, ToValue, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::i64(2).to_string(), rt.eval("(+ 1 1)")?.to_string());
# Ok(())
# }).unwrap();
```
