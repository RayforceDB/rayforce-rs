//! Runtime lifecycle and evaluation entry points.
//!
//! The core permits exactly one live runtime per process and pins it to the
//! creating thread (thread-local VM). [`Runtime::scope`] is the only way to get
//! one.
//!
//! # A runtime lives on its scope's thread and dies with it
//!
//! `Runtime::scope` starts a thread, creates the runtime on it, runs your
//! closure there, and returns once that thread has ended and taken the runtime
//! with it. A thread never hosts a second runtime.
//!
//! That shape is what keeps the crate sound. The core's header says what a
//! runtime gave out is valid until `ray_runtime_destroy`, whatever its
//! reference count (`include/rayforce.h`, RayforceDB/rayforce#2340): the
//! call unmaps the engine heap, so a [`Value`] that outlived its runtime
//! would point into unmapped address space, or, once the next runtime's heap
//! lands at the same addresses, at that runtime's objects. No handle
//! outlives its runtime:
//!
//! - the bounds on [`Runtime::scope`] stop a handle leaving the closure by
//!   return or by capture;
//! - every handle is `!Send`, so none reaches another thread;
//! - a handle kept in a `thread_local!` belongs to the scope's thread, whose
//!   thread-locals are dropped before its runtime is destroyed. The teardown
//!   order is on [`Runtime::scope`].
//!
//! So a `thread_local!` cache of a compiled [`crate::types::Lambda`] works for the
//! whole scope, and the next scope starts with it empty.
//!
//! The last point holds on Linux and macOS only. It rests on a thread's
//! thread-locals being dropped newest first, which `std` leaves unspecified.
//! With glibc, `std` registers each destructor through glibc's
//! `__cxa_thread_atexit_impl`, which runs them newest first. On musl and
//! macOS, `std` keeps its own destructor list and runs it from the end, so
//! there the order rests on `std`'s implementation, not on anything it
//! promises.
//! The crate does not compile for any other target, so adding one starts with
//! checking that order there.
//!
//! A borrow of the engine's memory is lent to a closure, never returned, so
//! not even a value leaked with `Box::leak` lends one past the scope
//! ([#113], fixed in 2.0). [`Runtime::scope`] lists the routes it closes.
//!
//! A thread spawned inside the scope captures nothing engine-backed, so it is
//! `Send`, but it has no runtime. An engine call that holds no handle takes
//! the [runtime token](Runtime#the-runtime-token), which cannot reach that
//! thread, so the call does not compile there. A value constructor takes no
//! token and panics there instead, by [the panic rule](Runtime#the-panic-rule).
//!
//! [#113]: https://github.com/RayforceDB/rayforce-rs/issues/113

use crate::env::{UnaryFn, VaryFn};
use crate::error::{owned_materialized, Error, ErrorCode, Result};
use crate::poll::Poll;
use crate::types::lambda::Lambdas;
use crate::types::Kind;
use crate::value::Value;
use rayforce_sys as sys;
use std::cell::{Cell, OnceCell};
use std::ffi::CString;
use std::marker::PhantomData;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::thread;

// The supported targets are also listed in deny.toml's `targets`, README.md,
// docs/docs/content/get-started/installation.md and this module's docs. A
// target added here goes in each of them too.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!(
    "rayforce builds for Linux and macOS only. A scope is sound only if its \
     thread's thread-locals are dropped newest first, an order std leaves \
     unspecified and these two targets are known to keep (see the `runtime` \
     module docs)"
);

/// Does a runtime exist anywhere in this process? The core permits exactly one,
/// and does nothing to enforce it: `__RUNTIME` (core `src/core/runtime.c`) is a
/// plain global that a second `ray_runtime_create` would overwrite in silence.
/// The compare-exchange in [`Runtime::new`] is the only refusal, so this flag
/// must stay process-wide.
static LIVE: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The runtime of this scope thread. The first thread-local the thread
    /// touches, and thread-locals are dropped newest first (the module docs
    /// say where), those first touched while others are being dropped
    /// included, so this one is dropped last:
    /// every handle the closure kept in a `thread_local!` is released while
    /// the runtime is still alive. Its `Drop` is step 3 of
    /// [teardown](Runtime::scope).
    ///
    /// A thread spawn hook (`std::thread::add_spawn_hook`, behind the
    /// unstable `thread_spawn_hook`) runs before the closure, so a
    /// thread-local it touches comes before this one and is dropped after
    /// it. A handle the closure later puts there outlives the runtime.
    static RUNTIME: OnceCell<Runtime> = const { OnceCell::new() };

    /// Where this thread is in its runtime's life: whether it owns the
    /// runtime ([`on_runtime_thread`]) and whether its event loop is open
    /// ([`loop_open`]) are both read from it. No destructor, so it stays
    /// readable while other thread-locals are being dropped.
    ///
    /// Owning the runtime is a separate question from [`LIVE`], and the one
    /// every engine call has to ask. The core's VM and heap are both
    /// thread-local, `__VM` (`src/core/runtime.c`) and `ray_tl_heap`
    /// (`src/mem/heap.c`), so a call from any other thread finds them null.
    /// `ray_eval_str` dereferences `__VM` with no check, and `ray_alloc`
    /// quietly maps a fresh per-thread heap that no `ray_runtime_destroy` will
    /// ever unmap. Neither is caught by a process-wide flag, because by then
    /// the process *does* have a runtime.
    static PHASE: Cell<Phase> = const { Cell::new(Phase::Absent) };
}

/// Where a thread is in its runtime's life. One value, so an open loop always
/// means the thread owns the runtime.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No runtime on this thread.
    Absent,
    /// The runtime is live and its event loop open.
    Open,
    /// Step 1 of [teardown](Runtime::scope) is destroying the loop, close
    /// hooks included.
    Closing,
    /// Step 1 is done. The runtime is still live.
    Closed,
    /// Step 3 destroyed the runtime. The thread is ending, and never hosts
    /// another.
    Destroyed,
}

