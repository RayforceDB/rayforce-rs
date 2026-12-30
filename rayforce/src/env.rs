//! Native handlers: Rust functions bound into the global environment.
//!
//! A handler is a type that implements [`VaryFn`] (any number of arguments)
//! or [`UnaryFn`] (exactly one). [`Runtime::bind_vary`] and
//! [`Runtime::bind_unary`] bind it under a global name, and from then on
//! everything that calls that name calls the handler: Rayfall source run with
//! [`Runtime::eval`], a query, a request a client sends to
//! [`ipc::Wire::serve`](crate::ipc::Wire::serve), and a frame a q publisher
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
//!     fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
//!         println!("pushed frame with {} argument(s)", args.len());
//!         Ok(Value::null()) // an async push expects no reply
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
//! - Its `Ok` value is the call's answer. [`Value::null`] is the usual one
//!   when there is nothing to answer, as for an async push.
//! - Its `Err` is raised in the core as the call's error, with its code and
//!   message: the Rayfall caller sees it, `try` catches it, and
//!   [`Runtime::eval`] returns it. [`ErrorCode::Other`] and
//!   [`ErrorCode::Busy`] have no code in the core: they travel as `error`
//!   and `busy`, which read back as [`ErrorCode::Domain`], as any code the
//!   core does not know does.
//! - A message a peer pushes has no caller waiting for the answer, so its
//!   handler's `Err` reaches no one: the core frees it. On the native wire
//!   the core's query log, `(.sys.querylog)`, keeps its code, not its
//!   message, once `(.sys.querylog.enable 1)` turns the log on. While an
//!   [`ipc::Server`](crate::ipc::Server) is up, the core also prints the code
//!   on stderr. On the q wire its only trace is one line on stderr
//!   ([RayforceDB/rayforce-q#58](https://github.com/RayforceDB/rayforce-q/issues/58),
//!   [RayforceDB/rayforce-q#69](https://github.com/RayforceDB/rayforce-q/issues/69)).
//!   A request an [`ipc::Server`](crate::ipc::Server) serves keeps it in the
//!   request log, once
//!   [`ServeOptions::request_log`](crate::ipc::ServeOptions::request_log)
//!   turns the log on, as [`RequestEnd::error`](crate::ipc::RequestEnd::error);
//!   on the q wire and on a client connection nothing does, so a push
//!   handler catches its own failure and records it itself.
//! - A panic in it does not unwind into the core. The call fails with an
//!   error naming the handler's type and the panic's message, raised with
//!   the code `error`, which `try` catches as any other and
//!   [`Runtime::eval`] returns as [`ErrorCode::Domain`].
//! - A binding lasts until the name is bound again or the scope ends. The
//!   next scope starts with no handlers bound.
//!
//! The core's parallel map, `pmap`, calls a handler as `map` would, whatever
//! name it is bound under: [Reached from `pmap`](VaryFn#reached-from-pmap)
//! says how. A query calls a handler on a column, or in some places once per
//! row, whatever name it is bound under:
//! [Reached from a query](VaryFn#reached-from-a-query).
//!
//! # State, and a borrow across an engine call
//!
//! A handler keeps its state in a `thread_local!` (see below), most often in
//! a `RefCell`. An engine call it makes, an eval, a global set or a send, can
//! run handlers again before it returns, this one included: the eval may
//! call it, and a send serves the requests and pushes that arrive while it
//! waits. A borrow held across that call meets the nested call's borrow, and
//! `RefCell` panics, which fails the nested call. So take what the state
//! gives inside the borrow, let the borrow end, and only then call the
//! engine:
//!
//! ```
//! use std::cell::RefCell;
//! use rayforce::{env::UnaryFn, Runtime, Value};
//!
//! thread_local! {
//!     static SEEN: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
//! }
//!
//! struct Record;
//! impl UnaryFn for Record {
//!     fn call(rt: &Runtime, n: Value) -> rayforce::Result<Value> {
//!         let n = i64::try_from(&n)?;
//!         // The borrow ends with the closure, before the engine runs again.
//!         let total: i64 = SEEN.with_borrow_mut(|seen| {
//!             seen.push(n);
//!             seen.iter().sum()
//!         });
//!         rt.set_global("total", total)?;
//!         Ok(Value::null())
//!     }
//! }
//!
//! Runtime::scope(|rt| {
//!     rt.bind_unary::<Record>("record")?;
//!     rt.eval("(do (record 1) (record 2))")?;
//!     assert_eq!(i64::try_from(&rt.eval("total")?)?, 3);
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! The same handler that evaluates inside the borrow fails the call it
//! nests, whose borrow finds the first still held:
//!
//! ```
//! # use std::cell::RefCell;
//! # use rayforce::{env::UnaryFn, Runtime, Value};
//! # thread_local! {
//! #     static SEEN: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
//! # }
//! struct Nested;
//! impl UnaryFn for Nested {
//!     fn call(rt: &Runtime, n: Value) -> rayforce::Result<Value> {
//!         let n = i64::try_from(&n)?;
//!         SEEN.with_borrow_mut(|seen| {
//!             seen.push(n);
//!             // Wrong: the engine runs `nested` again while `seen` is held.
//!             if n == 1 { rt.eval("(nested 2)")?; }
//!             Ok(Value::null())
//!         })
//!     }
//! }
//!
//! Runtime::scope(|rt| {
//!     rt.bind_unary::<Nested>("nested")?;
//!     let err = rt.eval("(nested 1)").unwrap_err();
//!     assert!(err.to_string().contains("already borrowed"), "{err}");
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::Error>(())
//! ```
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

