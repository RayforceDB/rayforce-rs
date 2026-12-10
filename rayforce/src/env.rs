//! Native handlers: Rust functions bound into the global environment.
//!
//! A handler is a type that implements [`VaryFn`] (any number of arguments)
//! or [`UnaryFn`] (exactly one). [`Runtime::bind_vary`] and
//! [`Runtime::bind_unary`] bind it under a global name, and from then on
//! everything that calls that name calls the handler: Rayfall source run with
//! [`Runtime::eval`], a query, a request a client sends to
//! [`Poll::serve_ipc`](crate::Poll::serve_ipc), and a frame a q publisher
//! pushes. When a q publisher pushes `` (`upd; payload) `` down an attached
//! [`crate::q::Subscription`], the event loop looks `upd` up in this
//! environment and calls whatever it finds. Binding a Rust function under that
//! name is how pushed data reaches Rust.
//!
//! ```
//! use rayforce::{env, Runtime, Value};
//!
//! struct OnUpd;
//! impl env::VaryFn for OnUpd {
//!     fn call(_rt: &Runtime, args: &[Value]) -> Value {
//!         println!("pushed frame with {} argument(s)", args.len());
//!         Value::null() // an async push expects no reply
//!     }
//! }
//!
//! Runtime::scope(|rt| {
//!     rt.bind_vary::<OnUpd>("upd")?;
//!     // What a q publisher's push does, from source:
//!     assert!(rt.eval("(upd 'trade 1)")?.is_null());
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # What a handler can rely on
//!
//! - It runs on the scope's thread and gets the runtime token, so it can
//!   evaluate, read and set globals, and build values.
//! - A [`VaryFn`]'s arguments are lent for the call: clone one to keep it. A
//!   [`UnaryFn`] gets its argument as a handle of its own.
//! - Its return value is the call's answer. [`Value::null`] is the usual one
//!   when there is nothing to answer, as for an async push.
//! - A panic in it does not unwind into the core. The call answers the null,
//!   and a line naming the handler's type goes to stderr.
//! - A binding lasts until the name is bound again or the scope ends. The
//!   next scope starts with no handlers bound.
//!
//! One exception is open, [#114]: the core's parallel map can reach a
//! handler bound under a builtin's name, and then the first two points hold
//! only in part. [Reached from `pmap`](VaryFn#reached-from-pmap) has the
//! details.
//!
//! [#114]: https://github.com/RayforceDB/rayforce-rs/issues/114
//!
//! # Why a trait and not a closure
//!
//! The core takes a bare C function pointer with no user-data argument, so
//! there is nowhere to put a closure's captured environment. Binding a *type*
//! instead sidesteps that: each `H` gets its own monomorphized trampoline, so
//! the function address itself carries the identity that a data pointer
//! normally would. State that a handler needs lives in a `static` or in a
//! `thread_local!`, which is the scope thread's own.
//!
//! The trampoline also owns the parts that are easy to get wrong: lending the
//! argument array without taking ownership of it, handing over the runtime
//! token, and catching a panic before it can unwind into C. Implementors write
//! ordinary safe Rust.

#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "re-enables, for this audited module, the lints lib.rs allows until the 2.0 \
              release; the release removes both"
)]