impl Phase {
    /// Does the thread own a live runtime? From create until step 3 of
    /// teardown destroys it.
    fn owns_runtime(self) -> bool {
        matches!(self, Self::Open | Self::Closing | Self::Closed)
    }

    /// Is the thread's event loop open? Only until step 1 of teardown starts.
    fn loop_open(self) -> bool {
        self == Self::Open
    }
}

/// A live RayforceDB runtime, the token every engine entry point without a
/// handle takes.
///
/// You get one only from [`Runtime::scope`], and only as a shared reference
/// for the closure's run. You cannot own one, so you cannot drop one. The core
/// permits one live runtime per process, on one thread, and keeps its VM and
/// heap on that thread. All evaluation and object construction happen there,
/// and `Runtime` is `!Send` and `!Sync` to keep it so.
///
/// ```
/// use rayforce::Runtime;
///
/// let answer = Runtime::scope(|rt| {
///     rt.set_global("x", 40)?;
///     Ok(i64::try_from(&rt.eval("(+ x 2)")?)?)
/// })?;
/// assert_eq!(answer, 42);
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// # The runtime token
///
/// The engine's entry points that hold no handle take a `&Runtime`, as a
/// method here or as an `rt` argument: evaluating, reading or setting a global,
/// binding a handler ([`crate::env`]), fetching the event loop, opening a
/// connection ([`crate::ipc::Connection::connect`],
/// [`crate::q::Connection::connect`]), decoding a q response
/// ([`crate::q::decode_response`]), loading a table from files (`load` on
/// each format of [`crate::io`]) and running an expression
/// ([`crate::expr::Expr::execute`]).
/// A `&Runtime` cannot reach another thread, so
/// such a call from a thread spawned inside the scope does not compile.
///
/// ```compile_fail
/// rayforce::Runtime::scope(|rt| {
///     std::thread::scope(|s| {
///         s.spawn(|| rt.eval("(+ 1 1)").map(drop));
///     });
///     Ok(())
/// })
/// # .unwrap();
/// ```
/// Control: the same call on the scope's own thread compiles.
/// ```
/// rayforce::Runtime::scope(|rt| {
///     std::thread::scope(|s| {
///         s.spawn(|| 1 + 1);
///         rt.eval("(+ 1 1)").map(drop)
///     })
/// })
/// # .unwrap();
/// ```
///
/// # The panic rule
///
/// A value constructor such as `Value::try_from(42)` takes no token. Called on a
/// thread with no live runtime, it panics, and the message names the call:
/// "requires a live Runtime" when the process has none, "called off the
/// runtime's thread" when one is live on another thread. So do the few other
/// functions that reach the engine with no token and no handle; each says so
/// in a `# Panics` section that links here. A function that takes the token,
/// or a handle made on the runtime's thread, never panics this way.
/// `Value::serialize` and `Value::frame_len` are the exception: a `Value`
/// does not prove the thread, since [`Value::null`] is made without a
/// runtime, so these, which allocate, keep the check. Printing a value needs
/// none: the null singleton prints without the core, and no other value
/// exists off its runtime's thread.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so: the core's VM is thread-local, so a guard
/// that reached another thread would evaluate against a VM that is not there.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::Runtime>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::Runtime>();
/// ```
/// Control, since `compile_fail` passes on *any* build failure, a rename
/// included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::Runtime>();
/// ```
pub struct Runtime {
    rt: *mut sys::ray_runtime_s,
    /// The **Globals** `apply` generated, dropped with the runtime, after
    /// every handle.
    lambdas: Lambdas,
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

impl Runtime {
    /// Create the process runtime, run `f` against it, and tear it down.
    ///
    /// ```
    /// # use rayforce::Runtime;
    /// let sum = Runtime::scope(|rt| Ok(i64::try_from(&rt.eval("(+ 1 1)")?)?))?;
    /// assert_eq!(sum, 2);
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// `f` runs on a thread this call starts, and this call returns once that
    /// thread has ended. The runtime is torn down on the way, on the error
    /// path and on unwind alike, so the next scope can start at once, from any
    /// thread. A panic in `f` is raised again here. Scopes may run back to
    /// back, but never nested, nor two at a time: the core permits one live
    /// runtime per process, and a second `scope` returns an error.
    ///
    /// # Errors
    ///
    /// What `f` returns, and when no runtime could start:
    ///
    /// - [`ErrorCode::Busy`]: a scope is running on another thread, and `f`
    ///   did not run. A retry once that scope ends gets the runtime, but a
    ///   thread that scope waits on, as by `join`, never gets it, so a retry
    ///   loop bounds its tries. Or send the work to one long-lived scope
    ///   instead of opening one per caller.
    /// - [`ErrorCode::Other`]: a scope is already running on this thread (a
    ///   nested call, a bug a retry cannot fix); the core could not create
    ///   the runtime; or the thread could not start, wrapping the OS error,
    ///   which [`Error::get_ref`] returns. The stack-size item below names
    ///   the usual cause.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime};
    ///
    /// let nested = Runtime::scope(|_rt| {
    ///     let inner = Runtime::scope(|_rt| Ok(()));
    ///     Ok(inner.unwrap_err().code())
    /// })?;
    /// assert_eq!(nested, ErrorCode::Other);
    ///
    /// let busy = Runtime::scope(|_rt| {
    ///     let other = std::thread::spawn(|| Runtime::scope(|_rt| Ok(()))).join();
    ///     Ok(other.expect("the thread ran").unwrap_err().code())
    /// })?;
    /// assert_eq!(busy, ErrorCode::Busy);
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Panics
    ///
    /// When `f` panics, with `f`'s panic, once the runtime is torn down. The
    /// scope itself does not panic.
    ///
    /// # What the thread changes
    ///
    /// - `f` does not see the calling thread's thread-locals, a tracing span
    ///   for one. Set up such context inside `f`.
    /// - A reentrant lock the caller holds is not reentrant from `f`. `f`
    ///   waits for the lock, the caller waits for `f`, and `scope` never
    ///   returns. An `io::stdout().lock()` held across the call is enough once
    ///   `f` prints, as is an `io::stderr().lock()` once `f` or a custom panic
    ///   hook writes to stderr, or a `ReentrantMutex` `f` takes. Release such
    ///   a lock before calling `scope`.
    /// - Each scope costs one thread start and join, about 20 µs.
    ///   Batch work into fewer scopes where that matters.
    /// - The thread's stack is the size the process stack limit gives the main
    ///   thread, up to 1 GiB, so recursion in `f` reaches the depth it would on
    ///   the main thread. `RUST_MIN_STACK`, when set to a number, sizes it
    ///   instead. The first scope reads it, and later scopes keep that value.
    ///   When the limit is unlimited, the thread gets Rust's default, 2 MiB.
    ///   The calling thread's own stack size plays no part.
    /// - A failed spawn is returned as an error. On Linux, unless
    ///   `vm.overcommit_memory` is 1, which always overcommits, a stack size
    ///   the kernel will not commit fails every scope this way. That size is
    ///   `RUST_MIN_STACK` when set to a number, else min(limit, 1 GiB). Lower
    ///   or unset `RUST_MIN_STACK`. Without it, set the limit to unlimited or
    ///   lower it.
    /// - A thread spawn hook (`std::thread::add_spawn_hook`, nightly only)
    ///   runs on the thread before `f`. If it touches a thread-local that `f`
    ///   then fills with a handle, that handle outlives the runtime.
    ///
    /// # Teardown
    ///
    /// In this order:
    ///
    /// 1. When `f` returns or unwinds, the event loop closes. That closes every
    ///    connection and runs its `.ipc.on.close` hook while everything is
    ///    alive, so a hook can evaluate, build values and keep them in a
    ///    `thread_local!`. It cannot send through a [`crate::ipc::Connection`], which
    ///    refuses once the loop is closing.
    /// 2. The thread's thread-locals are dropped, your caches included, with
    ///    the runtime still alive. A [`crate::Poll`] or [`crate::ipc::Connection`]
    ///    met here sees its loop closed.
    /// 3. The runtime is destroyed.
    ///
    /// Teardown stops partway only through `process::exit` or an abort, and
    /// the process can start no scope after that. A panic in `f` or in a close
    /// hook cannot stop it: a handler bound through [`crate::env`] runs under
    /// `catch_unwind`, so no panic unwinds out of a close hook into step 1. A
    /// `process::exit` leaves the heap to the OS.
    ///
    /// # Why the `Send` bounds
    ///
    /// Nothing engine-backed may leave the closure: the heap it points into is
    /// unmapped on the way out. Every such type, [`Value`] of every kind,
    /// [`crate::Poll`], [`crate::ipc::Connection`] and
    /// [`crate::q::Connection`], is already
    /// `!Send` and `!Sync` because the core's VM is thread-local, so requiring
    /// `Send` of the return type and of the closure rejects exactly them.
    ///
    /// `R: Send` closes the return path, transitively and through references
    /// (`&T: Send` needs `T: Sync`):
    ///
    /// ```compile_fail
    /// # use rayforce::Runtime;
    /// let v = Runtime::scope(|rt| rt.eval("(+ 1 1)")).unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::{Runtime, Value};
    /// let v = Runtime::scope(|rt| Ok(vec![rt.eval("1")?])).unwrap();
    /// ```
    ///
    /// `F: Send` closes the capture path, since a closure is `Send` only if
    /// every capture is:
    ///
    /// ```compile_fail
    /// # use rayforce::{Runtime, Value};
    /// let mut out = None;
    /// Runtime::scope(|rt| { out = Some(rt.eval("1")?); Ok(()) }).unwrap();
    /// ```
    ///
    /// Control: the same shape, extracting plain data instead, must compile.
    ///
    /// ```
    /// # use rayforce::Runtime;
    /// let mut out = None;
    /// Runtime::scope(|rt| { out = Some(rt.eval("(+ 1 1)")?.to_string()); Ok(()) })?;
    /// assert_eq!(out.unwrap(), "2");
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// The cost is that an unrelated `!Send` capture, an `Rc` or a `RefCell`
    /// borrow, is refused too, since the closure runs on another thread. Move
    /// such values into the closure, or construct them inside.
    ///
    /// # Borrows of the engine's memory
    ///
    /// A read that lends the engine's memory without copying,
    /// [`Value::with_slice`] on a vector and [`Value::with_text`] on text,
    /// lends it to a closure for that call alone, as `LocalKey::with` does,
    /// and every other read copies. So no borrow of the engine's memory
    /// leaves the scope by any route, even from a value leaked with
    /// `Box::leak`, which until 2.0 let `as_slice()` return a `'static`,
    /// `Send` slice ([#113]). Each route is refused:
    ///
    /// ```compile_fail
    /// # use rayforce::types::{Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// // The slice, returned from the scope.
    /// let s: &'static [I64] = Runtime::scope(|_rt| {
    ///     let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
    ///     Ok(v.with_slice(|s| s))
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::types::{Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// // The slice, leaked inside the closure and returned.
    /// let s: &'static &'static [I64] = Runtime::scope(|_rt| {
    ///     let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
    ///     Ok(v.with_slice(|s| &*Box::leak(Box::new(s))))
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::types::{Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// // The slice, sent to a thread that can outlive the scope.
    /// Runtime::scope(|_rt| {
    ///     let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
    ///     v.with_slice(|s| drop(std::thread::spawn(move || s.len())));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::types::{Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// // The element iterator, returned from the scope.
    /// let it = Runtime::scope(|_rt| {
    ///     let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
    ///     Ok(v.iter())
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::types::{Vector, I64};
    /// # use rayforce::{Runtime, Value};
    /// // The iterator, leaked too and returned.
    /// let it = Runtime::scope(|_rt| {
    ///     let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
    ///     Ok(&*Box::leak(Box::new(v.iter())))
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::text::{string, Text};
    /// # use rayforce::{Runtime, Value};
    /// // An atom's text, returned from the scope.
    /// let t: Option<&'static Text> = Runtime::scope(|_rt| {
    ///     let v: &'static Value = Box::leak(Box::new(Value::try_from(string("hello"))?));
    ///     v.with_text(|t| t)
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::text::{string, Text};
    /// # use rayforce::{Runtime, Value};
    /// // An atom's text, leaked inside the closure and returned.
    /// let t: &'static Option<&'static Text> = Runtime::scope(|_rt| {
    ///     let v: &'static Value = Box::leak(Box::new(Value::try_from(string("hello"))?));
    ///     v.with_text(|t| &*Box::leak(Box::new(t)))
    /// })
    /// .unwrap();
    /// ```
    /// ```compile_fail
    /// # use rayforce::text::{sym, Text};
    /// # use rayforce::types::{Sym, Vector};
    /// # use rayforce::{Runtime, Value};
    /// // A text vector element, returned from the scope.
    /// let t = Runtime::scope(|_rt| {
    ///     let v: &'static Value<Vector<Sym>> = Box::leak(Box::new(Value::try_from([sym("a")])?));
    ///     Ok(v.with_text(0, |t| t)?)
    /// })
    /// .unwrap();
    /// ```
    ///
    /// Control, since `compile_fail` passes on *any* build failure: the same
    /// routes, each copying out instead, compile and run.
    ///
    /// ```
    /// use rayforce::text::{string, sym};
    /// use rayforce::types::{Sym, Table, Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// let (cells, leaked, sent, iterated, leaked_iterated, atom, leaked_atom, element, names) =
    ///     Runtime::scope(|rt| {
    ///         let v: &'static Value<Vector<I64>> = Box::leak(Box::new(Value::try_from([7i64])?));
    ///         let cells: Vec<I64> = v.with_slice(<[I64]>::to_vec);
    ///         let leaked: &'static Vec<I64> = Box::leak(Box::new(v.with_slice(<[I64]>::to_vec)));
    ///         let n = v.with_slice(<[I64]>::len);
    ///         let sent = std::thread::spawn(move || n).join().unwrap();
    ///         let iterated: Vec<I64> = v.iter().collect();
    ///         let leaked_iterated: &'static Vec<I64> = Box::leak(Box::new(v.iter().collect()));
    ///         let a: &'static Value = Box::leak(Box::new(Value::try_from(string("hello"))?));
    ///         let atom = String::try_from(a)?;
    ///         let leaked_atom: &'static Option<String> =
    ///             Box::leak(Box::new(a.with_text(|t| t.map(|t| t.to_string_lossy().into_owned()))?));
    ///         let s: &'static Value<Vector<Sym>> = Box::leak(Box::new(Value::try_from([sym("a")])?));
    ///         let element = s.get(0)?.flatten();
    ///         let t: Value<Table> = rt.eval("(table [a] (list [1]))")?.try_into()?;
    ///         let names = Box::leak(Box::new(t)).column_names()?;
    ///         Ok((cells, leaked, sent, iterated, leaked_iterated, atom, leaked_atom, element, names))
    ///     })?;
    /// assert_eq!((cells.as_slice(), leaked.as_slice()), ([I64::try_from(7)?].as_slice(), cells.as_slice()));
    /// assert_eq!((sent, iterated.len(), leaked_iterated.len()), (1, 1, 1));
    /// assert_eq!((atom.as_str(), leaked_atom.as_deref()), ("hello", Some("hello")));
    /// assert_eq!(element.unwrap(), "a");
    /// assert_eq!(names, ["a"]);
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # What the bounds do not cover
    ///
    /// The bounds are about values *leaving* the closure, so they say nothing
    /// about a thread spawned *inside* it. Such a closure captures nothing
    /// engine-backed, so it is `Send`. It cannot capture `rt`, as `&Runtime`
    /// is not `Send`, so it cannot evaluate. It can still call a value
    /// constructor, which finds no runtime on that thread and panics, by
    /// [the panic rule](Runtime#the-panic-rule).
    ///
    /// A closure that keeps a value in a `thread_local!` captures nothing
    /// either, so it compiles. That is safe: the thread-local is the scope
    /// thread's, and it is dropped before the runtime is destroyed.
    ///
    /// [#113]: https://github.com/RayforceDB/rayforce-rs/issues/113
    pub fn scope<F, R>(f: F) -> Result<R>
    where
        F: Send + FnOnce(&Self) -> Result<R>,
        R: Send,
    {
        if on_runtime_thread() {
            return Err(Error::fixed(
                ErrorCode::Other,
                &"a rayforce runtime is already live on this thread — \
                 Runtime::scope cannot be nested",
            ));
        }
        let caller = thread::current();
        let mut builder = thread::Builder::new();
        if let Some(name) = caller.name() {
            builder = builder.name(name.to_owned());
        }
        let builder = builder.stack_size(scope_stack());
        // `Builder::no_hooks` would keep a spawn hook off this thread, but it
        // is unstable; the hook is documented above instead.
        let joined = thread::scope(|s| {
            let scope_thread = builder.spawn_scoped(s, || {
                RUNTIME.with(|slot| {
                    let rt = Self::new()?;
                    let rt = slot.get_or_init(|| rt);
                    let _close_loop = CloseLoopOnExit(rt);
                    f(rt)
                })
            });
            // Joined here, not by `thread::scope`, so a panic comes back as a
            // value to re-raise rather than as the scope's own panic. The join
            // returns once the thread's thread-locals, the runtime last, are
            // gone.
            scope_thread.map(std::thread::ScopedJoinHandle::join)
        });
        match joined {
            Ok(Ok(result)) => result,
            Ok(Err(panic)) => std::panic::resume_unwind(panic),
            Err(spawn) => Err(Error::caused(
                ErrorCode::Other,
                "could not start the runtime's thread",
                spawn,
            )),
        }
    }

    /// Create the process runtime. Private: [`Runtime::scope`] is the entry
    /// point, and it being the only one is what bounds a `Runtime`'s life.
    fn new() -> Result<Self> {
        if LIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(Error::fixed(
                ErrorCode::Busy,
                &"a rayforce runtime is already live on another thread — \
                 the core permits one per process",
            ));
        }
        // SAFETY: `LIVE` was just won, so no other runtime exists in the
        // process; no arguments are forwarded (0 and NULL).
        let rt = unsafe { sys::ray_runtime_create(0, ptr::null_mut()) };
        if rt.is_null() {
            LIVE.store(false, Ordering::SeqCst);
            return Err(Error::fixed(ErrorCode::Other, &"ray_runtime_create failed"));
        }
        // rayforce-q's `.q.*` verbs, in every runtime as in rayforce-q's own
        // binary, so a `.q.on` hook can take what a q connection pushes. It
        // also forgets the hooks an earlier runtime left behind.
        // SAFETY: on the thread that just created the runtime, once for it,
        // as q_server.h asks of every new runtime.
        unsafe { sys::unstable::q_env_register() };
        // `ray_runtime_create` bound `__VM` to this thread and nowhere else.
        PHASE.set(Phase::Open);
        Ok(Self {
            rt,
            lambdas: Lambdas::default(),
            _not_send: PhantomData,
        })
    }

    /// Evaluate a Rayfall source string against the global environment.
    ///
    /// The source may hold several expressions, and the answer is the last
    /// one's. A result the engine builds lazily, such as an aggregation, is
    /// materialized before it is returned. A void or null result becomes
    /// [`Value::null`]. What the source binds, with `set` for one, stays bound
    /// for the rest of the scope.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime};
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(rt.eval("(+ 1 2)")?.to_string(), "3");
    ///     assert_eq!(rt.eval("(+ 1 'a)").unwrap_err().code(), ErrorCode::Type);
    ///     assert_eq!(rt.eval("").unwrap_err().code(), ErrorCode::Parse);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// The core's error, with its code: [`ErrorCode::Parse`] for source that
    /// does not parse, the empty string included, [`ErrorCode::Name`] for an
    /// unbound name, [`ErrorCode::Type`] for an operation on the wrong types,
    /// and so on. [`ErrorCode::Domain`] for source holding a NUL byte, with
    /// the `NulError` wrapped, which [`Error::get_ref`] returns.
    pub fn eval(&self, source: &str) -> Result<Value> {
        eval(source)
    }

    /// Evaluate an already-built expression [`Value`], a parsed or compiled
    /// query for one, as [`Runtime::eval`] evaluates source.
    ///
    /// A symbol atom evaluates to what its name is bound to, any other atom
    /// or a vector to itself, and a list is a call, whose first element names
    /// the function and the rest are its arguments.
    ///
    /// ```
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let call = rt.eval("(quote (+ 1 2))")?;
    ///     assert_eq!(rt.eval_value(&call)?.to_string(), "3");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// The core's error, with its code, as for [`Runtime::eval`]:
    /// [`ErrorCode::Name`] for an unbound name, [`ErrorCode::Type`] for an
    /// operation on the wrong types, and so on.
    pub fn eval_value<K: Kind>(&self, ast: &Value<K>) -> Result<Value> {
        eval_value(ast)
    }

    /// The value bound to the global `name`, of unknown kind:
    /// `.try_into()` types it.
    ///
    /// The answer is a new handle to the bound value, which rebinding the
    /// name later does not change. A builtin's name, such as `+`, answers the
    /// builtin.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime};
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(rt.get_global("x").unwrap_err().code(), ErrorCode::Name);
    ///     rt.eval("(set x 7)")?;
    ///     let x: i64 = rt.get_global("x")?.try_into()?;
    ///     assert_eq!(x, 7);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Name`] when nothing is bound to `name`, as the engine
    /// refuses an unbound name in an expression; [`ErrorCode::Domain`] for an
    /// empty name; the bound error's code when the global holds an error, and
    /// [`ErrorCode::Oom`] when the core cannot intern the name.
    pub fn get_global(&self, name: &str) -> Result<Value> {
        get_global(name)
    }

    /// Bind `value` to the global name `name` (the core retains it). The value
    /// then resolves in evaluated expressions and queries, for the rest of the
    /// scope or until the name is bound again.
    ///
    /// `value` is anything that converts into a [`Value`], as every function
    /// taking any value accepts: see [the argument rule](Value#the-argument-rule).
    /// An unsuffixed integer is an `i64` atom, as the engine's own `42` is:
    ///
    /// ```
    /// # use rayforce::types::{Elem, Type};
    /// # rayforce::Runtime::scope(|rt| {
    /// rt.set_global("x", 42)?;
    /// assert_eq!(rt.get_global("x")?.ty(), Type::Atom(Elem::I64));
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// - The conversion's error, such as [`ErrorCode::Range`] for a value the
    ///   core would read as null.
    /// - [`ErrorCode::Domain`] for an empty name.
    /// - [`ErrorCode::Reserved`] for a name that starts with `.`, the system
    ///   namespaces' prefix, except the five `.ipc.on.*` connection hooks.
    /// - [`ErrorCode::Type`] for a dotted name whose prefix is bound to
    ///   something other than a dict, such as `p.q` while `p` is a number.
    /// - [`ErrorCode::Oom`] when the core cannot intern the name or grow the
    ///   global table.
    pub fn set_global(
        &self,
        name: &str,
        value: impl TryInto<Value, Error: Into<Error>>,
    ) -> Result<()> {
        set_global(name, &value.try_into().map_err(Into::into)?)
    }

    /// Bind the Native handler `H` under the global `name`, callable with any
    /// number of arguments, none included.
    ///
    /// Rayfall source, a request a client sends, and a frame a q publisher
    /// pushes all reach `H` by `name`; [`crate::env`] says how. Binding a name
    /// again replaces what it held, a builtin's name included, so `count`
    /// bound here calls `H`, not the builtin, for the rest of the scope, a
    /// query's `count` too, which hands `H` the column whole: see
    /// [Reached from a query](crate::env::VaryFn#reached-from-a-query).
    /// `pmap` calls `H` as `map` does, under any name: see
    /// [Reached from `pmap`](crate::env::VaryFn#reached-from-pmap).
    ///
    /// ```
    /// use rayforce::{env::VaryFn, Runtime, Value};
    ///
    /// struct Count;
    /// impl VaryFn for Count {
    ///     fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
    ///         Value::try_from(i64::try_from(args.len()).unwrap_or(i64::MAX))
    ///     }
    /// }
    ///
    /// Runtime::scope(|rt| {
    ///     rt.bind_vary::<Count>("nargs")?;
    ///     assert_eq!(rt.eval("(nargs 1 2 3)")?.to_string(), "3");
    ///     assert_eq!(rt.eval("(nargs)")?.to_string(), "0");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Domain`] for an empty name, and for a name holding a
    ///   NUL byte, with the `NulError` wrapped, which [`Error::get_ref`]
    ///   returns.
    /// - [`ErrorCode::Reserved`] for a name that starts with `.`, the system
    ///   namespaces' prefix, except the five `.ipc.on.*` connection hooks,
    ///   as [`Runtime::set_global`] refuses it.
    /// - [`ErrorCode::Type`] for a dotted name whose prefix is bound to
    ///   something other than a dict, such as `p.q` while `p` is a number.
    /// - [`ErrorCode::Oom`] when the core cannot build the function, intern
    ///   the name or grow the global table.
    ///
    /// Where the core prints the function, it keeps 13 bytes of `name`, so
    /// two handlers whose names share their first 13 bytes print the same and
    /// their arity errors read the same: prefer short names, or ones that
    /// differ early.
    pub fn bind_vary<H: VaryFn>(&self, name: &str) -> Result<()> {
        refuse_reserved_name("Runtime::bind_vary", name)?;
        crate::env::bind_vary::<H>(name)
    }

    /// Bind the Native handler `H` under the global `name`, called with
    /// exactly one argument.
    ///
    /// A call with any other number of arguments fails with
    /// [`ErrorCode::Domain`] before `H` runs. Otherwise as
    /// [`Runtime::bind_vary`]: binding a name again replaces what it held, a
    /// builtin's included, and `pmap` calls `H` as `map` does (see
    /// [Reached from `pmap`](crate::env::VaryFn#reached-from-pmap)).
    ///
    /// ```
    /// use rayforce::{env::UnaryFn, ErrorCode, Runtime, Value};
    ///
    /// struct Echo;
    /// impl UnaryFn for Echo {
    ///     fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
    ///         Ok(arg)
    ///     }
    /// }
    ///
    /// Runtime::scope(|rt| {
    ///     rt.bind_unary::<Echo>("echo")?;
    ///     assert_eq!(rt.eval("(echo 5)")?.to_string(), "5");
    ///     assert_eq!(rt.eval("(echo 5 6)").unwrap_err().code(), ErrorCode::Domain);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Runtime::bind_vary`]: [`ErrorCode::Domain`] for an empty name
    /// or one holding a NUL byte, [`ErrorCode::Reserved`] for a name under
    /// `.` other than the five connection hooks,
    /// [`ErrorCode::Type`] for a dotted name whose prefix is no dict, and
    /// [`ErrorCode::Oom`] when the core cannot build the function, intern the
    /// name or grow the global table.
    ///
    /// As there, names that share their first 13 bytes print the same: prefer
    /// short names, or ones that differ early.
    pub fn bind_unary<H: UnaryFn>(&self, name: &str) -> Result<()> {
        refuse_reserved_name("Runtime::bind_unary", name)?;
        crate::env::bind_unary::<H>(name)
    }

    /// The runtime's event loop, created on first use.
    ///
    /// Every call returns a handle to the same loop, so it composes with
    /// [`crate::ipc::Connection`], whose `connect` creates it the same way. The
    /// runtime owns the loop, and no handle destroys it. Refused from step 1
    /// of [teardown](Runtime::scope) on, once the loop is closed.
    ///
    /// ```
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     assert!(poll.is_current());
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Other`] once the loop is closed, as from a
    /// `thread_local!`'s destructor at step 2 of teardown, and when the core
    /// cannot create the loop.
    pub fn poll(&self) -> Result<Poll> {
        Poll::install_for("Runtime::poll")
    }
}

impl Runtime {
    /// Run `f` with this thread's runtime token, for a Native handler's
    /// trampoline: `None`, and `f` not run, on a thread that owns no live
    /// runtime, a pool worker of the core's parallel map for one. Borrowed
    /// from the scope's thread-local, never built: a `Runtime` destroys the
    /// engine when it drops. `None` too while that thread-local is being
    /// destroyed, at step 3 of [teardown](Runtime::scope).
    pub(crate) fn lend<T>(f: impl FnOnce(&Self) -> T) -> Option<T> {
        if !on_runtime_thread() {
            return None;
        }
        RUNTIME.try_with(|slot| slot.get().map(f)).ok().flatten()
    }

    /// The **Globals** [`Value::<Lambda>::apply`](crate::types::Lambda) generated.
    pub(crate) fn lambdas(&self) -> &Lambdas {
        &self.lambdas
    }

    /// Step 1 of [teardown](Runtime::scope): close the event loop, close hooks
    /// included. The runtime owns the poll, but `ray_runtime_destroy` leaves
    /// it be.
    ///
    /// The loop is marked closing first, so nothing can install a new one from
    /// here on, and closed once it is destroyed.
    #[expect(
        clippy::unused_self,
        reason = "the receiver proves this is the runtime's thread, which the SAFETY comments \
                  below rest on"
    )]
    fn close_loop(&self) {
        PHASE.set(Phase::Closing);
        // The poll is detached before the destroy. Left attached, a native
        // `.ipc.on.close` hook that calls `.q.on` during the destroy would
        // register a new `.q.on` anchor in a slot the loop has already passed,
        // leaking a pipe and a selector each teardown. In exchange a `.q.on
        // 'close` hook run here sees `(.q.handle)` as -1 and cannot
        // `.q.post`, so it has only its argument. The core's binary destroys
        // the poll still attached (`src/app/main.c`), the order to take if an
        // embedder needs `.q.handle` in that hook.
        // SAFETY: on the runtime's thread (a `Runtime` is `!Send`), with the
        // runtime still live; answers the poll it borrows, or null.
        let poll = unsafe { sys::ray_runtime_get_poll() };
        if !poll.is_null() {
            // SAFETY: on the runtime's thread with the runtime live, as for the
            // read; detaches the poll, so the runtime keeps no pointer to it
            // once it is destroyed below.
            unsafe { sys::ray_runtime_set_poll(ptr::null_mut()) };
            // SAFETY: the runtime owns the poll (only `Poll` installs one, and
            // hands it over), it is now detached, and nothing reaches it after:
            // `Phase::Closing` stops a new loop being installed.
            unsafe { sys::ray_poll_destroy(poll.cast()) };
        }
        PHASE.set(Phase::Closed);
    }
}

/// Runs step 1 of teardown when the scope's closure returns or unwinds.
struct CloseLoopOnExit<'rt>(&'rt Runtime);

