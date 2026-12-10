# :material-function-variant: Functions (Lambda)

A `Fn` is a user-defined **lambda function** (`Type::Lambda`). It
wraps a compiled function object built from Rayfall source — for example
`(fn [x] (* x x))` — and can be applied either directly or inside a
[query](../query-guide/select.md).

/// note | Assume a live runtime
```rust
use rayforce::{Fn, Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## Construction

Compile a lambda from its Rayfall source with `Fn::new`. The source must be a
`(fn …)` expression:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let square = Fn::new("(fn [x] (* x x))")?;
assert_eq!(square.source(), Some("(fn [x] (* x x))"));
# Ok(())
# }).unwrap();
```

Passing anything that is not a `(fn …)` expression is an error:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
assert!(Fn::new("(+ 1 2)").is_err());
# Ok(())
# }).unwrap();
```

## Direct call

`call` applies the lambda and evaluates immediately. It works on a scalar…

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let square = Fn::new("(fn [x] (* x x))")?;
assert_eq!(i64::try_from(&square.call(&[Value::try_from(5)?])?)?, 25);
# Ok(())
# }).unwrap();
```

…or element-wise over a vector:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value, Vector, I64};
# Runtime::scope(|rt| {
let square = Fn::new("(fn [x] (* x x))")?;
let out: Value<Vector<I64>> = square.call(&[Value::try_from([2i64, 3, 4])?])?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(4), Some(9), Some(16)]);
# Ok(())
# }).unwrap();
```

Multiple arguments are passed in order:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let add = Fn::new("(fn [x y] (+ x y))")?;
assert_eq!(i64::try_from(&add.call(&[Value::try_from(10)?, Value::try_from(32)?])?)?, 42);
# Ok(())
# }).unwrap();
```

## Applying inside a query

`apply` turns a lambda into an [`Expr`](../query-guide/expressions.md), so it can
feed a projection, a predicate, or an aggregation. It returns a `Result` because
the lambda is bound into the global environment on first use (the query DAG
compiler resolves it by name):

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, sym, Expr, Fn, Guid, Operation, Runtime, Str, Sym, Table, Value, Vector, I64};
# Runtime::scope(|rt| {
use rayforce::{col, Fn, Table, Value};

let t = Value::table(
    &["id", "value"],
    &[Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?.into_any(), Value::try_from([2i64, 3, 4])?],
)?;

let square = Fn::new("(fn [x] (* x x))")?;
let out = t
    .select()
    .col("id")
    .agg("squared", square.apply([col("value")])?)
    .execute()?;

let squared: Value<Vector<I64>> = out.column("squared")?.expect("a squared column").try_into()?;
assert_eq!(squared.iter().map(I64::get).collect::<Vec<_>>(), [Some(4), Some(9), Some(16)]);
# Ok(())
# }).unwrap();
```

Because `apply` yields a plain `Expr`, you can wrap it like any other
expression — for instance in an aggregate:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value, Vector, I64};
# Runtime::scope(|rt| {
use rayforce::expr::sum;
use rayforce::{col, Fn, Table, Value};

let t = Value::table(&["value"], &[Value::try_from([2i64, 3, 4])?])?;
let square = Fn::new("(fn [x] (* x x))")?;
let out = t
    .select()
    .agg("sum_sq", sum(square.apply([col("value")])?))
    .execute()?;

let sum_sq: Value<Vector<I64>> = out.column("sum_sq")?.expect("a sum_sq column").try_into()?;
assert_eq!(sum_sq.iter().map(I64::get).collect::<Vec<_>>(), [Some(29)]); // 4 + 9 + 16
# Ok(())
# }).unwrap();
```

## Lambdas from a loaded file

A lambda defined in a Rayfall file and bound by name — e.g. after
`(load "prelude.rfl")` — is fetched with `Fn::from_global`, not `Fn::new`
(`new` compiles source; `from_global` looks up an existing binding):

```rust no_run
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
use rayforce::{Fn, Value};

rt.eval("(load \"prelude.rfl\")")?; // defines a `sq` lambda in the global env
let sq = Fn::from_global("sq")?;
assert_eq!(i64::try_from(&sq.call(&[Value::try_from(9)?])?)?, 81);
# Ok(())
# }).unwrap();
```

`from_global` also reuses the existing name when the lambda is later used in a
query via `apply`, so no extra binding is generated.

!!! tip "`new` vs `from_global` vs `from_value`"
    - `Fn::new("(fn …)")` — compile **source** into a new lambda.
    - `Fn::from_global("name")` — take a lambda already **bound in the env**
      (including anything pulled in by `(load …)`).
    - `Fn::from_value(v)` — wrap an existing lambda `Value`, e.g. one returned by
      [`eval`](values.md).

## Introspection

`source` returns the original text (when built with `Fn::new`), and a `Fn`
renders as that source rather than the engine's opaque `lambda`:

```rust
# use rayforce::expr::{avg, count, distinct, first, last, max, med, min, sum};
# use rayforce::{col, lit, Expr, Fn, Guid, Operation, Runtime, Str, Table, Value};
# Runtime::scope(|rt| {
let square = Fn::new("(fn [x] (* x x))")?;
assert_eq!(format!("{square}"), "(fn [x] (* x x))");
# Ok(())
# }).unwrap();
```
