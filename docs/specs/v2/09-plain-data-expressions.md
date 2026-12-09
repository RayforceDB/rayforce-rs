# feat(expr)!: expressions are plain data, built without a runtime

## Problem Statement

Writing a query today touches the engine before the query runs. `col("price").gt(100i64)` allocates the `100` in the
**Runtime**'s heap at the moment you write it. Four things follow from that.

1. Building an **Expression** on a thread with no **Runtime** panics. A query can't be prepared at start-up, held in a
   config struct, or built in a unit test that has no **Scope**.
2. The closure of `Runtime::scope` runs on its own **Scope thread** and must be `Send`. An **Expression** holds an
   engine object, so it isn't `Send`, and a query built outside the scope can't be moved in.
3. `Expr` derives only `Clone`. You can't print a query in a log line or compare two in a test.
4. A **Symbol** **Literal** goes into the query as a bare symbol, so the core reads it as a **Name**.
   `col("account").eq(Value::sym("A"))` fails with "'A' undefined" (#26). Setting the core's quoted flag on the symbol
   is not enough either. Inside a query, a quoted symbol that matches a column name still resolves to that column, so
   on a table with columns `account` and `A` the filter compares `account` with column `A` and returns no rows.

The query API has smaller problems as well.
- The free aggregate functions (`sum`, `min`, `max`, `count` and the rest) sit at the crate root. A glob import
  collides with `std::cmp::{min, max}`.
- `Expr::std()` reads like the `std` crate, and `median()` and `deviation()` don't match the core's names.
- `2i64 * col("x")` doesn't compile; only `col("x") * 2i64` does.
- `order_by(cols, true)` doesn't say what `true` means.
- Methods that return a new table, such as `insert_row`, can be called and their result dropped without a warning,
  and the caller believes the table changed.
- The variants of `Expr` are public and exhaustive. Any new node kind is a breaking change.

## Solution

An **Expression** becomes plain Rust data. A **Literal** keeps its Rust value (an `i64`, a **Symbol**'s text, a
`Vec<f64>`) until the query runs. The binding lowers the whole **Expression** to an engine object inside `execute`,
which already runs on the **Scope thread**. The core's own expressions are lazy in the same way.

- Building a query never panics and needs no **Runtime**.
- `Expr` is `Send`, `Sync`, `Debug` and `PartialEq`.
- `Expr` is opaque. You build it with `col`, `lit`, the text literal functions, the operators and the methods. You
  never match on its parts.
- A **Symbol** **Literal** lowers to the core's constant form, `(quote A)`, so it compares as a value and is never
  resolved as a **Global** or a column. This closes #26.
- A native **Literal** that holds a value the core would read as a **Null** (`i64::MIN`, NaN, an all-zero GUID, empty
  text) makes `execute` fail with an error. It never becomes a **Null** silently. A **Null** is written only as an element
  newtype's `NULL` (`I64::NULL`) or a text `NULL` (`Sym::NULL`), and a newtype **Literal** never fails at execute.
- The aggregates move into a public `expr` module. `col` and `lit` stay at the crate root.
- `stddev()`, `med()` and `dev()` take the core's names.
- Numbers work on either side of an operator.
- `order_by` takes an `Order`.
- Builders, **Expression** methods and **Table** methods that return a new table are `#[must_use]`.

## User Stories

1. As a service author, I want to build a query in my config loader before any **Runtime** exists, so that start-up
   code doesn't depend on the engine.
2. As a service author, I want to build a query on the calling thread and move it into `Runtime::scope`, so that the
   scope closure only runs it.
3. As a library author, I want to store an **Expression** in a struct field that is `Send`, so that my type stays
   `Send`.
4. As a test author, I want to build an **Expression** in a unit test with no **Scope**, so that the test runs fast and
   needs no engine.
5. As a test author, I want to assert that two **Expressions** are equal with `assert_eq!`, so that I can test the
   code that builds queries.
6. As an operator, I want to log a query with `{:?}`, so that I can see what ran when something goes wrong.
7. As a user filtering a **Symbol** column, I want `col("account").eq(sym("A"))` to match rows whose account is `A`,
   so that a **Symbol** comparison works as written (#26).
8. As a user, I want a **Symbol** **Literal** never to be resolved as a **Global** or as a column, so that a **Global**
   or a column named `A` can't change my query's result.
9. As a user, I want `col("x")` to name a column inside a query, to fall back to a **Global** when the table has no
   such column, and to name a **Global** outside a query, as the core's **Name** rule says, so that a value I bound
   with `rt.set_global` is reachable from a query.
10. As a user, I want to write `2i64 * col("price")` and `100i64 - col("discount")`, so that I can write arithmetic in
    the order I think it.
11. As a user, I want `col("x").stddev()`, `.med()` and `.dev()` to carry the core's operation names, so that what I
    read in the core's docs is what I type.
12. As a user who glob-imports the crate, I want no free function named `min` or `max` at its root, so that
    `std::cmp::{min, max}` keeps working in the same file.
13. As a user who prefers the core's prefix form, I want `expr::sum(col("x"))` to be available, so that I can mirror
    Rayfall's `(sum x)`.
14. As a user, I want `order_by(["price"], Order::Desc)`, so that a reader sees the direction without looking up a
    `bool`.
15. As a user, I want a warning when I call `t.insert_row(&row);` and drop the result, so that I don't believe `t`
    changed. (Rust does not fire `#[must_use]` through `?`, so `t.insert_row(&row)?;` stays silent. The warning covers
    the call without `?`.)
16. As a user, I want a warning when I build a `Select` or `Update` and never call `execute`, so that a query that
    does nothing doesn't slip through.
17. As a user, I want a warning when I call an **Expression** method and drop its result, so that `e.sum();` with no
    assignment is flagged.
18. As a user, I want every argument that takes an **Expression** to accept anything that converts into one (a number,
    a text literal, a vector of numbers, an element newtype's `NULL`), so that I don't wrap each **Literal** in `lit`.
19. As a user, I want a bare `&str` to be rejected where an **Expression** is expected, so that I state whether I mean
    a **Symbol**, a **String** or a column.
20. As a user, I want `lit` to remain available, so that I can make a **Literal** explicit when the context doesn't.
21. As a user, I want a **Literal** holding `i64::MIN`, NaN, an all-zero GUID or empty text to make `execute` fail
    with an error, so that a value I wrote never turns into a **Null**.
22. As a user, I want to write a **Null** **Literal** only as an element newtype's `NULL` (`I64::NULL`) or a text
    `NULL` (`Sym::NULL`, `Str::NULL`), so that a **Null** in a query is explicit and has one spelling, and I want any
    element newtype from [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time), such as `I64` or `Date`, to be a **Literal**
    directly, so that core data I read goes back into a query without a round trip through a native type.
23. As a user with a large literal list in a filter, I want the docs to tell me that the list is copied into the
    engine each time the query runs, so that I know the cost.
24. As a user who needs an engine object (a **Dict** from `eval`) inside a query, I want the docs to show binding it as
    a **Global** and naming it with `col`, so that I have a path that keeps the **Expression** plain data.
25. As a user who calls a bound **Native handler** or other **Global** function in a query, I want a public way to
    build that call, so that the capability today's public `Expr::Call` variant gives me survives the opaque `Expr`.
26. As a maintainer, I want `Expr`'s internal node kinds to be private, so that adding a **Literal** type or a node kind
    is not a breaking change.
27. As a maintainer, I want the lowering of an **Expression** to an engine object to happen in one place, so that
    quoting rules such as **Symbol** quoting live in one function.
28. As a user evaluating an **Expression** outside a table, I want `execute` to take the **Runtime token**, so that
    calling it off the **Scope thread** fails to compile.
29. As a user, I want a query that runs a `Select` or `Update` to keep its current shape (`t.select()...execute()`),
    so that only what changed in this release breaks.

## Implementation Decisions

- **Literal as data.** A **Literal** holds Rust data: booleans, the integer and float widths, **Symbol** text,
  **String** text, the element newtypes from [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time) (`I64`, `F64`, `Date`, `Guid`
  and the rest), vectors of each, and the newtype and text `NULL` constants for a **Null**. There is no `Option` literal
  form, so a **Null** has one spelling. A newtype **Literal** is already in the core's domain, so it converts into an
  `Expr` with `From` and never fails at execute. Native numbers follow [S07](07-value-kinds-and-conversions.md)'s (Value kinds and conversions) argument
  rule: only `i64`, `f64` and `bool` convert into `Expr` directly, so `col("p").gt(100)` compares with an i64, and any
  other width goes through its newtype. A native `i64` or `f64` converts with `From` and is checked when the query
  lowers it. No **Literal** variant holds an engine **Value**. Such a variant would
  make every `Expr` lose `Send`, which is the property this spec exists to give. A **Dict** or **Table** from the
  engine reaches a query by being bound as a **Global** and named with `col`.
- **Lowered forms.** Lowering happens in one crate-private function. Each **Literal** lowers as follows.

  | Literal | Lowered form |
  |---|---|
  | bool, integer, float, time, GUID, native or newtype | an atom of that type |
  | an element newtype's `NULL` | a typed **Null** atom of that type |
  | **Symbol** text | the list `(quote A)`, the core's constant form, never a bare symbol and never a symbol with only the quoted flag set |
  | **String** text | a **String** atom |
  | vector of numbers, times, GUIDs, native or newtype | a typed **Vector**, which evaluates to itself; nulls among newtypes are written through the core's own set-null call |
  | vector of **Symbols** | a typed symbol **Vector**, which evaluates to itself |
  | vector of **Strings** | a typed string **Vector**, never a **List**, because the core runs a **List** as a call |
  | `Sym::NULL` or `Str::NULL` | the empty **Symbol** or **String**, the core's text null |

  A native **Literal** whose value the core would read as a **Null** (integer and time MIN, NaN, an all-zero GUID,
  empty **Symbol** or **String** text) makes `execute` fail. A newtype **Literal** cannot, because [S08](08-element-values-nulls-text-time.md)'s `TryFrom`
  already refused that value when the newtype was made. It returns the error [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time)
  defines for a refused reserved value, naming the value and the **Literal**. Building the **Expression** stays
  infallible; the check runs when the query lowers it.
- **Text literals.** `sym("A")` builds a **Symbol** **Literal** and `string("A")` a **String** one; `string` also
  takes raw bytes. A **Name** is emitted only from `col`. A bare `&str` has no `Into<Expr>`.
- **When lowering runs.** The binding lowers an **Expression** only when the query runs, inside `Select::execute`,
  `Update::execute` and `Expr::execute`. Today's public `Expr::compile` goes; there is no public lowered form and no
  "prepare once" step. A prepare step can be added later without a break, if a measurement shows the per-run copy of
  large **Literals** matters.
- **Opaque `Expr`.** `Expr` becomes a struct with a private node type. Public construction uses `col`, `lit`, `sym`,
  `string`, `From<T> for Expr` for every **Literal** type, the operator traits and the methods.
- **Call constructor (inferred).** A public `expr::call(name, args)` builds a call to a **Global** function by
  **Name**, with arguments that convert into `Expr`. Today the public `Expr::Call` variant gives users this, so making
  `Expr` opaque without a constructor would drop it. [S10](10-lambda.md) (Lambda) builds `apply` on it.
- **Traits.** `Expr` implements `Clone`, `Debug` and `PartialEq`, and is `Send` and `Sync` by construction. `Debug`
  prints the tree in Rayfall form, using the lowered spelling: `col("account").eq(sym("A"))` prints as
  `(== account (quote A))`. Floats print with Rust's shortest round-trip form.
- **Conversions.** The crate's `IntoExpr` trait goes. Every parameter that took `impl IntoExpr` or a bare `Expr` takes
  `impl Into<Expr>`. `Expr::op` takes any iterator of `impl Into<Expr>`.
- **Aggregates.** A public `expr` module holds the free functions `sum`, `avg`, `count`, `min`, `max`, `first`,
  `last`, `med`, `distinct`, plus `dev` and `stddev`. They are no longer re-exported at the crate root. The `Expr`
  methods of the same names stay. `col` and `lit` stay at the root. (Inferred: the free `dev` and `stddev` are new, and
  the free `median` is renamed `med` to match the method and the core. The decision said the free functions keep their
  names; it also said the methods take the core's names, and two names for one operation would be worse.)
- **Core names.** `Expr::std` becomes `stddev`, `median` becomes `med`, `deviation` becomes `dev`.
- **Reversed operators.** `Add`, `Sub`, `Mul`, `Div` and `Rem` gain impls with a number on the left and `Expr` on the
  right, for each integer and float width. The existing `Expr`-on-the-left impls widen from `Expr` to any
  `Into<Expr>` right-hand side.
- **Order.** `pub enum Order { Asc, Desc }`, mirroring the core's `asc` and `desc`. `order_by(cols, order: Order)`
  replaces the `bool`.
- **`#[must_use]`.** It goes on `Select`, `Update`, every `Expr` method that returns `Expr`, and the **Table** methods
  that return a new **Table** (`update`, `insert_row`, `insert_columns`, `upsert_columns`, `head`, `tail`, `take`,
  the joins). The message names the effect, for example "returns a new table; the original is unchanged". Rust does
  not fire the lint through `?`, and the docs say so.
- **Runtime token.** `Expr::execute` takes `&Runtime`, as [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points) requires of every call
  that reaches the engine with no handle in hand. `Select` and `Update` start from a **Table** handle, which exists
  only on the **Scope thread**, so their `execute` does not take it.

## Testing Decisions

- A good test drives the public API only. It builds an **Expression**, runs it through a query, and checks rows or
  values. It never inspects the private node type.
- **Building without a runtime.** An integration test builds a non-trivial **Expression** (a comparison, an
  aggregate, a vector **Literal**, a **Symbol** **Literal**) on a thread with no **Scope**, moves it into
  `Runtime::scope`, and runs it against a table. A compile-time check asserts `Expr: Send + Sync`.
- **#26 regression.** #26's reproducer becomes a test. A table has a **Symbol** column `account` holding `A` and `B`
  and a second column named `A`. `col("account").eq(sym("A"))` returns exactly the one row whose account is `A`. A
  second case binds a **Global** named `A` first and asserts the result doesn't change.
- **Name rule.** A `Select` filters on `col("lim")` where `lim` is not a column, after `rt.set_global("lim", ..)`, and
  the **Global** is used. A second test binds a **Dict** as a **Global** and names it with `col` in a query (story 24).
- **Lowered forms.** One test per row of the lowering table, including a vector of **Strings** (it must not run as a
  call), an `I64::NULL` **Literal**, a `Sym::NULL` **Literal**, and a vector of newtypes with an `I64::NULL` element.
- **Reserved values.** A **Literal** of `i64::MIN`, of NaN and of empty **Symbol** text each make `execute` fail, and
  the error names the value.
- **Equality and Debug.** Two **Expressions** built the same way are equal; one differing **Literal** makes them
  unequal. The `Debug` output of `col("account").eq(sym("A"))` is exactly `(== account (quote A))`.
- **Reversed operators.** `2i64 * col("x")` and `col("x") * 2i64` give the same column.
- **Order.** `order_by(.., Order::Desc)` and `Order::Asc` sort as named.
- **Integer literals.** `col("p").gt(100)` lowers the `100` as an i64 **Atom**; a doctest pins it.
- **compile_fail doctests.** A bare `&str` passed where an **Expression** is expected; `None::<i64>` or an `i32`
  variable passed where an **Expression** is expected; matching on `Expr`'s parts; calling `Expr::execute` without a
  **Runtime token**. Each has a passing twin that compiles, as the crate's existing
  compile_fail doctests do.
- **`#[must_use]`.** compile_fail doctests carrying `#![deny(unused_must_use)]` call `t.insert_row(&row);`, build a
  `Select` without `execute`, and drop an `Expr` method's result. Doctests don't inherit CI's `-D warnings`, which is
  why each one denies the lint itself.
- **Prior art.** The existing expression, query and table integration tests cover the operators, aggregates and
  builders. Port them to the new names rather than writing parallel ones.

## Out of Scope

- A "prepare once" step that lowers an **Expression** a single time for repeated runs. Deferred until a measurement
  asks for it.
- An **Expression** **Literal** holding an arbitrary engine **Value**.
- Parsing an operation name from a string (`"sum".parse::<Operation>()`). Rejected as premature.
- Comparison operators through `PartialOrd`. `PartialOrd` must return `bool`, so comparisons stay methods (`gt`, `lt`
  and the rest), as in polars and DataFusion.
- Lambda calls inside queries. Owned by [S10](10-lambda.md) (Lambda), which builds on the call constructor defined here.
- The query-guide `within` example that doesn't compile today. [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint
  table) fixes it, since its gate can't pass with a failing doctest.

## Further Notes

- Depends on:
  - [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), so the query-guide pages compile and every rename
    here shows the docs it breaks;
  - [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points), for `Expr::execute(&Runtime)`;
  - [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), for the typed handles that lowering produces;
  - [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time), for the text literals, the time newtypes and the reserved-value error.
- Blocks:
  - [S10](10-lambda.md) (Lambda), whose `apply` builds on the call constructor;
  - [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release).
- Closes #26.