impl Drop for CloseLoopOnExit<'_> {
    fn drop(&mut self) {
        self.0.close_loop();
    }
}

// Step 3 of teardown, when `RUNTIME` is dropped at the end of the scope's
// thread: after every other thread-local, and running none of the embedder's
// code.
impl Drop for Runtime {
    fn drop(&mut self) {
        // Step 1 never finished: the process is exiting from inside the
        // closure or a close hook (`process::exit`, which runs this thread's
        // thread-local destructors), maybe with the loop's destroy still on
        // the stack. The OS takes the heap back.
        if PHASE.get() != Phase::Closed {
            return;
        }
        // A `.q.on` hook lives on this heap, and a thread-local's
        // destructor may have set one after the loop closed (q_server.h).
        // SAFETY: the heap is still alive, and the poll is gone, which is
        // when q_server.h asks for this before the destroy.
        unsafe { sys::q_hooks_release() };
        // SAFETY: `self.rt` is the one runtime `new` created, destroyed once
        // (this drop), on its own thread (`RUNTIME` is thread-local); no
        // `Value` is left, since the scope's closure has returned.
        unsafe { sys::ray_runtime_destroy(self.rt) };
        PHASE.set(Phase::Destroyed);
        crate::ipc::serve::stop_installed();
        // Last, so the next scope's create cannot overlap this teardown.
        LIVE.store(false, Ordering::SeqCst);
    }
}

