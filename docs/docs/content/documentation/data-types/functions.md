# :material-function-variant: Functions (Lambda)

A **Lambda** is a function written in Rayfall, such as `(fn [x] (* x x))`,
and compiled by the runtime (`Type::Lambda`). Its handle is `Value<Lambda>`,
one more kind of [`Value`](values.md). It can be called directly or applied
inside a [query](../query-guide/select.md). The API reference for
[`call`](https://docs.rs/rayforce/2/rayforce/struct.Value.html#method.call)
and [`apply`](https://docs.rs/rayforce/2/rayforce/struct.Value.html#method.apply)
is on docs.rs.

/// note | Assume a live runtime
```rust
use rayforce::types::Lambda;
use rayforce::{Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## Getting one

A lambda only comes from evaluation: `rt.eval`, a global read with
`rt.get_global`, an IPC reply or a Native handler's argument. It is typed with
`try_into`, as every kind is; there is no constructor.

```rust
# use rayforce::types::Lambda;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let square: Value<Lambda> = rt.eval("(fn [x] (* x x))")?.try_into()?;

rt.eval("(set sq (fn [x] (* x x)))")?;
let sq: Value<Lambda> = rt.get_global("sq")?.expect("sq is bound").try_into()?;
# Ok(())
# }).unwrap();
```

A value of another kind is refused with a `Type` error naming what it found:

```rust
# use rayforce::types::Lambda;
# use rayforce::{ErrorCode, Runtime, Value};
# Runtime::scope(|rt| {
let err = Value::<Lambda>::try_from(rt.eval("42")?).unwrap_err();
assert_eq!(err.code(), ErrorCode::Type);
assert_eq!(err.to_string(), "type: expected LAMBDA, found i64");
# Ok(())
# }).unwrap();
```

## Direct call

`call` applies the lambda and evaluates at once. Its arguments are plain Rust
values, given as a tuple, an array, a `Vec` or a slice, `()` for none:

```rust
# use rayforce::types::{Lambda, Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
assert_eq!(i64::try_from(&add.call((10i64, 32i64))?)?, 42);
assert_eq!(i64::try_from(&add.call([1i64, 2])?)?, 3);

let square: Value<Lambda> = rt.eval("(fn [x] (* x x))")?.try_into()?;
let out: Value<Vector<I64>> = square.call(([2i64, 3, 4],))?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(4), Some(9), Some(16)]);

let seven: Value<Lambda> = rt.eval("(fn [] 7)")?.try_into()?;
assert_eq!(i64::try_from(&seven.call(())?)?, 7);
# Ok(())
# }).unwrap();
```

Each argument converts as any value does (see the
[overview](overview.md)): an `i64`, `f64` or `bool`, an element type such as
`I32`, text through `sym` or `string`, or an existing `Value` or handle. Every
argument reaches the lambda as data: a symbol is never looked up as a name, and
a list is never run.

```rust
# use rayforce::text::{sym, Text};
# use rayforce::types::Lambda;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let id: Value<Lambda> = rt.eval("(fn [x] x)")?.try_into()?;
let out = id.call((sym("A"),))?; // no global `A` needed
assert_eq!(String::try_from(&out)?, "A");
# Ok(())
# }).unwrap();
```

The argument count is not checked before the core checks it: a wrong count is
the core's `domain` error, `expected 2 args, got 1`.

## Applying inside a query

`apply` takes the same argument shapes, each converting into an
[`Expr`](../query-guide/expressions.md), and returns an `Expr` that calls the
lambda when the query runs. Columns and numbers mix in one call:

```rust
# use rayforce::expr::col;
# use rayforce::text::sym;
# use rayforce::types::{Lambda, Sym, Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let t = Value::table(
    &["id", "value"],
    &[Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?.into_any(), Value::try_from([2i64, 3, 4])?],
)?;

let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
let out = t
    .select()
    .col("id")
    .agg("next", add.apply((col("value"), 1i64))?)
    .execute()?;

let next: Value<Vector<I64>> = out.column("next")?.expect("a next column").try_into()?;
assert_eq!(next.iter().map(I64::get).collect::<Vec<_>>(), [Some(3), Some(4), Some(5)]);
# Ok(())
# }).unwrap();
```

The `Expr` is plain data, so you can wrap it like any other expression, for
instance in an aggregate:

```rust
# use rayforce::expr::col;
# use rayforce::types::{Lambda, Vector, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
use rayforce::expr::sum;

let t = Value::table(&["value"], &[Value::try_from([2i64, 3, 4])?])?;
let square: Value<Lambda> = rt.eval("(fn [x] (* x x))")?.try_into()?;
let out = t
    .select()
    .agg("sum_sq", sum(square.apply([col("value")])?))
    .execute()?;

let sum_sq: Value<Vector<I64>> = out.column("sum_sq")?.expect("a sum_sq column").try_into()?;
assert_eq!(sum_sq.iter().map(I64::get).collect::<Vec<_>>(), [Some(29)]); // 4 + 9 + 16
# Ok(())
# }).unwrap();
```

/// note | The global `apply` generates
The query names the lambda through a global, bound under a generated name
on the first `apply` of that lambda object. Every handle to the object,
clones and conversions included, shares it, and it is removed when the last
handle drops. If the engine still refers to the lambda then (a list, another
global), the first `apply` after the engine lets go removes it. An `Expr` run
after that, or in another scope, fails with a `name` error.

The core's environment holds 1024 globals, about 400 taken at start-up, so
several hundred lambdas can be applied at once. The core never frees an
interned symbol, so each generated name stays in its symbol table for the
life of the process: a service that applies a fresh lambda object per
request grows that table by one entry per object.
///

## Lambdas from a loaded file

A lambda defined in a Rayfall file, after `(load "prelude.rfl")`, is a global
like any other:

```rust no_run
# use rayforce::types::Lambda;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
rt.eval("(load \"prelude.rfl\")")?; // defines a `sq` lambda in the global env
let sq: Value<Lambda> = rt.get_global("sq")?.expect("sq is bound").try_into()?;
assert_eq!(i64::try_from(&sq.call((9i64,))?)?, 81);
# Ok(())
# }).unwrap();
```

## Printing

A lambda prints as the core prints it, the word `lambda`. Keep the source in
your own `String` if you need it later.

```rust
# use rayforce::types::Lambda;
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
let square: Value<Lambda> = rt.eval("(fn [x] (* x x))")?.try_into()?;
assert_eq!(square.to_string(), "lambda");
# Ok(())
# }).unwrap();
```
