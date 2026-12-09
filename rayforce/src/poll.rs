//! The rayforce event loop.
//!
//! [`Poll`] is the core's `ray_poll_t` — the same loop the REPL and native IPC
//! use. On its own it does nothing interesting; it exists so a *subscription*
//! can hand it a connected socket and have every inbound frame read and
//! dispatched. See [`crate::q::Subscription`].
//!
//! There is one poll per runtime, owned by the runtime and torn down with it.
//! [`Poll::install`] returns a handle to it, creating it on first use, so a
//! [`crate::TcpClient`] and a subscription never fight over it.
//!
//! ```no_run
//! use rayforce::{Poll, Runtime};
//! Runtime::scope(|_rt| {
//!     let poll = Poll::install()?;
//!     poll.run_for(200)?;   // one 200 ms slice
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::RayError>(())
//! ```

use std::ffi::c_void;
use std::marker::PhantomData;
use std::os::fd::RawFd;

use rayforce_sys as sys;

use crate::error::{RayError, Result};

/// The runtime's event loop.
///
/// `!Send`/`!Sync` like the rest of the crate: every frame this loop reads is
/// decoded into engine objects, so it must run on the thread that owns the
/// [`crate::Runtime`].
///
/// # Ownership and teardown
///
/// The poll belongs to the [`crate::Runtime`], not to this handle, and its
/// [teardown](crate::Runtime::scope) closes the loop first, while the heap the
/// connections hold objects on is alive. A `Poll` is therefore just a borrow
/// of it, and any number of them may exist at once: [`crate::TcpClient`]
/// installs one the same way.
///
/// What keeps a `Poll` inside its runtime is that it is `!Send`, which is the
/// bound [`crate::Runtime::scope`] reads: returning one from the closure, or
/// assigning it into a variable declared outside, does not compile. One kept
/// in a `thread_local!` stays on the scope's thread and is dropped with it.
///
/// It can still outlive the loop by a little, until the scope's thread drops
/// its thread-locals. From step 1 of teardown on, [`Poll::is_current`] is
/// false, every method returns an error, [`Poll::exit`] does nothing, and
/// [`Poll::install`] refuses, so nothing starts a loop during teardown. The
/// check is safe to trust because it happens before the pointer is
/// dereferenced, and nothing on another thread can close the loop in between.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so, for two reasons that have to hold at
/// once. Every frame this loop reads is decoded into engine objects, which
/// belong to the thread that owns the runtime, and the loop check above is only
/// trustworthy while nothing else can close the loop between it and the
/// dereference. On top of that, `!Send` is now what confines a `Poll` to
/// its scope: make this type `Send` and `Runtime::scope` would happily let one
/// out, with no error until the first call on a destroyed loop.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::Poll>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::Poll>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::Poll>();
/// ```
pub struct Poll {
    ptr: *mut sys::ray_poll_t,
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for Poll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Poll").finish_non_exhaustive()
    }
}

impl Poll {
    /// Return the runtime's poll, creating and installing one if it has none.
    ///
    /// Requires a live [`crate::Runtime`] with its loop open: it refuses from
    /// step 1 of [teardown](crate::Runtime::scope) on. Calling it any number
    /// of times is safe: every call after the first returns a handle to the
    /// same loop, so it composes with [`crate::TcpClient`], whose `connect`
    /// installs one the same way. Since the runtime owns the loop, no handle
    /// destroys it.
    pub fn install() -> Result<Self> {
        Self::install_for("Poll::install")
    }

    /// [`Poll::install`] for the public function `api`, which a refusal names.
    pub(crate) fn install_for(api: &str) -> Result<Self> {
        if !crate::runtime::loop_open() {
            return Err(RayError::binding(format!(
                "{api} requires a live rayforce runtime on this thread, \
                 its event loop still open"
            )));
        }
        // SAFETY: the loop is open, so this is the runtime's thread with a
        // live runtime; the call reads the poll this runtime has attached.
        let existing = unsafe { sys::ray_runtime_get_poll() };
        if !existing.is_null() {
            return Ok(Self {
                ptr: existing.cast(),
                _not_send: PhantomData,
            });
        }
        // SAFETY: on the runtime's thread (the loop is open); answers an owned
        // poll or NULL.
        let ptr = unsafe { sys::ray_poll_create() };
        if ptr.is_null() {
            return Err(RayError::binding("ray_poll_create failed"));
        }
        // The public header types `ray_poll_create` as `ray_poll_t*` while
        // `ray_runtime_set_poll` still takes `void*`, hence the cast.
        // SAFETY: `ptr` is the live poll just made. The core keeps the pointer
        // without taking it; the binding's teardown detaches and destroys it
        // (`Runtime::close_loop`), so the runtime owns it from here on.
        unsafe { sys::ray_runtime_set_poll(ptr.cast()) };
        Ok(Self {
            ptr,
            _not_send: PhantomData,
        })
    }