/// Is the runtime's event loop open on this thread? False off the runtime's
/// thread, and from step 1 of teardown on.
pub(crate) fn loop_open() -> bool {
    PHASE.get().loop_open()
}

/// The most stack a scope's thread takes from the process stack limit. A limit
/// of several GiB would otherwise reserve that much for every scope, or fail
/// to start its thread. `tests/it/runtime/lifecycle.rs` mirrors the value.
const MAX_SCOPE_STACK: usize = 1 << 30;

/// A scope thread's stack when the process stack limit is unlimited: Rust's
/// default.
const UNLIMITED_SCOPE_STACK: usize = 2 << 20;

/// The scope thread's stack size. `RUST_MIN_STACK`, when set to a number,
/// gives it. Otherwise it is what the process stack limit gives the main
/// thread, up to [`MAX_SCOPE_STACK`], or [`UNLIMITED_SCOPE_STACK`] when the
/// limit is unlimited. Any size is safe, as the core's recursion guard reads
/// the real stack bounds.
///
/// `RUST_MIN_STACK` is read once, at the first scope, before its thread
/// starts and so before any runtime exists. A runtime's `.os.setenv` writes
/// the environment outside `std`'s lock, so a later read could race it.
fn scope_stack() -> usize {
    static RUST_MIN_STACK: OnceLock<Option<usize>> = OnceLock::new();
    let min_stack =
        RUST_MIN_STACK.get_or_init(|| std::env::var_os("RUST_MIN_STACK")?.to_str()?.parse().ok());
    if let Some(size) = *min_stack {
        return size;
    }
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: a valid resource, and a pointer to a live `rlimit`.
    let rc = unsafe { libc::getrlimit(libc::RLIMIT_STACK, &raw mut limit) };
    if rc != 0 || limit.rlim_cur == libc::RLIM_INFINITY {
        return UNLIMITED_SCOPE_STACK;
    }
    let limit = usize::try_from(limit.rlim_cur).unwrap_or(usize::MAX);
    limit.min(MAX_SCOPE_STACK)
}

