# feat(runtime)!: engine calls take the runtime token

## Problem Statement

The **Runtime** lives on its **Scope thread**, and everything it owns must be used there. A handle cannot leave
that thread, because handles are `!Send`. But a dozen entry points hold no handle at all. They find the runtime
through the current thread when they run:

- `eval`, `eval_value`, `get_global` and `set_global`, as free functions;
- `env::bind_vary` and `env::bind_unary`;
- `q::decode_response` and `q::decode_response_cols`;
- `Table::read_csv`, `Table::load_splayed` and `Table::load_parted`;
- `Poll::install`.

Nothing stops a thread spawned inside the scope from calling one of them. The code compiles, then panics at run
time. Three of them (`bind_vary`, `bind_unary` and `Poll::install`) return an error instead, so the same mistake fails
two ways. The q decode functions are the likeliest to be misused: they decode bytes a caller read from a socket, and
the natural design puts that socket on a worker thread. Their docs say the call must run on the runtime's thread,
but only a panic enforces it.

There are also two routes to the same call. `eval`, `get_global` and `set_global` exist both as free functions and as
`Runtime` methods that forward to them. `on_runtime_thread()` is public and returns a bool, which tells a caller
whether a later call would panic but gives them nothing to make the call with.

About 45 public functions can panic, and none of them has a `# Panics` section. Six methods assert the thread
although their receiver already proves it: subscription attach, q serving on a poll, starting an IPC server, and
`Value::format`, `Value::serialize` and `Value::frame_len`.

A **Native handler** gets its arguments as an `Args` wrapper over the core's argument array, and no way to reach the
runtime except the ambient free functions.

## Solution

Every engine entry point that holds no handle takes the **Runtime token**, either as a method on `Runtime` or as an
`rt: &Runtime` argument. `Runtime` is `!Send` and `!Sync`, so a `&Runtime` cannot reach another thread, and calling
any of these from the wrong thread becomes a compile error. No type gains a lifetime parameter. The only borrow is
the `&Runtime` the scope closure already receives.

The free functions become crate-private, so each call has one public route. `on_runtime_thread()` goes. A **Native
handler** receives the runtime token as an argument, and its arguments as a plain `&[Value]`.

Value constructors such as `Value::i64(5)` keep their run-time check. Giving them a token would change about 600 call
sites and rule out `From<i64> for Value`. The panic rule is documented once on `Runtime`, and each function that can
still panic links to it from a `# Panics` section.

## User Stories

1. As a caller, I want `rt.eval(src)`, so that evaluating Rayfall needs the runtime I was given and cannot happen on the wrong thread.
2. As a caller, I want capturing `rt` in a spawned thread to fail to compile, so that I find the mistake in the editor and not in production.
3. As a caller, I want one public way to evaluate, read a **Global** and set one, so that I do not have to pick between a function and a method that do the same thing.
4. As a caller, I want `rt.get_global(name)` to return `Ok(None)` for an unbound **Name**, so that "not bound" is an answer and not an error, as with `HashMap::get`.
5. As a caller, I want `rt.set_global(name, value)`, so that binding a Global needs the runtime too.
6. As a caller, I want `rt.eval_value(ast)`, so that evaluating a parsed expression has the same shape as evaluating source.
7. As a caller binding a Native handler, I want `rt.bind_vary::<H>(name)` and `rt.bind_unary::<H>(name)`, so that binding needs the runtime it binds into.
8. As a Native handler author, I want my handler to receive `rt`, so that it can evaluate, read Globals and build values without reaching for an ambient runtime.
9. As a caller decoding a q response, I want the decode functions to take `rt`, so that decoding on a worker thread is a compile error and not a panic.
10. As a caller loading data, I want reading a CSV and loading splayed or parted tables to take `rt`, so that file loading obeys the same rule.
11. As a caller using the **Event loop**, I want `rt.poll()` in place of `Poll::install()`, so that the loop is fetched from the runtime that owns it.
12. As a Native handler author, I want my arguments as `&[Value]`, so that I can match on their count and shape with a slice pattern.
13. As a caller, I want every off-thread call to fail the same way, so that I do not have to learn which calls panic and which return an error.
14. As a reader of the docs, I want the panic rule stated once on `Runtime`, so that I learn it in one place.
15. As a reader of the docs, I want every function that can still panic to carry a `# Panics` section linking to that rule, so that I know before I call it.
16. As a caller holding a handle, I want methods whose receiver already proves the thread to keep their check only in debug builds, so that release builds check once, at the boundary.
17. As a maintainer, I want `on_runtime_thread()` removed, so that no public API hands out ambient access the token was meant to replace.
18. As a caller, I want no lifetime parameter on any type for this, so that my structs and caches stay as simple as before.

## Implementation Decisions

- The shape of the moved entry points (decision; argument and return types are those of the crate when this lands,
  and [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions) and [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time) change them later):

  ```rust
  impl Runtime {
      pub fn eval(&self, src: &str) -> Result<Value>;
      pub fn eval_value(&self, ast: &Value) -> Result<Value>;
      pub fn get_global(&self, name: &str) -> Result<Option<Value>>;
      pub fn set_global(&self, name: &str, value: &Value) -> Result<()>;
      pub fn bind_vary<H: VaryFn>(&self, name: &str) -> Result<()>;
      pub fn bind_unary<H: UnaryFn>(&self, name: &str) -> Result<()>;
      pub fn poll(&self) -> Result<Poll>;
  }

  pub trait VaryFn  { fn call(rt: &Runtime, args: &[Value]) -> Value; }
  pub trait UnaryFn { fn call(rt: &Runtime, arg: Value) -> Value; }
  ```

