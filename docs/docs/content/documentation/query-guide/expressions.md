# :material-function-variant: Expressions

An `Expr` is a query tree as plain Rust data. You build one from columns and
literals, combine them with operators and methods, and either hand it to a
[builder](select.md) or evaluate it directly with `Expr::execute(rt)`.

Building an expression touches no engine. It needs no runtime, never panics,
and is `Send`, `Sync`, `Clone`, `Debug` and `PartialEq`, so a query can be
built at start-up, kept in a config struct or a test, and moved into
`Runtime::scope`. The binding turns it into the engine's form only when the
query runs.

The API reference for every method is on docs.rs:
[`rayforce::expr`](https://docs.rs/rayforce/2/rayforce/expr/index.html) and
[`Expr`](https://docs.rs/rayforce/2/rayforce/expr/struct.Expr.html).

/// note | Assume a live runtime
```rust
use rayforce::expr::{avg, col, count, lit, max, min, sum, Expr, Operation};
use rayforce::{Runtime, Value};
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

- `col(name)`: a name. Inside a builder it is a column, or a global binding
  when the table has no such column, and in a `select` an output of that name
  written before it comes first; evaluated standalone, a global binding.
- `lit(value)`: a literal, kept as Rust data until the query runs.

A name is code, not data: the core resolves it when the query runs, as an
earlier output of a `select`, else a column, else a global, else a builtin. An
aggregate such as `col("y").sum()` may read a column `y` over an output `y`,
depending on the query, so give an output a name no column has. The function
`expr::call` names is the exception: a global or builtin of that name comes
before an output.

Being code, a name taken from user input can read any global (`col`) or call
any builtin (`expr::call`). Pass a user-supplied value through `lit`, `sym` or
`string`, and check a user-supplied column name against `column_names()` first.

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let by_name = col("price");        // resolved when the query runs
let literal = lit([1i64, 2, 3]);    // an i64 vector literal
# drop((by_name, literal));
# Ok(())
# }).unwrap();
```

## What converts into an `Expr`

Every method and builder that takes an expression, and the right-hand side
of every operator, accepts `impl Into<Expr>`, so you rarely write `lit`:

- `Expr` itself
- `i64`, `f64` and `bool`; an unsuffixed integer is an `i64`
- every element newtype (`I64`, `I32`, `U8`, `F32`, `Date`, `Timestamp`,
  `Guid`, ...), its `NULL` included; any width other than `i64`, `f64` and
  `bool` goes through its newtype: `I32::try_from(x)?`
- text written with `sym("A")` (a **Symbol**) or `string("A")` (a
  **String**), and `Sym::NULL` / `Str::NULL`
- a `Vec`, array or slice of any of these, as a typed vector

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let e = col("size") + 1;                    // an i64 literal
let e = col("sym").eq(sym("MSFT"));         // a symbol literal
let e = col("size").is_in([10i64, 20]);     // an i64 vector literal
let e = col("size").eq(I64::NULL);          // the i64 null
# drop(e);
# Ok(())
# }).unwrap();
```

A bare `&str` is not an expression: write `sym("A")`, `string("A")` or
`col("A")` to say which you mean. A **Null** has one spelling, the newtype's
or text's `NULL`; there is no `Option` literal.

A symbol literal compares as a value. It is never looked up as a column or a
global, so `col("account").eq(sym("A"))` matches the rows whose account is
`A` even when the table also has a column named `A`.

!!! warning "A native value the core reads as null fails the query"
    The core stores a null as a reserved value: `i64::MIN`, NaN, empty text.
    A native literal holding one, such as `lit(i64::MIN)` or `sym("")`, makes
    `execute` fail with a range error that names the value. It never turns
    into a null silently. Write `I64::NULL` or `Sym::NULL` for a null.

## Operators (overloaded)

Arithmetic and logic are Rust operator overloads. Each returns a new `Expr`;
the right operand is any `impl Into<Expr>`, and a number works on the left
too: `2 * col("x")`.

| Operator | Meaning |
|----------|---------|
| `+` `-` `*` `/` `%` | add, subtract, multiply, divide, modulo |
| `&` | logical / element-wise **and** |
| `\|` | logical / element-wise **or** |
| unary `-` | negate |
| unary `!` | not |

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let e = (lit([1i64, 2, 3]) - 1) * 2;
let out: Value<Vector<I64>> = e.execute(rt)?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(0), Some(2), Some(4)]);
let e = 100 - lit([1i64, 2, 3]);
let out: Value<Vector<I64>> = e.execute(rt)?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(99), Some(98), Some(97)]);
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
| `.like(pattern)` | glob match (`string("M*")`) on symbols/strings |
| `.is_in(set)` | membership in a vector |
| `.within(range)` | inside an inclusive `[lo, hi]` range |
| `.and(e)` / `.or(e)` | combine masks (same as `&` / `\|`) |
| `.filter(mask)` | keep only elements where the mask is true |

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, B8, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
// A comparison produces a bool mask.
let mask = lit([1i64, 2, 3, 4]).gt(2);
let r: Value<Vector<B8>> = mask.execute(rt)?.try_into()?;
assert_eq!(r.get(0).unwrap().get(), Some(false)); // 1 > 2
assert_eq!(r.get(3).unwrap().get(), Some(true));  // 4 > 2
# Ok(())
# }).unwrap();
```

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
// Combine masks with .and / & — both build the same tree.
rt.set_global("v", [1, 5, 10, 15])?;
let e = col("v").gt(2).and(col("v").lt(12));
assert_eq!(e, col("v").gt(2) & col("v").lt(12));
let r = e.execute(rt)?;                 // -> [false, true, true, false]
# Ok(())
# }).unwrap();
```

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
// within yields the in-range mask.
rt.set_global("p", [100, 200, 300, 150])?;
let r = col("p").within([150i64, 250]).execute(rt)?;
// -> [false, true, false, true]
# Ok(())
# }).unwrap();
```

## Aggregation methods (and free functions)

Aggregations exist in two equivalent spellings: a method, and a free function
in the `rayforce::expr` module, the prefix form the core writes as `(sum x)`.
`expr::sum(col("x"))` and `col("x").sum()` build the same tree. The free
functions are not at the crate root, so `use rayforce::*` leaves
`std::cmp::{min, max}` alone. The names are the core's.

| Method / `expr::` function | Result |
|------------------|--------|
| `sum` | sum |
| `avg` | mean |
| `count` | element count |
| `min` / `max` | extremes |
| `first` / `last` | first / last element |
| `med` | median |
| `dev` | deviation |
| `stddev` | standard deviation |
| `distinct` | unique values |

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let data = [1i64, 2, 3, 4];

// Free-function form
assert_eq!(i64::try_from(&sum(data).execute(rt)?)?, 10);

// Method form — identical
assert_eq!(i64::try_from(&lit(data).sum().execute(rt)?)?, 10);
assert_eq!(sum(col("x")), col("x").sum());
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

## Standalone evaluation with `Expr::execute(rt)`

Outside a table, `col(name)` resolves against the engine's globals. Bind a
value, reference it by name, and evaluate. `execute` takes the runtime token,
like every call that reaches the engine with no handle in hand:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
rt.set_global("xs", [10, 20, 30])?;

let e = col("xs") + 5;
let out: Value<Vector<I64>> = e.execute(rt)?.try_into()?;
assert_eq!(out.iter().map(I64::get).collect::<Vec<_>>(), [Some(15), Some(25), Some(35)]);

assert_eq!(i64::try_from(&sum(col("xs")).execute(rt)?)?, 60);
# Ok(())
# }).unwrap();
```

## Printing and comparing

`{:?}` prints an expression in Rayfall form, as the query will run it, and two
expressions built the same way are equal, so a test can assert on the code
that builds a query:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
let e = col("price").gt(100);
assert_eq!(format!("{e:?}"), "(> price 100)");
assert_eq!(format!("{:?}", col("sym").eq(sym("A"))), "(== sym (quote A))");
assert_eq!(e, col("price").gt(100));
assert_ne!(e, col("price").gt(101));
# Ok(())
# }).unwrap();
```

## Building op nodes and calls directly

For operations without a dedicated helper, assemble a node from an `Operation`
and its operands. This is what the masked-sum rewrite uses under the hood:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
rt.set_global("c", [10, 20, 30, 40])?;
rt.set_global("m", [true, false, true, false])?;

// sum(filter(c, m)) keeps [10, 30] -> 40
let e = Expr::op(Operation::Sum, [col("c").filter(col("m"))]);
assert_eq!(i64::try_from(&e.execute(rt)?)?, 40);
# Ok(())
# }).unwrap();
```

`expr::call(name, args)` calls a global function by name, such as a bound
native handler or a lambda set with `set_global`:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
rt.eval("(set twice (fn [x] (* x 2)))")?;
let e = rayforce::expr::call("twice", [col("size")]);
let r = t.select().agg("double", e).execute()?;
let double: Value<Vector<I64>> = r.column("double")?.try_into()?;
assert_eq!(double.get(0).unwrap().get(), Some(20));
# Ok(())
# }).unwrap();
```

## Engine values in a query

A literal holds Rust data, never an engine `Value`, which is what keeps an
expression `Send`. A value already in the engine, such as a dict from `eval`,
reaches a query bound as a global and named with `col`:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::text::sym;
# use rayforce::types::{Guid, Str, Sym, Table, Vector, F64, I64};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
# fn trades() -> Value<Table> {
#     let sym = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("AAPL"), sym("GOOG"), sym("MSFT")]).unwrap();
#     let price = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
#     let size = Value::<Vector<I64>>::try_from([10i64, 20, 30, 40, 50]).unwrap();
#     Value::table(["sym", "price", "size"], [sym.into_any(), price.into_any(), size.into_any()]).unwrap()
# }
# let t = trades();
rt.set_global("sector", rt.eval("(dict ['AAPL 'MSFT 'GOOG] [1 2 3])")?)?;
let r = t
    .select()
    .agg("sector", Expr::op(Operation::At, [col("sector"), col("sym")]))
    .execute()?;
let sector: Value<Vector<I64>> = r.column("sector")?.try_into()?;
assert_eq!(sector.get(0).unwrap().get(), Some(1));
# Ok(())
# }).unwrap();
```

A literal is copied into the engine each time its query runs. For a large
literal list that runs often, bind it as a global once and name it with `col`
instead.

Continue with [Select](select.md) to put these expressions to work on a table.
