# feat(lambda)!: Lambda is a value kind, called with plain Rust arguments

## Problem Statement

A **Lambda**, a function written in Rayfall and compiled by the **Runtime**, is exposed today as `rayforce::Fn`.

- **The name.** `use rayforce::Fn` hides the prelude's `Fn` trait in that file, so every `F: Fn()` bound there
  fails with "expected trait, found struct".
- **Calling it.** `add.call(&[Value::i64(10), Value::i64(32)])` makes you build each argument as an engine value by
  hand. Worse, `call` builds the list `[lambda, args...]` and evaluates it, so the evaluator treats each argument as
  code. A **Symbol** argument is looked up as a **Name** (`'A' undefined`, the bug of #26 again), and a **List**
  argument runs as a call.
- **Using it in a query.** `apply` takes an iterator of one item type. `add.apply((col("a"), 1i64))` doesn't exist,
  and `[col("a"), 1i64]` doesn't compile, so a column can't be mixed with a number.
- **Generated Globals.** To appear in a query, a **Lambda** is bound as a **Global** under a generated **Name** on
  its first `apply`. That **Global** is never removed. Each `Fn` value binds its own on first use, so a clone taken
  before the first `apply` binds a second one, and so does every `Fn::from_value` of the same **Lambda**. A
  long-running process that builds queries from fresh `Fn` values fills the **Runtime**'s environment, and each
  **Global** keeps its **Lambda** alive.
- **Creation.** `Fn::new` compiles source, and `Fn::from_global` reads a **Global**. Both reach the **Runtime**
  implicitly and panic off the **Scope thread**.

## Solution

A **Lambda** becomes one more **Kind** of **Value**, `Value<Lambda>`, under the generic handle from [S07](07-value-kinds-and-conversions.md) (Value kinds
and conversions). `rayforce::Fn` is gone.

- A **Lambda** only ever comes from evaluation: `rt.eval(src)`, `rt.get_global(name)`, an IPC reply or a **Native
  handler**'s argument. You type it with `try_into`, as every **Kind**. There is no constructor.
- `call` and `apply` accept a tuple, an array or a slice of plain Rust values. `add.call((10i64, 32i64))` and
  `add.apply((col("a"), 1i64))` both work. A **Symbol** argument is `sym("A")` and a **String** is `string("A")`.
  A column is `col("a")`.
- `call` quotes every argument, so an argument is always data and never code.
- Each **Lambda** object gets at most one generated **Global**, however many handles refer to it. The **Global** is
  removed when the last handle drops and nothing else in the engine refers to the **Lambda**.
- The argument count is not checked at compile time. A **Lambda** comes from text evaluated at run time, so the
  compiler can't know its arity. A wrong count fails with the core's `arity` error.
- `source()` and `meta()` go. `Display` prints what the core prints for a **Lambda**, the word `lambda`.

## User Stories

1. As a user, I want the **Lambda** type not to be called `Fn`, so that importing it doesn't break `F: Fn()` bounds
   in my file.
2. As a user, I want to get a **Lambda** with `rt.eval("(fn [x y] (+ x y))")?.try_into()?`, so that one conversion
   path serves every **Kind** and nothing new needs learning.
3. As a user, I want to turn a **Global** that holds a **Lambda** into a typed handle with
   `rt.get_global(name)?.ok_or(..)?.try_into()?`, so that reading a stored **Lambda** uses the same path.
4. As a user, I want the conversion to fail with a `Type` error naming the **Kind** it found, so that a wrong
   **Global** is easy to diagnose.
5. As a user, I want to call a **Lambda** with plain numbers, `add.call((10i64, 32i64))`, so that I don't build engine
   values by hand.
6. As a user, I want to pass a **Symbol** as `sym("A")` and a **String** as `string("A")` in a call, so that the text
   type is stated where it's used.
7. As a user, I want a **Symbol** argument to reach the **Lambda** as a **Symbol** even when no **Global** named `A`
   exists, so that `call` never looks an argument up as a **Name**.
8. As a user, I want a **List** argument to reach the **Lambda** as a **List**, so that `call` never runs an argument
   as code.
9. As a user, I want to pass an existing **Value** or a typed handle as a `call` argument, so that results of earlier
   calls can be fed back in.
10. As a user, I want to call a **Lambda** with an array or a slice when all arguments share a type, so that a variable
    number of arguments works.
11. As a user, I want to call a zero-argument **Lambda** with `()`, so that the empty case reads naturally.
12. As a user, I want to use a **Lambda** inside a query with `apply`, mixing columns and numbers in one call, so that
    `add.apply((col("a"), 1i64))` works.
13. As a user, I want `apply` to accept the same tuple, array and slice shapes as `call`, so that there's one rule to
    learn.
14. As a user, I want the **Expression** that `apply` returns to stay plain data, so that it keeps the `Send`,
    `Debug` and `PartialEq` that [S09](09-plain-data-expressions.md) (Plain-data expressions) gives every **Expression**.
15. As a long-running service, I want applying the same **Lambda** many times, through any number of clones, to take
    at most one environment slot, so that the **Runtime**'s environment doesn't fill with my request count.
16. As a long-running service, I want that slot freed once I drop the last handle to the **Lambda**, so that a
    **Lambda** I'm done with is freed.
17. As a user, I want an **Expression** that names a **Lambda** whose **Global** was removed to fail with the core's
    **Name** error when the query runs, so that a stale query fails loudly and never calls a different **Lambda**.
18. As a user, I want generated **Names** never to repeat within a process, so that a stale **Expression** can't reach
    a **Lambda** created later in the same or another **Runtime**.
19. As a user, I want the crate never to unbind a **Global** I rebound myself, even if it carries a generated
    **Name**, so that my own binding is never removed behind my back.
20. As a user, I want a wrong argument count to return the core's error from `call`, or from `execute` for `apply`, so
    that arity mistakes are reported, not silently padded.
21. As a user, I want a **Lambda** handle to clone cheaply and print through `Display` like any other **Value**, so
    that it behaves like the rest of the crate.
22. As a user, I want the docs to state the limits of generated **Globals** (environment slots, interned **Names**),
    so that a service that creates fresh **Lambdas** per request knows what grows.
23. As a test author, I want to check that generated **Globals** are removed, so that the leak can't come back
    unnoticed.

## Implementation Decisions

- **Kind, not a separate type.** The handle is `Value<Lambda>`, where `Lambda` is the zero-sized marker from [S07](07-value-kinds-and-conversions.md)
  (Value kinds and conversions). There is no `Fn` or wrapper struct. `Value<Lambda>` is one pointer, like every
  handle.
- **No constructor.** A **Lambda** comes only from evaluation and is typed with `TryFrom`. `Fn::new`,
  `Fn::from_value` and `Fn::from_global` go. Source text a user wants to keep is their own `String`. Today's check
  that source is a `(fn ...)` form goes with `Fn::new`; evaluating source is `rt.eval`'s job, with its own contract.
- **Arguments.** `call` and `apply` each take one generic argument bounded by a sealed conversion trait.
  - It is implemented for `()`, for tuples up to 8 elements, for arrays and `Vec`s, and for slices of a `Clone`
    element.
  - For `call`, each element converts into a **Value** through the conversions [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions)
    defines for arguments: typed handles, element newtypes, `i64`, `f64` and `bool`, their `Vec`, array and slice
    forms, and text from `sym` and `string`. Any other native width goes through its newtype. A native
    reserved value (`i64::MIN`, NaN, empty text) fails the conversion with the error [S08](08-element-values-nulls-text-time.md) (Element values: nulls,
    text, time) defines, and `call` returns it. A newtype argument, `I64::NULL` included,
    converts without a check.
  - For `apply`, each element converts into an **Expression** through `Into<Expr>`. An engine **Value** is not an
    `apply` argument, because an **Expression** holds no engine objects. Bind it as a **Global** and use `col`.

  Decision shape:

  ```rust
  impl Value<Lambda> {
      pub fn call(&self, args: impl IntoArgs<Value>) -> Result<Value>;
      pub fn apply(&self, args: impl IntoArgs<Expr>) -> Result<Expr>;
  }
  ```

  A bare `&str` doesn't convert, as [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time) decides for all text.
- **`call` quotes its arguments.** `call` builds `[lambda, (quote a1), (quote a2), ...]` and evaluates it. Each
  argument is wrapped in the core's constant form, so a **Symbol** is never looked up and a **List** never runs.
- **No arity in the type.** Nothing checks the argument count at compile time or before the core does.
- **One generated Global per Lambda object.**
  - The registry lives in the `Runtime` value that the **Scope thread** owns, which is dropped last at teardown. It
    maps an object address to its generated **Name** and holds no **Value**, so it keeps nothing alive.
  - `apply` looks the object up and binds a **Name** only when it has none. Every handle to the same object, clones
    and conversions included, shares that one **Name**.
  - Names come from the existing process-wide counter, so they never repeat.
- **Verify before use.** Before `apply` reuses a registered **Name**, and before the crate unbinds one, it checks that
  the environment still maps that **Name** to this object (`ray_env_get(name)` returns this object's address). Rayfall
  can rebind or delete a generated **Name**, and a freed address can be reused by a new object. On a mismatch the
  crate forgets the entry, binds a fresh **Name** if it was applying, and never unbinds.
- **Removal.**
  - Dropping any handle whose object is a **Lambda** consults the registry. That includes `Value<Any>`, not only
    `Value<Lambda>`. The check is one type-byte compare on every drop, then a lookup only for **Lambdas**.
  - When the drop leaves the generated **Global** as the only other reference (reference count 2 before the
    release: this handle and the **Global**) and the verification passes, the crate unbinds the **Global** and forgets
    the entry. That frees the **Lambda**.
  - Unbinding uses `ray_env_set(name, NULL)`, which deletes the environment slot. Rayfall's `(del name)` is not used,
    because restricted mode refuses it. A test pins the slot deletion, so a core change to that undocumented
    behaviour fails here first.
  - If the user also stored the **Lambda** in a **List** or under another **Global**, the engine still refers to it
    and its generated **Global** stays. The leak is then bounded by the number of **Lambda** objects, never by the
    number of calls.
- **Limits, documented on `apply`.**
  - The core's global environment has 1024 slots, and about 329 are taken at start-up. About 695 **Lambdas** can be in
    use by queries at once. Past that, `apply` returns the core's error.
  - The core never frees an interned **Symbol**. Each generated **Name** stays in the symbol table for the life of the
    process, so a service that applies a fresh **Lambda** object per request grows the symbol table by one entry per
    object, even though environment slots are freed.
- **Name lookups.** The **Expression** that `apply` returns refers to the **Lambda** by its **Name**, through the call
  constructor from [S09](09-plain-data-expressions.md) (Plain-data expressions). It stays plain data. When it runs after its **Lambda** was freed, or
  in another **Scope**, the core reports an undefined **Name**.
- **Printing.** The core prints a **Lambda** as the word `lambda` and refuses to round-trip it. `source()` goes,
  because a one-pointer handle has no room for the text. `Display` prints what the core prints. No core change is
  requested. If one is ever made, `Display` follows it without a breaking change.
- **`meta` goes.** The core answers `(meta (fn [x y] (+ x y)))` with `{type:?}`, which carries nothing about the
  **Lambda**.

## Testing Decisions

- A good test calls the public API and observes results or the **Runtime**'s environment. It never inspects the
  registry directly.
- **Calls.** `call` with a tuple of numbers, a mixed tuple holding a `sym`, an array, a slice, and `()` against a
  zero-argument **Lambda** each return the expected **Value**.
- **Quoting.** `call` with `sym("A")`, with no **Global** `A` bound, returns the **Symbol** `A`. `call` with a
  **List** argument receives the **List**, not the result of running it.
- **Reserved values.** `call((i64::MIN,))` returns an error and never reaches the **Lambda**.
- **apply.** A query that selects `add.apply((col("a"), 1i64))` returns `a + 1`. A second query mixes a `sym`
  argument with a **Symbol** column.
- **Conversion.** `try_into::<Value<Lambda>>()` on an `i64` **Value** fails with code `Type`, naming the **Kind**
  found.
- **Leak.** Count **Globals** with the core's own environment listing, read through `rt.eval` (`(count (env 0))` or
  `(.sys.env)`; a probe on the current core counted 329, then 330 after one `apply`, then 329 after the drop). The
  test applies one **Lambda** in a loop through several clones. It also binds the **Lambda** to a user **Global**,
  reads a handle back with `rt.get_global`, applies through it, then deletes the user **Global** with `rt.eval`. After
  every handle drops, the count is back to where it started. There is no fallback to a unit test.
- **Rebinding.** After `apply`, Rayfall rebinds the generated **Name** to another value. Dropping the last handle
  leaves that binding in place, and a later `apply` binds a fresh **Name**.
- **Unbind path.** A test pins that `ray_env_set(name, NULL)` removes the slot, so the count drops.
- **Stale Expression.** Build an **Expression** with `apply`, drop every handle to the **Lambda**, then run the query.
  It fails with the core's **Name** error.
- **Cross-scope.** `apply` in one scope, return the `Expr` (it is `Send`), and execute it in a second scope against a
  table. It fails with a **Name** error. This replaces today's test that read the generated **Name** out of
  `Expr::Call`, which the opaque `Expr` hides.
- **compile_fail doctests.** Passing a bare `&str` argument; using `rayforce::Fn`. Each has a passing twin.
- **Prior art.** The existing lambda integration tests and the lambda example are ported, not duplicated. The
  lifecycle test that caches a compiled **Lambda** in a `thread_local!` is ported to a
  `RefCell<Option<Value<Lambda>>>` filled inside the scope, since a `thread_local!` initializer has no **Runtime
  token**.

## Out of Scope

- A constructor for `Value<Lambda>`. A **Lambda** comes only from evaluation.
- Typed arity, such as a `Lambda<(i64, i64)>`. Rayfall is dynamic, so the type would be a promise nobody checks.
- Registering Rust closures as **Native handlers**. The core's function pointer carries no user data. That stays a
  type-based binding and is not part of this spec.
- Printing a **Lambda**'s source, and any core request for it.

## Further Notes

- Depends on:
  - [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), so the function docs page compiles;
  - [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points), for `rt.eval` and `rt.get_global` with the **Runtime token**;
  - [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), for `Value<Lambda>`, the marker, `TryFrom` and argument conversions;
  - [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time), for the text literals and the reserved-value error;
  - [S09](09-plain-data-expressions.md) (Plain-data expressions), for the call constructor and `Into<Expr>`.
- Blocks: [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release).
- The current code already reuses one generated **Name** per `Fn` value. The growth comes from removal never
  happening, and from clones and repeated conversions each binding their own.
- Run this after [S11](11-ipc-and-q-connections.md) (IPC and q connections), not beside it. Both touch the runtime module (the registry here, `Poll`
  storage there), the lifecycle tests and the crate root.