- The `Args` type is removed. `Value` becomes `#[repr(transparent)]` over its pointer, so the core's argument array
  can be borrowed as `&[Value]` without a copy. The core's contract says an argument is never a C NULL, but only
  debug and hardened core builds assert it. So the trampoline always scans the array first. If any entry is null, it
  builds an owned list with the null singleton in that place and lends a slice of that. The handler never sees a
  null pointer either way.

- Functions owned by another type keep their owner and gain an `rt: &Runtime` first argument: the q decode
  functions and table loading from files. The Lambda constructors `Fn::new` and `Fn::from_global` are not touched
  here. [S10](10-lambda.md) (Lambda) removes them, because a Lambda only ever comes from evaluation.
- `rt.poll()` gets or creates the runtime's Event loop, as `Poll::install()` does today. Its closed-loop error stays.
  Its off-thread error branch disappears, because the token makes that state unreachable.
- The free functions stay in the crate as `pub(crate)`. Internal callers such as the serve watcher's hooks keep
  using them.
- How a handler gets its token. The scope already keeps its `Runtime` in a thread-local on the Scope thread. The
  trampoline that calls a Native handler borrows the token from that thread-local; it never builds a `Runtime` of
  its own, since `Runtime` has a `Drop` that destroys the engine.
- The core may call a builtin-typed function on a pool worker. Its parallel map runs a function whose own name is on
  its list of pure builtins on the worker threads, so a Rust handler bound under such a name (`upper`, `reverse`)
  would run there. The trampoline therefore checks the thread before it lends the token. Off the Scope thread it
  hands no token, calls no handler, and returns an error naming the handler. A token cannot be forged on a worker.
- The token methods keep the run-time thread check the free functions have today. The token makes a wrong-thread
  call a compile error for callers, and the check stays as a second line behind the trampoline.
- `on_runtime_thread()` is removed with nothing in its place. A `Runtime::with_current` for code that holds no token
  was considered and deferred. It would reopen ambient access, nobody has a case for it, and adding it later breaks
  nothing.
- No `'rt` lifetime parameter appears on `Value` or on any other handle. A branded lifetime would make a
  `thread_local!` cache of a compiled Lambda impossible, put a lifetime on about two thirds of the public functions,
  and force callbacks from C to invent one. The scope's thread plus the token gives the same thread guarantee without
  them. The type-level brand was weighed and rejected for these reasons.
- The panic rule: an engine-backed constructor or formatter called on a thread with no live Runtime panics, and the
  message names the call. The rule is documented once on `Runtime`. Each such function carries a `# Panics` section
  that links there.
- The assertions in subscription attach, q serving on a poll, starting an IPC server, `Value::format`,
  `Value::serialize` and `Value::frame_len` become debug assertions, because their receiver proves the thread.
- Connecting, for both Rayforce IPC and q, also moves onto the token. [S11](11-ipc-and-q-connections.md) (IPC and q connections) does that, because
  it reshapes those signatures anyway.

## Testing Decisions

- A `compile_fail` doctest captures `rt` in `std::thread::scope` and calls `rt.eval` on the spawned thread, and must
  fail to compile. A second one does the same with a decode function. Each has a control doctest beside it, the same
  code on the scope's own thread, which must compile, so the `compile_fail` cannot pass for an unrelated reason. Prior
  art: the existing `compile_fail` doctests in the runtime module that keep handles inside a scope.
- An integration test checks that `get_global` returns `Ok(None)` for an unbound Name and `Ok(Some(..))` after
  `set_global`.
- An integration test binds a Native handler, calls it from Rayfall, and checks that the handler can evaluate through
  the `rt` it receives, and that a slice pattern over its `&[Value]` sees the right count of arguments.
- A test binds a handler under a name the core treats as a pure builtin, drives it through the core's parallel map,
  and checks that a call off the Scope thread returns an error and never runs the handler.
- `on_runtime_thread()` is the oracle in several soundness tests today: the lifecycle tests, the lifecycle fuzz tests
  (thread-local destructors during teardown), the runtime tests and the q subscription tests. A shared test helper
  replaces it, built on the public API alone: it catches the unwind of a value constructor and reports whether the
  call succeeded. [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions) updates the constructor it uses.
- The no-runtime test keeps checking that a value constructor panics with a message naming the call.
- Every existing test moves to the method or token form. No test keeps a free-function call.
- Prior art: the runtime, lifecycle, soundness and no-runtime tests.

## Out of Scope

- A runtime token on value constructors. It was weighed (about 600 call sites, and no `From` impls) and declined.
- A branded `'rt` lifetime on handles.
- `Runtime::with_current`.
- The connect entry points. [S11](11-ipc-and-q-connections.md) (IPC and q connections) moves them.
- Renaming `Fn` to `Lambda`. [S10](10-lambda.md) (Lambda) does that.
- Removing `Fn::new` and `Fn::from_global`. [S10](10-lambda.md) (Lambda) does that.

## Further Notes

- Depends on: [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), [S05](05-error-type.md) (Error type).
- Blocks: [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), [S09](09-plain-data-expressions.md) (Plain-data expressions), [S10](10-lambda.md) (Lambda), [S11](11-ipc-and-q-connections.md) (IPC and q connections),
  [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release). They write their signatures against the token form.
- `set_global` takes `&Value` here. [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions) then moves it, with every other argument that
  accepts a value, to its argument rule: `impl TryInto<Value, Error: Into<Error>>`.

### Delivery

One pull request. Seam: the `compile_fail` doctests with their controls, plus the integration tests for globals and
Native handlers.
