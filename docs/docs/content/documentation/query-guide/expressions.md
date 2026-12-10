# :material-function-variant: Expressions

An `Expr` is a node in a query tree. You build one from columns and literals,
combine them with operators and methods, and either hand the tree to a
[builder](select.md) or evaluate it directly with `Expr::execute()`.

/// note | Assume a live runtime
```rust
use rayforce::{avg, col, count, lit, max, min, sum, Expr, Operation, Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## `col` and `lit`

There are two leaves in every expression tree:

- `col(name)` — a reference to a column (inside a builder) or a global binding
  (when evaluated standalone).
- `lit(value)` — a literal `Value` folded into the tree.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let by_name    = col("price");                 // resolved at execution time
let literal    = lit(Value::<Vector<I64>>::try_from([1i64, 2, 3])?);
# Ok(())
# }).unwrap();
```

## `IntoExpr`: what counts as an operand

Most methods and the right-hand side of every operator accept
`impl IntoExpr`, so you rarely need to wrap scalars by hand. `IntoExpr` is
implemented for:

- `Expr` and `Value`
- the numeric primitives `bool`, `u8`, `i16`, `i32`, `i64`, `f32`, `f64`
- `&str` and `String` — **as string atoms** (see the rule below)
- `string(s)` for an explicit string atom

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let e = col("a") + 1i64;          // i64 lifted via IntoExpr
let e = col("sym").eq("MSFT");    // &str lifted as a string atom
# Ok(())
# }).unwrap();
```

!!! tip "Bare `&str` is a string atom in expressions"
    Inside the DSL a plain `&str` compiles to a **string** atom, which is why
    `col("sym").eq("MSFT")` compares correctly against a symbol column. Outside
    expressions no bare `&str` converts into a value at all (see
    [Values](../data-types/values.md)).

## Operators (overloaded)

Arithmetic and logic are Rust operator overloads. Each returns a new `Expr`, and
the right operand is any `impl IntoExpr`.

| Operator | Meaning |
|----------|---------|
| `+` `-` `*` `/` `%` | add, subtract, multiply, divide, modulo |
| `&` | logical / element-wise **and** |
| `\|` | logical / element-wise **or** |
| unary `-` | negate |
| unary `!` | not |

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let v = lit(Value::<Vector<I64>>::try_from([1i64, 2, 3])?);
let e = (v - 1i64) * 2i64;
let out: Value<Vector<I64>> = e.execute()?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(0), Some(2), Some(4)]);
# Ok(())
# }).unwrap();
```

## Comparison methods

Rust's comparison operators cannot return a custom type, so comparisons are
**methods**. Each yields a boolean mask `Expr`.