    /// Is the loop this points at still open, on this thread?
    ///
    /// False from step 1 of [teardown](crate::Runtime::scope) on, and off the
    /// runtime's own thread, where the loop exists but must not be touched.
    #[inline]
    pub fn is_current(&self) -> bool {
        crate::runtime::loop_open()
    }

    /// `Ok` while [`Poll::is_current`], else the one refusal every handle on
    /// a closed loop gives, naming the public function `api`, as
    /// [`Poll::install_for`] does.
    #[inline]
    pub(crate) fn check_current_for(&self, api: &str) -> Result<()> {
        if self.is_current() {
            Ok(())
        } else {
            Err(RayError::binding(format!(
                "{api}: the runtime's event loop is closed"
            )))
        }
    }

    /// Run the loop for at most `timeout_ms`, then return.
    ///
    /// Slicing rather than blocking forever is what makes a disconnect
    /// observable: a peer going away is not an error, it is
    /// [`crate::q::Subscription::is_alive`] turning false, and something has to
    /// come back from the loop to check it.
    ///
    /// A negative timeout blocks until [`Poll::exit`] is called.
    pub fn run_for(&self, timeout_ms: i32) -> Result<i64> {
        self.check_current_for("Poll::run_for")?;
        // SAFETY: `check_current_for` held: the loop is open on this thread,
        // so `self.ptr` is the runtime's live poll, which only this thread's
        // teardown destroys.
        let rc = unsafe { sys::ray_poll_run_for(self.ptr, timeout_ms) };
        if rc < 0 {
            return Err(RayError::binding("ray_poll_run_for failed"));
        }
        Ok(rc)
    }

    /// Make every connection this poll creates from here on evaluate
    /// restricted, or not.
    ///
    /// What a restricted request may do depends on the wire it came in on:
    ///
    /// | A restricted request that | Rayforce IPC | q frames, through rayforce-q |
    /// |---|---|---|
    /// | calls a builtin registered `RAY_FN_RESTRICTED`, such as `set`, `del`, `.sys.exec`, `.ipc.open` or `.q.on` | is refused with `access` | is refused with `access` |
    /// | runs `update`, `delete`, `insert` or `upsert` | gets a new table on a table value, `access` on a named target such as `(insert 't row)` | the same |
    /// | is a bare string of source text | runs it | is refused with `access` |
    /// | sends `(.q.dispatch_sync; x)` | is refused with `access` when `x` itself is a string, and otherwise hands `x`, a string nested in it included, to a q sync hook as data, or runs it restricted with no hook | sent sync with a q sync hook installed, hands the hook the whole request as data, a string `x` included; with none, is refused with `access` when `x` is a string and otherwise runs `x` restricted |
    /// | binds a name with `let` | binds only in a frame it opened itself | the same |
    /// | fails, sent sync | gets, if its client set capability `0x20`, the frames in its own text and a `{hidden: n}` for the server's | gets the error's code and message, and an uncaught `(raise x)` the raised value with an empty code |
    ///
    /// Reads, queries and aggregations run on both wires. An unrestricted IPC
    /// connection answers a client that set handshake capability `0x20`
    /// (`RAY_IPC_CAP_ETRACE`), as the core's clients do, with every frame of a
    /// failed request, file paths and lines of the server's code included.
    ///
    /// A `.q.on` hook is the embedder's code, so it runs unrestricted, and
    /// isolated from the frames of the request that reached it. A restricted
    /// caller on either wire can still hand a q sync hook any call list, a
    /// string of source text nested in it included. Only a string sent as
    /// `.q.dispatch_sync`'s argument itself is refused, as a bare string
    /// request is on the q wire, where a hook gets every other sync request
    /// whole. So the hook checks the head and never `eval`s or `parse`s its
    /// argument, which would run the peer's expression unrestricted
    /// (rayforce-q's README, "Restricted connections"). In a hook,
    /// `(.q.handle)` is -1 when no q connection is calling, as for a Rayforce
    /// IPC client or a journal replay outside a q handler.
    ///
    /// The flag is the poll's, one for all its listeners, and every connection
    /// on the poll copies it when it is made. Inbound, that is a Rayforce IPC
    /// connection the listener accepts and a q connection [`Poll::serve_q`]
    /// accepts. Outbound, it is a [`crate::TcpClient`] or `.ipc.open`, and a q
    /// connection from [`crate::q::QConnection::attach`] or `.q.connect`. On
    /// an outbound connection it restricts what the server pushes back. A
    /// connection made before the call keeps the mode it was made with. So
    /// call this before the listener's first accept and before the first
    /// outbound connection. The core's `ray_poll_auth_set(poll, password,
    /// restricted)` sets the same flag, and `rayforce-sys` exports it, so the
    /// later of the two calls decides.
    ///
    /// The core's `storage/ipc.md` has the IPC rule, in "-U (password +
    /// restricted mode)" and "Errors with the server's frames". rayforce-q's
    /// README has the q one, in "Restricted connections".
    ///
    /// Fails, as [`Poll::run_for`] does, when this handle outlived its loop.
    pub fn set_restricted(&self, restricted: bool) -> Result<()> {
        self.check_current_for("Poll::set_restricted")?;
        // SAFETY: the poll is live, since `check_current_for` holds on this
        // thread, and the header asks for the owning thread, which this is.
        unsafe { sys::ray_poll_set_restricted(self.ptr, restricted) };
        Ok(())
    }

