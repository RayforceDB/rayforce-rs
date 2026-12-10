# :material-swap-horizontal: Values & Conversions

`Value` is the universal handle for everything the engine holds. It is a cheap,
reference-counted pointer: `clone()` bumps a refcount, and the payload lives in
engine-owned memory. `Value` is `!Send`/`!Sync` — it stays on the thread that
owns the [`Runtime`](../../get-started/overview.md). The API reference for
every method and conversion is on docs.rs:
[`Value`](https://docs.rs/rayforce/2/rayforce/struct.Value.html).

/// note | Assume a live runtime
```rust
use rayforce::types::{Guid, Str};
use rayforce::{Runtime, Value};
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
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
# use rayforce::types::{Elem, Type};
# Runtime::scope(|rt| {
let v = Value::try_from(42)?;
assert_eq!(v.ty(), Type::Atom(Elem::I64));
assert_eq!(v.ty().to_string(), "i64"); // the engine's name for the type
assert!(matches!(v.ty(), Type::Atom(_))); // an atom, not a vector
v.is_null();   // false
v.ref_count(); // the core's count: handles, and holders such as a list
println!("{v}"); // engine's textual form
# Ok(())
# }).unwrap();
```

## Conversions

Values are built and read through the std traits: `From` and `TryFrom`, and
their `Into` and `TryInto` twins.

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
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
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::types::{Guid, Str, Table, I32, I64, U8};
# use rayforce::{Runtime, Value};
# use rayforce::ErrorCode;
# Runtime::scope(|rt| {
let err = Value::try_from(i64::MIN).unwrap_err();
assert_eq!(err.code(), ErrorCode::Range);
# Ok(())
# }).unwrap();
```

`bool` converts with `From`. No other native number converts directly, so an
unsuffixed literal is always an `i64` or an `f64`. Every other width goes
through the core's own type for it, one per element type: `B8`, `U8`, `I16`,
`I32`, `I64`, `F32`, `F64`, `Date`, `Time`, `Timestamp`, `Timespan` and `Guid`.
Each converts into a value with `From`, its null included:
`Value::from(I32::try_from(7)?)`, `Value::from(U8::from(7))`.

Reads go the other way. `I64::try_from(&value)` reads an i64 atom as the core's
value, null included, and fails only on an atom of another type. The native
reads, for `bool`, `u8`, `i16`, `i32`, `i64`, `f32` and `f64`, never answer a
reserved value as a number: `i64::try_from` fails on a null with "expected i64,
found null", and `Option::<i64>::try_from` reads it as `None`. `String` reads
a symbol or a string atom, copying its text, and `with_text` lends its bytes to
a closure.

A function that takes a value, such as `set_global`, takes any of these as it
is: `rt.set_global("x", 42)?` stores an i64 atom, and
`rt.set_global("xs", [1, 2, 3])?` an i64 vector.

## Text: `sym` vs `string`

No bare `&str` converts into a value, so you say which text type you mean:
`sym("x")` is a **symbol**, interned, and `string("x")` a **string**, its
bytes stored as they are. A read copies the exact bytes out as a `TextBuf`,
or lends them to a closure as `&Text`, whichever of the two it was;
`String::try_from` is the shortcut that refuses bytes that are not UTF-8.

```rust
# use rayforce::text::{string, sym};
# use rayforce::types::{Elem, Type};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let s = Value::try_from(sym("sym"))?;
let t = Value::try_from(string("str"))?;
assert_eq!(s.ty(), Type::Atom(Elem::Sym));
assert_eq!(t.ty(), Type::Atom(Elem::Str));
assert_eq!(String::try_from(&s)?, "sym");
assert_eq!(String::try_from(&t)?, "str");
# Ok(())
# }).unwrap();
```

See [Symbols](symbol.md) and [Strings](string.md) for why the two differ.

!!! tip "Query expressions take the same text"
    In the query DSL too, text is `sym("MSFT")` or `string("MSFT")`:
    `col("sym").eq(sym("MSFT"))`. See
    [Expressions](../query-guide/expressions.md).

## Nulls { #nulls }

The core stores a null in-band, as a reserved value of the element's own type,
so the core's i64 has one value fewer than a Rust `i64`: its minimum means
"missing". Each element type is the core's value, null included, with one way
out, `get()`, which answers `None` for the null, and one way in, `TryFrom`,
which refuses the reserved value. `NULL` names the null.

| Element type | Rust type | Null stored as | Atom can be null | Vector can hold a null |
|---|---|---|---|---|
| i16, i32, i64 | `I16`, `I32`, `I64` | the type's minimum | yes | yes |
| date, time (32-bit) | `Date`, `Time` | `i32::MIN` | yes | yes |
| timestamp, timespan (64-bit) | `Timestamp`, `Timespan` | `i64::MIN` | yes | yes |
| f32, f64 | `F32`, `F64` | NaN | yes | yes |
| guid | `Guid` | 16 zero bytes | yes | yes |
| bool, u8 | `B8`, `U8` | a separate typed-null bit, atoms only | yes | no |
| symbol, string | markers `Sym`, `Str` | the empty value | yes | yes |

```rust
# use rayforce::types::I64;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let null = Value::from(I64::NULL);
assert_eq!(I64::try_from(&null)?.get(), None);
assert_eq!(Option::<i64>::try_from(&null)?, None);
assert_eq!(Option::<i64>::try_from(&Value::null())?, None);
assert_eq!(
    i64::try_from(&null).unwrap_err().to_string(),
    "type: expected i64, found null"
);
assert_eq!(Option::<i64>::try_from(&Value::try_from(7)?)?, Some(7));
# Ok(())
# }).unwrap();
```

An `Option` read turns the untyped null, or a null atom of its own type, into
`None`; a null atom of another type is a type error, as any value of that type
is. No `Option` converts into a value: write the null by name, `I64::NULL`, or
build one with `Value::typed_null(Elem::I64)`.

!!! note "Where the crate and the core's vector test differ"
    An element the engine appended as the reserved value while its vector held
    no null reads as `None` here, though the core's own vector null test calls
    it "not null" until the vector's null flag is raised. The two agree once the
    core keeps a separate validity mask (RayforceDB/rayforce#2520).

## Guid

A 16-byte globally-unique identifier is a `Guid`, which converts into a value
with `From` and reads back with `TryFrom`.

```rust
# use rayforce::types::Guid;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let g = Guid::try_from([7u8; 16])?;
assert_eq!(Guid::try_from(&Value::from(g))?, g);
# Ok(())
# }).unwrap();
```

See the [GUID](guid.md) page for its text form and its vectors.

## Constructed values match the engine

Values you build in Rust are bit-for-bit the same as ones the engine produces, so
they format identically:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::expr::{col, lit, Expr, Operation};
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
assert_eq!(Value::try_from(2)?.to_string(), rt.eval("(+ 1 1)")?.to_string());
# Ok(())
# }).unwrap();
```