use std::any::Any;
use std::ffi::{c_int, CString};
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
/// one to keep it. Answer `Ok(Value::null())` when there is nothing to reply
/// with, which is the normal case for an async push, and an `Err` to fail
/// the call: the core raises it with its code and message.
///
/// ```
/// use rayforce::{env::VaryFn, Runtime, Value};
///
/// struct Upd;
/// impl VaryFn for Upd {
///     fn call(rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
///         // A dict-form publisher sends one argument, a tickerplant two.
///         let rows = match args {
///             [dict] => dict.clone(),
///             [_table_name, rows] => rows.clone(),
///             _ => return Ok(Value::null()),
///         };
///         // Keep the latest rows in a global the next query can read.
///         rt.set_global("last", rows)?;
///         Ok(Value::null())
///     }
/// }
///
/// Runtime::scope(|rt| {
///     rt.bind_vary::<Upd>("upd")?;
///     rt.eval("(upd 'trade [1 2 3])")?;
///     assert_eq!(rt.get_global("last")?.to_string(), "[1 2 3]");
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// # Reached from `pmap`
///
/// `pmap` calls a handler as `map` does: once per element, in order, on the
/// runtime's thread, with no worker thread running beside it. That holds
/// under any name, a pure builtin's such as `upper` included.
///
/// # Reached from a query
///
/// Binding a builtin's name replaces the builtin wherever that name is looked
/// up, queries included: `(select {u: (upper s) from: t})` calls the handler,
/// as do the [`Select`](crate::expr::Select) builder's own operations that
/// name it (`col("v").sum()` emits `(sum v)`). In a `select` the handler
/// takes the column whole, or only the rows `where:` keeps, and under `by:`
/// each group's rows, as `update` and a direct call give them. It is never an
/// aggregate: without `by:`, an atom it answers is repeated on every row,
/// where the core's `sum` gives one row.
///
/// The core may call it once per row instead, with the row's own cell: inside
/// an `if`, `and`, `or` or `try`, where only the rows that reach the call
/// make one, and in a `select` for a call with no argument. Which it does
/// depends on the query, so a handler that a query reaches takes an atom as
/// well as a vector, and does not count its calls.
///
/// # On the wire
///
/// A function travels by name, to a peer and through
/// [`Value::serialize`](crate::Value::serialize), and a builtin's name
/// always means the builtin: one that arrives is the core's own, whatever
/// is bound under its name here. A handler goes as the name of a global
/// that holds it, which the receiver looks up among its own globals. One
/// bound only under a builtin's name has no such name, and sending it fails
/// with [`ErrorCode::Domain`]; bind it under a name of its own too, or send
/// that name as a symbol.
///
/// # Open to implement
///
/// You implement this trait, so it is not sealed, and a later version adds
/// no required method to it.
///
pub trait VaryFn {
    /// Handle one call. `rt` is the runtime token, and `args` the call's
    /// arguments, lent for the call and empty for a call with none. The
    /// answer is the call's result.
    ///
    /// # Errors
    ///
    /// Whatever the handler refuses the call with: the core raises it as
    /// the call's error, with its code and message.
    fn call(rt: &Runtime, args: &[Value]) -> Result<Value>;
}