/// Is this the thread that owns the live runtime?
///
/// The engine's VM (`__VM`) and heap (`ray_tl_heap`) are thread-local, so only
/// this thread may call in. True only on the thread a [`Runtime::scope`] runs
/// its closure on, until the runtime is destroyed.
///
/// A `false` result does **not** mean a runtime can be created here. One may
/// be live on another thread, in which case [`Runtime::scope`] refuses.
pub(crate) fn on_runtime_thread() -> bool {
    PHASE.get().owns_runtime()
}

/// Panic unless this thread owns the runtime.
///
/// The engine has no guard of its own: `ray_eval_str` dereferences the
/// thread-local `__VM` with no null check, and the atom constructors reach
/// `ray_alloc`, which maps a fresh per-thread heap rather than failing. This is
/// an unconditional assertion, not a `debug_assert`, as the release build has
/// exactly the same hole.
#[inline]
#[expect(
    clippy::panic,
    reason = "touching the core with no runtime, or off its thread, is a caller bug and panics"
)]
pub(crate) fn assert_on_runtime_thread(what: &str) {
    if on_runtime_thread() {
        return;
    }
    // Distinct messages, because the two are hard to tell apart from a stack
    // trace and the fixes differ: one is "open a scope", the other is "do this
    // work on the scope's thread".
    assert!(
        !LIVE.load(Ordering::SeqCst),
        "rayforce: {what} called off the runtime's thread"
    );
    panic!("rayforce: {what} requires a live Runtime");
}