| Method | Meaning |
|--------|---------|
| `.eq(x)` | equal |
| `.ne(x)` | not equal |
| `.lt(x)` / `.le(x)` | less than / less-or-equal |
| `.gt(x)` / `.ge(x)` | greater than / greater-or-equal |
| `.like(pattern)` | glob match (`"M*"`) on symbols/strings |
| `.is_in(set)` | membership in a vector |
| `.within(range)` | inside an inclusive `[lo, hi]` range |
| `.and(e)` / `.or(e)` | combine masks (same as `&` / `\|`) |
| `.filter(mask)` | keep only elements where the mask is true |

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, B8, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
// A comparison produces a bool mask.
let mask = lit(Value::<Vector<I64>>::try_from([1i64, 2, 3, 4])?).gt(2i64);
let r: Value<Vector<B8>> = mask.execute()?.try_into()?;
assert_eq!(r[0].get(), Some(false)); // 1 > 2
assert_eq!(r[3].get(), Some(true));  // 4 > 2
# Ok(())
# }).unwrap();
```

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
// Combine masks with .and / & — both compile to the same tree.
rt.set_global("v", &Value::<Vector<I64>>::try_from([1i64, 5, 10, 15])?)?;
let e = col("v").gt(2i64).and(col("v").lt(12i64));
// equivalently: col("v").gt(2i64) & col("v").lt(12i64)
let r = e.execute()?;                 // -> [false, true, true, false]
# Ok(())
# }).unwrap();
```

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
// within yields the in-range mask.
rt.set_global("p", &Value::<Vector<I64>>::try_from([100i64, 200, 300, 150])?)?;
let r = col("p").within(Value::<Vector<I64>>::try_from([150i64, 250])?).execute()?;
// -> [false, true, false, true]
# Ok(())
# }).unwrap();
```

!!! note "`within` in expressions, not in `select().filter`"
    `.within` evaluates fine as a standalone expression mask. The WHERE
    compiler used by [`select().filter(..)`](where.md) does **not** lower
    `within` yet — filter on rows with `.is_in`, `.like`, or the comparison
    methods, and reach for `within` when computing masks in expressions or
    [conditional aggregations](select.md#conditional-aggregation).

## Aggregation methods (and free functions)

Aggregations exist in two equivalent spellings: a free function and a method.
`sum(col("x"))` and `col("x").sum()` build the same tree.

| Free fn / method | Result |
|------------------|--------|
| `sum` | sum |
| `avg` | mean |
| `count` | element count |
| `min` / `max` | extremes |
| `first` / `last` | first / last element |
| `median` | median |
| `distinct` | unique values |
| `.deviation()` / `.std()` | (methods) deviation / standard deviation |

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let data = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4])?;

// Free-function form
assert_eq!(i64::try_from(&sum(lit(data.clone())).execute()?)?, 10);

// Method form — identical
assert_eq!(i64::try_from(&lit(data).sum().execute()?)?, 10);
# Ok(())
# }).unwrap();
```

## Math methods

Rounding helpers are methods on `Expr`:

| Method | Meaning |
|--------|---------|
| `.ceil()` | round up |
| `.floor()` | round down |
| `.round()` | round to nearest |

## Standalone evaluation with `Expr::execute()`

Outside a table, `col(name)` resolves against the engine's globals. Bind a
value, reference it by name, and evaluate:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let xs = Value::<Vector<I64>>::try_from([10i64, 20, 30])?;
rt.set_global("xs", &xs)?;

let e = col("xs") + 5i64;
let out: Value<Vector<I64>> = e.execute()?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(15), Some(25), Some(35)]);

assert_eq!(i64::try_from(&sum(col("xs")).execute()?)?, 60);
# Ok(())
# }).unwrap();
```

`Expr::execute()` returns a `Result<Value>`. The related `Expr::compile()`
returns the compiled `Value` tree (useful for inspection); inside builders this
happens for you.

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, List, Operation, Runtime, Str, Sym, Table, Value, Vector, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let compiled = col("price").gt(100i64).compile();
let node = compiled.downcast_ref::<List>().expect("a list"); // (> price 100)
assert_eq!(node.len(), 3);          // op, name-ref, literal
# Ok(())
# }).unwrap();
```

## Building op nodes directly

For operations without a dedicated helper, assemble a node from an `Operation`
and its operands. This is what the masked-sum rewrite uses under the hood:

```rust
# use rayforce::{avg, col, count, distinct, first, last, lit, max, median, min, sum, sym, Expr, Guid, IntoExpr, Operation, Runtime, Str, Sym, Table, Value, Vector, B8, F64, I64};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(&["sym", "price", "size"], &[sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
rt.set_global("c", &Value::<Vector<I64>>::try_from([10i64, 20, 30, 40])?)?;
rt.set_global("m", &Value::<Vector<B8>>::from([true, false, true, false]))?;

// sum(filter(c, m)) keeps [10, 30] -> 40
let e = Expr::op(Operation::Sum, vec![col("c").filter(col("m"))]);
assert_eq!(i64::try_from(&e.execute()?)?, 40);
# Ok(())
# }).unwrap();
```

Continue with [Select](select.md) to put these expressions to work on a table.
