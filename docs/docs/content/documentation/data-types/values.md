# :material-swap-horizontal: Values & Conversions

`Value` is the universal handle for everything the engine holds. It is a cheap,
reference-counted pointer: `clone()` bumps a refcount, and the payload lives in
engine-owned memory. `Value` is `!Send`/`!Sync` — it stays on the thread that
owns the [`Runtime`](../../get-started/overview.md).

/// note | Assume a live runtime
```rust
use rayforce::{Runtime, Value, Str, Guid};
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
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::{Elem, Type};
# Runtime::scope(|rt| {
let v = Value::try_from(42)?;
assert_eq!(v.ty(), Type::Atom(Elem::I64));
assert_eq!(v.ty().to_string(), "i64"); // the engine's name for the type
assert!(matches!(v.ty(), Type::Atom(_))); // an atom, not a vector
v.is_null();   // false
v.ref_count(); // current handle count
println!("{v}"); // engine's textual form
# Ok(())
# }).unwrap();
```

## Conversions

Values are built and read through the std traits: `From` and `TryFrom`, and
their `Into` and `TryInto` twins.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let v = Value::try_from(42i64)?; // an i64 atom
let n = i64::try_from(&v)?;
assert_eq!(n, 42);
let x = Value::try_from(4.5)?; // an f64 atom
let b = Value::from(true); // a boolean atom
assert!(bool::try_from(&b)?);
# Ok(())
# }).unwrap();
```

`i64` and `f64` convert with `TryFrom` because the core reserves one value of
each as its null, `i64::MIN` and NaN. A number meant as data is refused with a
`range` error rather than stored as a missing value:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::ErrorCode;
# Runtime::scope(|rt| {
let err = Value::try_from(i64::MIN).unwrap_err();
assert_eq!(err.code(), ErrorCode::Range);
# Ok(())
# }).unwrap();
```

`bool` converts with `From`. No other native number converts directly, so an
unsuffixed literal is always an `i64` or an `f64`; an `i16`, `i32`, `u8` or
`f32` atom has its own constructor, such as `Value::i32(7)`. Reads go the
other way, for `bool`, `u8`, `i16`, `i32`, `i64`, `f32`, `f64`, `String` (a
symbol or a string atom), `Guid`, and with the `chrono` feature the
[temporal](temporal.md) types.

A function that takes a value, such as `set_global`, takes any of these as it
is: `rt.set_global("x", 42)?` stores an i64 atom, and
`rt.set_global("xs", [1, 2, 3])?` an i64 vector.

## Text: `Value::sym` vs `Value::string`

No bare `&str` converts into a value, so you say which text type you mean:
`Value::sym` interns a **symbol**, and `Value::string`, or the `Str` wrapper
through `From`, builds a **string atom** (a character vector).

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::sym("sym").as_sym()?, "sym"); // SYMBOL
assert_eq!(Value::from(Str("str")).as_string()?, "str"); // STRING
# Ok(())
# }).unwrap();
```

See [Symbols](symbol.md) and [Strings](string.md) for why the two differ.

!!! tip "In query expressions a bare `&str` is a string"
    Inside the query DSL a bare `&str` compiles to a *string* atom so that
    `col("sym").eq("MSFT")` reads naturally.

## Nulls with `Option<T>`

Reading an `Option<T>` turns the untyped null, or a null atom of `T`'s own
type, into `None`; a null atom of another type is a type error, as any value of
that type is. Reading a plain `T` from the untyped null fails, and from a typed
null answers the bits the core stores for it, so read through `Option` where a
null may come. `Value::typed_null` builds a typed null.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# use rayforce::Elem;
# Runtime::scope(|rt| {
assert_eq!(Option::<i64>::try_from(&Value::try_from(7)?)?, Some(7));
assert_eq!(Option::<i64>::try_from(&Value::typed_null(Elem::I64)?)?, None);
assert_eq!(Option::<i64>::try_from(&Value::null())?, None);
# Ok(())
# }).unwrap();
```

## Guid

A 16-byte globally-unique identifier is carried by the `Guid([u8; 16])` wrapper,
which converts into a value with `From` and reads back with `TryFrom`.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let g = Guid([7u8; 16]);
assert_eq!(Guid::try_from(&Value::from(g))?, g);
# Ok(())
# }).unwrap();
```

See the [GUID](guid.md) page for the dedicated `Value::guid` constructor.

## Constructed values match the engine

Values you build in Rust are bit-for-bit the same as ones the engine produces, so
they format identically:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum,
#     Expr, Guid, IntoExpr, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::try_from(2)?.to_string(), rt.eval("(+ 1 1)")?.to_string());
# Ok(())
# }).unwrap();
```