/// [`assert_on_runtime_thread`], in debug builds only: for a method whose
/// receiver, a connection or a handle on the event loop, was made on the
/// runtime's thread and cannot leave it, so release builds check once, where
/// the receiver was made. The token's entry points keep the release check, a
/// second line behind the token.
#[inline]
pub(crate) fn debug_assert_on_runtime_thread(what: &str) {
    if cfg!(debug_assertions) {
        assert_on_runtime_thread(what);
    }
}

/// Refuse the empty name, the symbol null, with [`ErrorCode::Domain`]: no
/// global is bound to it, and every call that binds or reads a global
/// refuses it alike. `api`, the public function, names the refusal.
pub(crate) fn refuse_empty_name(api: &str, name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::msg(
            ErrorCode::Domain,
            format!("{api}: the name is empty"),
        ));
    }
    Ok(())
}

/// The names under `.` that a user may bind all the same: the five
/// connection hooks the core carves out of its reserved namespace
/// (`ray_sym_is_ipc_hook`, src/lang/env.c).
const IPC_HOOKS: [&str; 5] = [
    ".ipc.on.open",
    ".ipc.on.close",
    ".ipc.on.sync",
    ".ipc.on.async",
    ".ipc.on.auth",
];

/// Refuse, with [`ErrorCode::Reserved`], a name the core's `ray_env_set`
/// refuses, so binding a handler takes the names [`Runtime::set_global`]
/// takes: one under `.`, the system namespaces, other than the five
/// connection hooks. The crate binds its own dotted globals, such as the
/// serve guard's, past this check.
pub(crate) fn refuse_reserved_name(api: &str, name: &str) -> Result<()> {
    if name.starts_with('.') && !IPC_HOOKS.contains(&name) {
        return Err(Error::msg(
            ErrorCode::Reserved,
            format!("{api}({name}): a name under `.` is reserved for the system namespaces"),
        ));
    }
    Ok(())
}