/// A handler bound with [`Runtime::bind_unary`]: exactly one argument.
///
/// Use it for handlers whose arity is not in doubt, such as a dict-form
/// publisher's `eod`, which it sends **synchronously**, so leaving it unbound
/// leaves the peer blocked waiting on a reply. A call with another number of arguments
/// fails with [`ErrorCode::Domain`] before the handler runs.
///
/// ```
/// use rayforce::{env::UnaryFn, Runtime, Value};
///
/// struct Eod;
/// impl UnaryFn for Eod {
///     fn call(_rt: &Runtime, date: Value) -> rayforce::Result<Value> {
///         println!("end of day {date}");
///         Ok(Value::null())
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
/// `pmap` and a query reach it as they reach a [`VaryFn`], and it travels as
/// one: see [Reached from `pmap`](VaryFn#reached-from-pmap),
/// [Reached from a query](VaryFn#reached-from-a-query) and
/// [On the wire](VaryFn#on-the-wire).
///
/// # Open to implement
///
/// You implement this trait, so it is not sealed, and a later version adds
/// no required method to it.
///
pub trait UnaryFn {
    /// Handle one call. `rt` is the runtime token, and `arg` the call's one
    /// argument, a new handle the handler may keep. The answer is the call's
    /// result.
    ///
    /// # Errors
    ///
    /// Whatever the handler refuses the call with: the core raises it as
    /// the call's error, with its code and message.
    fn call(rt: &Runtime, arg: Value) -> Result<Value>;
}

/// A handler's answer as the core's: the value, or its error raised as a
/// core error, and a panic as an error naming the handler and the panic.
///
/// A handler runs on the event loop with C frames on either side of it, and
/// unwinding through those is undefined. Catching the panic keeps one
/// malformed frame from taking the process down or wedging the stream, and
/// answering an error lets the caller tell it from a reply.
fn guard(name: &str, f: impl FnOnce() -> Result<Value>) -> *mut sys::ray_t {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v.into_raw(),
        Ok(Err(e)) => e.into_core(),
        Err(payload) => {
            let what = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("a payload that is not text");
            let e = Error::msg(
                ErrorCode::Other,
                format!("rayforce: handler `{name}` panicked: {what}"),
            );
            drop_payload(payload);
            e.into_core()
        }
    }
}

/// Drop a caught panic's payload, whose own `Drop` may panic: that second
/// panic is caught too, and its payload leaked rather than dropped, so
/// nothing unwinds into the core's frames.
fn drop_payload(payload: Box<dyn Any + Send>) {
    if let Err(again) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
        std::mem::forget(again);
    }
}

// The SAFETY comments below rest on the engine calling a handler on the
// runtime's thread with no pool dispatch running. `pmap` would break that,
// and `bind_name` says why it does not.
//
// Each trampoline still borrows the token first, so a call that reaches it on
// a pool worker anyway, with no token there, is refused with an error before
// it touches an argument.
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
            // runtime's thread, which `lend` checked, with no dispatch running
            // (the note on the trampolines).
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
                // runtime's thread, which `lend` checked, with no dispatch
                // running (the note on the trampolines).
                unsafe { Value::from_borrowed(arg) }
            };
            H::call(rt, v)
        })
    });
    answer.unwrap_or_else(|| off_the_runtime(name))
}