use std::ffi::{c_int, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

use rayforce_sys as sys;

use crate::error::{Error, ErrorCode, Result};
use crate::raw::{self, Raw};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::value::Value;

/// A handler bound with [`Runtime::bind_vary`]: any arity.
///
/// Prefer this over [`UnaryFn`] for a q push handler. The two peer kinds
/// disagree about arity: a dict-form publisher sends `` (`upd; dict) ``, one
/// argument, while a q tickerplant sends `` (`upd;`trade; tbl) ``, two. A
/// fixed arity does not error, it silently drops every frame from the other
/// kind, so one variadic binding is what serves both.
///
/// The handler gets the runtime token and the call's arguments, borrowed for
/// the call: match on their count and shape with a slice pattern, and clone
/// one to keep it. Return [`Value::null`] when there is nothing to reply with,
/// which is the normal case for an async push.
///
/// ```
/// use rayforce::{env::VaryFn, Runtime, Value};
///
/// struct Upd;
/// impl VaryFn for Upd {
///     fn call(rt: &Runtime, args: &[Value]) -> Value {
///         // A dict-form publisher sends one argument, a tickerplant two.
///         let rows = match args {
///             [dict] => dict.clone(),
///             [_table_name, rows] => rows.clone(),
///             _ => return Value::null(),
///         };
///         // Keep the latest rows in a global the next query can read.
///         if let Err(e) = rt.set_global("last", rows) {
///             eprintln!("upd: {e}");
///         }
///         Value::null()
///     }
/// }
///
/// Runtime::scope(|rt| {
///     rt.bind_vary::<Upd>("upd")?;
///     rt.eval("(upd 'trade [1 2 3])")?;
///     assert_eq!(rt.get_global("last")?.map(|v| v.to_string()).as_deref(), Some("[1 2 3]"));
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// # Reached from `pmap`
///
/// The core's parallel map calls a handler bound under one of its pure
/// builtins' names (`upper`, `reverse`) for each element. The handler runs
/// only on the runtime's thread, but it may run more than once for an element,
/// and in another order than `map` would call it. It also runs while the
/// map's other worker threads change the reference counts of values it
/// reads, which is unsound. That is an open bug in how the bindings meet
/// `pmap`, [#114].
/// Until it is fixed, do not bind a handler under a builtin's name, and make
/// one `pmap` can reach tolerate running again: one that appends, as an `upd`
/// does, would append twice.
///
/// [#114]: https://github.com/RayforceDB/rayforce-rs/issues/114
pub trait VaryFn {
    /// Handle one call: `rt` is the runtime token, and `args` the call's
    /// arguments, lent for the call and empty for a call with none. The
    /// answer is the call's result.
    fn call(rt: &Runtime, args: &[Value]) -> Value;
}

/// A handler bound with [`Runtime::bind_unary`]: exactly one argument.
///
/// For handlers whose arity is not in doubt: a dict-form publisher's `eod`, for
/// instance, which it sends **synchronously**, so leaving it unbound leaves the
/// peer blocked waiting on a reply. A call with another number of arguments
/// fails with [`ErrorCode::Domain`] before the handler runs.
///
/// ```
/// use rayforce::{env::UnaryFn, Runtime, Value};
///
/// struct Eod;
/// impl UnaryFn for Eod {
///     fn call(_rt: &Runtime, date: Value) -> Value {
///         println!("end of day {date}");
///         Value::null()
///     }
/// }
///
/// Runtime::scope(|rt| {
///     rt.bind_unary::<Eod>("eod")?;
///     assert!(rt.eval("(eod 2024.01.02)")?.is_null());
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// # Reached from `pmap`
///
/// The core's parallel map calls a handler bound under one of its pure
/// builtins' names (`upper`, `reverse`) for each element. The handler runs
/// only on the runtime's thread, but it may run more than once for an element,
/// and in another order than `map` would call it. It also runs while the
/// map's other worker threads change the reference counts of values it
/// reads, which is unsound. That is an open bug in how the bindings meet
/// `pmap`, [#114].
/// Until it is fixed, do not bind a handler under a builtin's name, and make
/// one `pmap` can reach tolerate running again: one that appends, as an `upd`
/// does, would append twice.
///
/// [#114]: https://github.com/RayforceDB/rayforce-rs/issues/114
pub trait UnaryFn {
    /// Handle one call: `rt` is the runtime token, and `arg` the call's one
    /// argument, a new handle the handler may keep. The answer is the call's
    /// result.
    fn call(rt: &Runtime, arg: Value) -> Value;
}

/// Turn a panic into a null reply.
///
/// A handler runs on the event loop with C frames on either side of it, and
/// unwinding through those is undefined. Swallowing the panic keeps one
/// malformed frame from taking the process down or wedging the stream.
fn guard(name: &str, f: impl FnOnce() -> Value) -> *mut sys::ray_t {
    if let Ok(v) = catch_unwind(AssertUnwindSafe(f)) {
        v.into_raw()
    } else {
        eprintln!("rayforce: handler `{name}` panicked; replying null");
        Value::null().into_raw()
    }
}

// Known open soundness bug: during a `pmap` dispatch the runtime's own thread
// runs as the pool's worker 0 and holds the token, so a handler runs there
// while workers 1..n run beside it. The handler can then change engine state
// the workers read (globals, the symbol table, the runtime's heap), and its
// reads of object headers overlap the workers' atomic count writes. The SAFETY
// comments below rest on the engine calling builtins on the runtime's thread
// with no dispatch running, which holds outside `pmap`.
//
// The workers reach a handler because `pmap_fnobj_ok` (src/ops/query.c) trusts
// a builtin by its name, and a handler takes the name it is bound under. So
// each trampoline borrows the token first: on workers 1..n there is none, and
// the call is refused with an error before it touches an argument. `pmap`
// frees that error on the worker and makes that element, and every one after
// it, again on the calling thread, as `map` would. Worker 0 may already have
// run the handler on some of those, so it can run twice for an element, out of
// `map`'s order; `VaryFn` and `UnaryFn` warn of that.
extern "C" fn vary_trampoline<H: VaryFn>(args: *mut *mut sys::ray_t, n: i64) -> *mut sys::ray_t {
    let name = std::any::type_name::<H>();
    let answer = Runtime::lend(|rt| {
        guard(name, || {
            let raw: &[Raw] = if args.is_null() || n <= 0 {
                &[]
            } else {
                // SAFETY: the engine calls a variadic builtin with `n` argument
                // pointers at `args` (`ray_vary_fn`), held for the call's
                // duration, which the borrow does not outlive.
                unsafe { std::slice::from_raw_parts(args, raw::to_usize(n)) }
            };
            // SAFETY: the engine holds each argument live for the call; on the
            // runtime's thread, which `lend` checked, where the engine calls
            // builtins outside `pmap` (the open bug noted on the trampolines).
            unsafe { Value::lend_slice(raw, |args| H::call(rt, args)) }
        })
    });
    answer.unwrap_or_else(|| off_the_runtime(name))
}

extern "C" fn unary_trampoline<H: UnaryFn>(arg: *mut sys::ray_t) -> *mut sys::ray_t {
    let name = std::any::type_name::<H>();
    let answer = Runtime::lend(|rt| {
        guard(name, || {
            let v = if arg.is_null() {
                Value::null()
            } else {
                // SAFETY: the engine's argument, live for the call; on the
                // runtime's thread, which `lend` checked, where the engine
                // calls builtins outside `pmap` (the open bug noted on the
                // trampolines).
                unsafe { Value::from_borrowed(arg) }
            };
            H::call(rt, v)
        })
    });
    answer.unwrap_or_else(|| off_the_runtime(name))
}

/// The answer to a handler called off the runtime's thread: an error naming
/// it, made without touching the call's arguments. What `pmap` does with it is
/// in the note on the trampolines.
fn off_the_runtime(name: &str) -> *mut sys::ray_t {
    let len = c_int::try_from(name.len()).unwrap_or(c_int::MAX);
    // SAFETY: NUL-terminated literals, and `%.*s` is given an `int` length
    // and a pointer to at least that many bytes of `name`. `ray_error` makes
    // the error on this thread's heap, which a pool worker has, and answers
    // an owned error (`RAY_OOM_OBJ` at worst) for the core to take.
    unsafe {
        sys::ray_error(
            c"domain".as_ptr(),
            c"rayforce: handler `%.*s` called off the runtime's thread".as_ptr(),
            len,
            name.as_ptr().cast::<std::ffi::c_char>(),
        )
    }
}

/// Bind an already-built function object under `name`.
///
/// Binds it **twice**, deliberately. `ray_env_bind` walks dotted-segment dicts
/// so `.foo.bar` nests properly; `ray_env_bind_flat` writes the fully-qualified
/// name straight into the global hash. rayforce-q's inbound dispatch resolves
/// against the flat binding, so a name bound only the first way is invisible to
/// a pushed frame. rayforce-q's own `embed/rayforce_q.c` calls both for the
/// same reason.
fn bind_obj(name: &str, c: &CStr, f: *mut sys::ray_t) -> Result<()> {
    let built = || format!("could not build a function object for `{name}`");
    if f.is_null() {
        return Err(Error::msg(ErrorCode::Other, built()));
    }
    // `ray_fn_*` reports allocation failure as an error *object*, not NULL.
    // SAFETY: `f` is not null, and the owned answer of `ray_fn_*`, so live.
    if unsafe { raw::is_err(f) } {
        // SAFETY: an owned error, which `from_obj` takes over and frees.
        return Err(unsafe { Error::from_obj(f) }.context(&built()));
    }
    // SAFETY: on the runtime's thread (`bind_name` asserted it); `c` holds
    // `name`'s bytes, `name.len()` of them, read during the call.
    let id = unsafe { sys::ray_sym_intern(c.as_ptr(), name.len()) };
    if id < 0 {
        // SAFETY: ends the reference `ray_fn_*` handed over, which nothing
        // else holds yet; `f` is not used after.
        unsafe { sys::ray_release(f) };
        return Err(Error::msg(
            ErrorCode::Oom,
            format!("could not bind `{name}`: the core could not intern its name"),
        ));
    }
    // SAFETY: `f` is a live function object; the binder takes a reference of
    // its own when it stores it.
    let a = unsafe { sys::ray_env_bind(id, f) };
    // SAFETY: `f` is still live (released only below); the flat binder
    // also takes a reference of its own when it stores it.
    let b = unsafe { sys::ray_env_bind_flat(id, f) };
    // SAFETY: ends the reference `ray_fn_*` handed over; the bindings keep
    // their own, and `f` is not used after.
    unsafe { sys::ray_release(f) };
    // Both binders can refuse: `oom` once the global table is full, and
    // `type` for a dotted name whose prefix is bound to a non-dict (the
    // dotted binder only). Neither checks for a reserved name. Silently
    // returning Ok would leave the caller waiting for frames that dispatch
    // nowhere.
    let op = || format!("could not bind `{name}`");
    Error::check_code(a, op)?;
    Error::check_code(b, op)
}

/// [`Runtime::bind_vary`]'s implementation. Requires a live
/// [`Runtime`] on this thread.
pub(crate) fn bind_vary<H: VaryFn>(name: &str) -> Result<()> {
    let c = bind_name("Runtime::bind_vary", name)?;
    // SAFETY: on the runtime's thread (`bind_name` asserted it); `c` is
    // NUL-terminated, and the core copies at most 13 bytes of it.
    let f = unsafe { sys::ray_fn_vary(c.as_ptr(), sys::RAY_FN_NONE, Some(vary_trampoline::<H>)) };
    bind_obj(name, &c, f)
}

/// [`Runtime::bind_unary`]'s implementation, which the IPC guard also calls.
/// Requires a live
/// [`Runtime`] on this thread.
pub(crate) fn bind_unary<H: UnaryFn>(name: &str) -> Result<()> {
    let c = bind_name("Runtime::bind_unary", name)?;
    // SAFETY: on the runtime's thread (`bind_name` asserted it); `c` is
    // NUL-terminated, and the core copies at most 13 bytes of it.
    let f = unsafe { sys::ray_fn_unary(c.as_ptr(), sys::RAY_FN_NONE, Some(unary_trampoline::<H>)) };
    bind_obj(name, &c, f)
}

/// Validate a binding name, on the runtime's own thread.
///
/// `ray_fn_*` allocates out of the engine heap, which is thread-local, so
/// calling either binder off that thread is a use-after-free rather than an
/// error the core reports. `api`, the public function, names a refusal.
fn bind_name(api: &str, name: &str) -> Result<CString> {
    assert_on_runtime_thread(api);
    if name.is_empty() {
        return Err(Error::msg(ErrorCode::Other, "function name is empty"));
    }
    CString::new(name).map_err(|e| Error::nul("function name contains NUL", e))
}