/// [`Runtime::set_global`], for the crate's own callers. Requires a live
/// [`Runtime`] on this thread.
pub(crate) fn set_global<K: Kind>(name: &str, value: &Value<K>) -> Result<()> {
    assert_on_runtime_thread("set_global");
    refuse_empty_name("set_global", name)?;
    let id = crate::text::intern(name)?;
    // SAFETY: `value` is live; the core retains it for the binding and the
    // caller keeps its own reference.
    let e = unsafe { sys::ray_env_set(id, value.as_ptr()) };
    Error::check_code(e, || format!("set_global({name})"))
}

/// [`Runtime::get_global`], for the crate's own callers. Requires a live
/// [`Runtime`] on this thread.
pub(crate) fn get_global(name: &str) -> Result<Value> {
    assert_on_runtime_thread("get_global");
    refuse_empty_name("get_global", name)?;
    let id = crate::text::intern(name)?;
    // SAFETY: on the runtime's thread, and `id` is a symbol id; answers the
    // binding's own value, borrowed, or NULL.
    let v = unsafe { sys::ray_env_get(id) };
    if v.is_null() {
        return Err(Error::msg(
            ErrorCode::Name,
            format!("global not found: {name}"),
        ));
    }
    // SAFETY: `v` is not null, and live while the binding is unchanged.
    if unsafe { crate::raw::is_err(v) } {
        // The binding still holds it, so it is read, not freed.
        // SAFETY: a live error, which the core borrows.
        let code = unsafe { sys::ray_err_from_obj(v) };
        let op = || format!("get_global({name}): the global is an error");
        Error::check_code(code, op)?;
        return Err(Error::msg(ErrorCode::Other, op()));
    }
    // SAFETY: the binding's value, live until the name is rebound, which no
    // code runs to do before this retain; on the runtime's thread (asserted
    // above).
    Ok(unsafe { Value::from_borrowed(v) })
}