/// The answer to a handler called off the runtime's thread: an error naming
/// it, made without touching the call's arguments.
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
fn bind_obj(name: &str, f: *mut sys::ray_t) -> Result<()> {
    // `ray_fn_*` answers NULL, or an error *object* for an allocation failure.
    // SAFETY: `f` is null or the owned answer of `ray_fn_*`, so live, and
    // `is_err` reads it only past its null test.
    if f.is_null() || unsafe { raw::is_err(f) } {
        let e = if f.is_null() {
            Error::from(ErrorCode::Other)
        } else {
            // SAFETY: an owned error, which `from_obj` takes over and frees.
            unsafe { Error::from_obj(f) }
        };
        return Err(e.context(format_args!(
            "could not build a function object for `{name}`"
        )));
    }
    let id = match crate::text::intern(name) {
        Ok(id) => id,
        Err(e) => {
            // SAFETY: ends the reference `ray_fn_*` handed over, which
            // nothing else holds yet; `f` is not used after.
            unsafe { sys::ray_release(f) };
            return Err(e);
        }
    };
    // SAFETY: `f` is a live function object; the binder takes a reference of
    // its own when it stores it.
    let a = unsafe { sys::unstable::ray_env_bind(id, f) };
    // SAFETY: `f` is still live (released only below); the flat binder
    // also takes a reference of its own when it stores it.
    let b = unsafe { sys::unstable::ray_env_bind_flat(id, f) };
    // SAFETY: ends the reference `ray_fn_*` handed over; the bindings keep
    // their own, and `f` is not used after.
    unsafe { sys::ray_release(f) };
    // Both binders can refuse: `oom` once the global table is full, and
    // `type` for a dotted name whose prefix is bound to a non-dict (the
    // dotted binder only). Neither checks for a reserved name: the public
    // binders refuse one before they get here. Silently
    // returning Ok would leave the caller waiting for frames that dispatch
    // nowhere.
    let op = || format!("could not bind `{name}`");
    Error::check_code(a, op)?;
    Error::check_code(b, op)
}

/// [`Runtime::bind_vary`]'s implementation, past its refusal of a reserved
/// name. Requires a live
/// [`Runtime`] on this thread.
pub(crate) fn bind_vary<H: VaryFn>(name: &str) -> Result<()> {
    let obj_name = bind_name("Runtime::bind_vary", name)?;
    // SAFETY: on the runtime's thread (`bind_name` asserted it); `obj_name` is
    // NUL-terminated, and the core copies at most 13 bytes of it.
    let f = unsafe {
        sys::unstable::ray_fn_vary(
            obj_name.as_ptr(),
            sys::unstable::RAY_FN_NONE,
            Some(vary_trampoline::<H>),
        )
    };
    bind_obj(name, f)
}

/// Remove what [`bind_obj`] bound as `name`, from both of the places it
/// binds it. The IPC guard calls it for its own native function, whose
/// dotted name the core reserves, so Rayfall's `del` cannot remove it.
/// Requires a live [`Runtime`] on this thread.
pub(crate) fn unbind(name: &str) -> Result<()> {
    assert_on_runtime_thread("unbind");
    let id = crate::text::intern(name)?;
    // SAFETY: binding NULL removes the binding and releases the value it
    // held, which is the binders' own reference.
    let a = unsafe { sys::unstable::ray_env_bind(id, std::ptr::null_mut()) };
    // SAFETY: as above, for the flat binding.
    let b = unsafe { sys::unstable::ray_env_bind_flat(id, std::ptr::null_mut()) };
    let op = || format!("could not unbind `{name}`");
    Error::check_code(a, op)?;
    Error::check_code(b, op)
}

/// [`Runtime::bind_unary`]'s implementation, past its refusal of a reserved
/// name: the crate's own path, which the IPC guard calls to bind
/// `.serve.guard`. Requires a live [`Runtime`] on this thread.
pub(crate) fn bind_unary<H: UnaryFn>(name: &str) -> Result<()> {
    let obj_name = bind_name("Runtime::bind_unary", name)?;
    // SAFETY: on the runtime's thread (`bind_name` asserted it); `obj_name` is
    // NUL-terminated, and the core copies at most 13 bytes of it.
    let f = unsafe {
        sys::unstable::ray_fn_unary(
            obj_name.as_ptr(),
            sys::unstable::RAY_FN_NONE,
            Some(unary_trampoline::<H>),
        )
    };
    bind_obj(name, f)
}

/// Validate a binding name, on the runtime's own thread, and answer it as
/// the name the function object carries.
///
/// `ray_fn_*` allocates out of the engine heap, which is thread-local, so
/// calling either binder off that thread is a use-after-free rather than an
/// error the core reports. `api`, the public function, names a refusal.
///
/// The name does not decide where `pmap` runs the handler: the core runs on
/// its workers only a function it registered itself
/// (RayforceDB/rayforce#2577), so a handler named `upper` runs as `map` does,
/// on this thread. The tests in tests/it/runtime/env.rs named
/// `pmap_calls_a_*_as_map_does` fail if a handler runs in a dispatch again.
fn bind_name(api: &str, name: &str) -> Result<CString> {
    assert_on_runtime_thread(api);
    crate::runtime::refuse_empty_name(api, name)?;
    CString::new(name).map_err(|e| Error::nul("function name contains NUL", e))
}