    /// Stop a blocking [`Poll::run_for`]. A no-op on a retired handle.
    pub fn exit(&self, code: i64) {
        if self.is_current() {
            // SAFETY: the loop is open on this thread, so `self.ptr` is the
            // runtime's live poll, which only this thread's teardown destroys.
            unsafe { sys::ray_poll_exit(self.ptr, code) };
        }
    }

    /// Raw handle, for the `q_conn_*` calls in [`crate::q`]. An error naming
    /// `api` once the loop is closed.
    pub(crate) fn live_ptr(&self, api: &str) -> Result<*mut sys::ray_poll_t> {
        self.check_current_for(api)?;
        Ok(self.ptr)
    }

    /// Does selector `id` still resolve, and is it still *the same connection*?
    ///
    /// The rx machine deregisters a selector when its peer closes or its frame
    /// stream goes bad, so this going false *is* the disconnect signal. The
    /// `data` compare is what makes it a disconnect signal rather than a slot
    /// probe: `ray_poll_register` hands out the first free index, so an id is
    /// reused the moment its connection goes away. `q_conn_send` guards itself
    /// the same way (`q_server.c`: `sel->data != cd`).
    pub(crate) fn holds(&self, id: i64, data: *mut c_void) -> bool {
        if !self.is_current() {
            return false;
        }
        // SAFETY: the loop is open on this thread, so `self.ptr` is the
        // runtime's live poll; an `id` out of range answers NULL.
        let sel = unsafe { sys::ray_poll_get(self.ptr, id) };
        // SAFETY: a non-null selector is registered in the live poll, which
        // owns it until a deregister, and none runs during this read.
        !sel.is_null() && unsafe { (*sel).data } == data
    }

    /// The `data` pointer the rx machine holds for selector `id`, if it
    /// resolves. This is the per-connection state `q_conn_attach` allocated,
    /// and doubles as that connection's identity.
    pub(crate) fn selector_data(&self, id: i64) -> Option<*mut c_void> {
        if !self.is_current() {
            return None;
        }
        // SAFETY: the loop is open on this thread, so `self.ptr` is the
        // runtime's live poll; an `id` out of range answers NULL.
        let sel = unsafe { sys::ray_poll_get(self.ptr, id) };
        if sel.is_null() {
            None
        } else {
            // SAFETY: a non-null selector is registered in the live poll,
            // which owns it until a deregister, and none runs during this read.
            Some(unsafe { (*sel).data })
        }
    }

    /// The socket of selector `id`, if it resolves. The core owns it and
    /// closes it with the connection, and a closed number is handed to the
    /// next socket opened, so a caller that keeps it copies it first.
    pub(crate) fn selector_fd(&self, id: i64) -> Option<RawFd> {
        if !self.is_current() {
            return None;
        }
        // SAFETY: the loop is open on this thread, so `self.ptr` is the
        // runtime's live poll; an `id` out of range answers NULL.
        let sel = unsafe { sys::ray_poll_get(self.ptr, id) };
        if sel.is_null() {
            return None;
        }
        // SAFETY: a non-null selector is registered in the live poll, which
        // owns it until a deregister, and none runs during this read.
        RawFd::try_from(unsafe { (*sel).fd })
            .ok()
            .filter(|fd| *fd >= 0)
    }
}
