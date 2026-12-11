# :material-cog-outline: Technical Details

This page explains how `rayforce` is put together: the crate layout, the value
handle, the threading model, and how results are materialized.

## :material-layers-outline: A two-crate workspace

The repository is a Cargo workspace with two crates:

| Crate | Purpose |
|---|---|
| `rayforce-sys` | Raw `unsafe` FFI. Runs [`bindgen`](https://github.com/rust-lang/rust-bindgen) over the core's `rayforce.h`, builds the RayforceDB core (`make lib`), and statically links `librayforce.a`. |
| `rayforce` | The safe, ergonomic API you depend on — values, tables, the query DSL, IPC, and serialization. |

You depend only on `rayforce`. The `rayforce-sys` crate exists to isolate the
generated bindings and the link step; the safe layer is a thin wrapper over it.

## :material-tag-multiple-outline: `Value` — a refcounted RAII handle

Everything the engine holds — an integer atom, a float vector, a dictionary, a
whole table — is a [`Value`](../documentation/data-types/values.md). A `Value` is
a thin handle onto memory owned by the engine, with reference-counted lifetime
managed by Rust's RAII:

- **`Clone`** retains: it bumps the engine refcount and hands back another handle
  to the same payload. Cloning never copies data.
- **`Drop`** releases: it decrements the refcount; the engine frees the payload
  when the last handle goes away.

```rust
use rayforce::types::{Vector, I64};
use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    let a = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
    let b = a.clone();   // same payload, refcount += 1
    drop(b);             // refcount -= 1; `a` still valid
    assert_eq!(a.iter().map(I64::get).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Because lifetime is handled for you, there is no manual `free` and no
use-after-free: `Drop` keeps handles honest.

That refcount governs the *object*. The *heap* those objects live in is a
separate matter: `ray_runtime_destroy` unmaps every pool without consulting any
object's refcount, so an object with five handles is unmapped exactly like one
with one. Nothing checked at the point of use could make a surviving handle safe
— the pointer is what became invalid. Instead the runtime's life is bounded so
such a handle is never produced; see below.

## :material-cpu-64-bit: Single runtime, single thread, `!Send`

The RayforceDB core runs on a single thread with a thread-local VM and permits
**one live `Runtime` per process**. To make this safe in Rust:

- `Runtime::scope(|rt| …)` is the only way in. It starts a thread, creates
  the runtime on it, and runs your closure there with a `&Runtime`, which you
  cannot drop or move out of. It returns once that thread has ended and taken
  the runtime with it, on the error path and on unwind alike. Everything built
  inside, values kept in a `thread_local!` included, is dropped first.
- `Value` of every kind, `Poll`, `ipc::Connection` and `q::Connection` are
  **`!Send`** and **`!Sync`**. They cannot be moved or shared across
  threads, which statically prevents you from touching the engine from a
  thread other than the one that owns the runtime.

```rust
use rayforce::{Runtime, Value};

Runtime::scope(|_rt| {
    let v = Value::try_from(42)?;
    // `v` stays on this thread — it is !Send by design.
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

### What keeps a `Value` inside its scope

The same `!Send` marker, read as a bound. `Runtime::scope` requires `Send` of
its return type and of the closure, and nothing engine-backed satisfies it:

```rust compile_fail
# use rayforce::Runtime;
// Returning one: rejected, `Value` is !Send.
let v = Runtime::scope(|rt| rt.eval("(+ 1 1)"))?;
# Ok::<(), rayforce::Error>(())
```

```rust compile_fail
# use rayforce::Runtime;
// Assigning one outward: rejected too — a closure is Send only if every
// capture is, and this one captures `&mut Option<Value>`.
let mut out = None;
Runtime::scope(|rt| { out = Some(rt.eval("1")?); Ok(()) })?;
# Ok::<(), rayforce::Error>(())
```

```rust
use rayforce::types::{Vector, I64};
use rayforce::Runtime;

// Extracting plain data is the way through.
let sum = Runtime::scope(|rt| Ok(i64::try_from(&rt.eval("(+ 1 1)")?)?))?;
assert_eq!(sum, 2);
# Ok::<(), rayforce::Error>(())
```

Both rejections read `required by a bound in Runtime::scope`. The cost is that
an unrelated `!Send` capture, an `Rc` or a `RefCell` borrow, is refused too,
since the closure runs on another thread; construct such values inside the
closure, or move them in.

A borrow of engine memory cannot leave the closure either. The zero-copy reads,
`with_slice` on a vector and `with_text` on text, lend the memory to a closure
for that call alone, as `LocalKey::with` does, and every other read copies. So
not even a `Value` leaked with `Box::leak` lends a borrow past the scope: until
2.0, `as_slice()` returned one that was `'static` and `Send`, which left the
closure and read memory the runtime no longer owned
([#113](https://github.com/RayforceDB/rayforce-rs/issues/113), fixed in
2.0).

A `thread_local!` cache inside the closure, a compiled `Value<Lambda>` for
instance, works for the whole scope and starts empty in the next one. The thread
changes a few other things: the closure does not see the calling thread's
thread-locals, a reentrant lock the caller holds, such as
`io::stdout().lock()`, hangs the scope once the closure takes it, and the
thread's stack comes from the process stack limit, up to 1 GiB, or from
`RUST_MIN_STACK`. The full list is under
*What the thread changes* in the
[`Runtime::scope` documentation](https://docs.rs/rayforce/2/rayforce/struct.Runtime.html#method.scope),
and the teardown order under *Teardown* beside it.

Evaluating, binding a handler, decoding a q response and loading a table from
files all take the `&Runtime` the closure receives, which cannot reach another
thread, so calling one from a thread spawned inside the scope does not
compile. A value constructor such as `Value::try_from(42)` takes no runtime: called on
a thread with no live runtime, it panics rather than working against a
runtime nobody owns. A nested `Runtime::scope` returns an error rather than
starting a second runtime, and so does one called while another thread's scope
runs. The nested one, a bug, is `ErrorCode::Other`. The other is
`ErrorCode::Limit`: a retry gets the runtime once that scope ends, though never
from a thread that scope waits on, as by `join`.

!!! note "Why single-thread?"
    The engine's VM state is thread-local. Rather than hide this behind locks,
    the bindings surface it directly: `!Send`/`!Sync` turns a runtime invariant
    into a compile-time guarantee, and the cost of crossing a thread boundary
    is simply never paid.

## :material-lightning-bolt-outline: Lazy result materialization

Some operations — aggregations in particular — produce results lazily inside the
engine. The safe API always materializes them for you before handing back a
`Value`: by the time `execute()` or `rt.eval()` returns, you hold a concrete value.
You never observe an unmaterialized result.

## :material-content-copy: Zero-copy reads

Reading a numeric vector back into Rust is zero-copy. On a
`Value<Vector<I64>>` (or any fixed-width element type), `with_slice(f)` lends
`f` a `&[I64]` that borrows directly from engine-owned memory — no per-element
conversion, no intermediate `Vec`. `I64` is the core's i64 as it is stored,
null included, and its `get()` answers `None` for the null:

```rust
use rayforce::types::{Vector, F64};
use rayforce::{Runtime, Value};
Runtime::scope(|_rt| {
    let prices = Value::<Vector<F64>>::try_from([100.0f64, 200.0, 110.0])?;
    // borrows engine memory, no copy
    let total: f64 = prices.with_slice(|xs: &[F64]| xs.iter().filter_map(|x| x.get()).sum());
    assert_eq!(total, 410.0);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

The same applies to temporal, boolean and GUID vectors: `with_slice` on a
`Value<Vector<Date>>` lends a `&[Date]`, on a `Value<Vector<B8>>` a `&[B8]`, one
byte per element.

The slice lives for the closure's call only, so it cannot outlive the runtime
that owns the memory. That is the trade: a helper cannot return a view and a
struct cannot hold one. Pass the work in as a closure, or copy the elements out
with `iter()`, `get(i)` or `with_slice(<[_]>::to_vec)`.

## :material-arrow-right: Next steps

- [:octicons-database-16: Data Types](../documentation/data-types/overview.md) —
  the full value model.
- [:material-file-document: Documentation overview](../documentation/overview.md).