/// [`Runtime::eval`], for the crate's own callers. Requires a live [`Runtime`]
/// on this thread.
pub(crate) fn eval(source: &str) -> Result<Value> {
    assert_on_runtime_thread("eval");
    let c = CString::new(source).map_err(|e| Error::nul("source contains a NUL byte", e))?;
    // SAFETY: on the runtime's thread (asserted above); `c` is NUL-terminated.
    // The answer is owned.
    let r = unsafe { sys::ray_eval_str(c.as_ptr()) };
    // SAFETY: the evaluation's owned answer (NULL for void), on this thread:
    // what `owned_materialized` takes.
    unsafe { owned_materialized(r) }
}

/// [`Runtime::eval_value`], for the crate's own callers. Requires a live
/// [`Runtime`] on this thread.
pub(crate) fn eval_value<K: Kind>(obj: &Value<K>) -> Result<Value> {
    assert_on_runtime_thread("eval_value");
    // SAFETY: on the runtime's thread (asserted above); `obj` is live and
    // borrowed. The answer is owned.
    let r = unsafe { sys::unstable::ray_eval(obj.as_ptr()) };
    // SAFETY: the evaluation's owned answer (NULL for void), on this thread:
    // what `owned_materialized` takes.
    unsafe { owned_materialized(r) }
}
