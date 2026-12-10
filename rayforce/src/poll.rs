//! The rayforce event loop.
//!
//! [`Poll`] is the core's `ray_poll_t` — the same loop the REPL and native IPC
//! use. On its own it does nothing interesting; it exists so a *subscription*
//! can hand it a connected socket and have every inbound frame read and
//! dispatched. See [`crate::q::Subscription`].
//!
//! There is one poll per runtime, owned by the runtime and torn down with it.
//! [`Runtime::poll`](crate::Runtime::poll) returns a handle to it, creating it
//! on first use, so a [`crate::ipc::Connection`] and a subscription never fight over
//! it.
//!
//! ```no_run
//! use std::time::Duration;
//! use rayforce::Runtime;
//! Runtime::scope(|rt| {
//!     let poll = rt.poll()?;
//!     poll.run_for(Duration::from_millis(200))?;   // one 200 ms slice
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::Error>(())
//! ```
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

use std::cell::Cell;
use std::ffi::{c_void, CStr, CString};
use std::fmt;
use std::marker::PhantomData;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs};
use std::os::fd::RawFd;
use std::time::Duration;

use rayforce_sys as sys;

use zeroize::Zeroizing;

use crate::connect::{c_password, millis, Redacted};
use crate::error::{Error, ErrorCode, Result};

thread_local! {
    /// What this thread's poll has settled of the one password and
    /// read-only flag the core keeps per poll. A poll is the runtime's, and
    /// the runtime's thread's; a new poll starts with nothing settled.
    static SETTLED: Cell<Settled> = const { Cell::new(Settled::NOTHING) };
}

/// What a poll's servers and connections have settled of its password and
/// read-only flag, which the core keeps one of each per poll, for every
/// server and connection on it (RayforceDB/rayforce#2601).
#[derive(Clone, Copy)]
struct Settled {
    /// A server set the password, the core holding the one it asked for.
    served: bool,
    /// The read-only flag a server or a connection asked for, which the
    /// core holds; `None` while neither has.
    read_only: Option<bool>,
}

impl Settled {
    const NOTHING: Self = Self {
        served: false,
        read_only: None,
    };

    /// Does `read_only` differ from the flag settled?
    fn read_only_differs(self, read_only: bool) -> bool {
        self.read_only.is_some_and(|settled| settled != read_only)
    }
}

/// `Ok` unless the password or the read-only flag asked for differs from
/// the one the runtime's poll has settled: then the [`ErrorCode::Nyi`]
/// refusal naming `api` and what differs.
fn refuse_another(api: &str, password_differs: bool, read_only_differs: bool) -> Result<()> {
    let differs = match (password_differs, read_only_differs) {
        (false, false) => return Ok(()),
        (true, false) => "password",
        (false, true) => "read-only setting",
        (true, true) => "password and read-only setting",
    };
    Err(Error::msg(
        ErrorCode::Nyi,
        format!(
            "{api}: this runtime already has another {differs}, and the core keeps one per \
             runtime for every server and connection (RayforceDB/rayforce#2601)"
        ),
    ))
}

/// What a server asks of the poll: its password and whether its clients are
/// read-only. The core keeps one of each per poll, for every listener on it,
/// so the first server sets them and a later one must ask for the same
/// (RayforceDB/rayforce#2601 asks for them per listener). Each wire's
/// `ServeOptions` wraps one.
#[derive(Clone, Default)]
pub(crate) struct Access {
    /// Wiped when dropped.
    password: Option<Zeroizing<String>>,
    read_only: bool,
}

impl Access {
    pub(crate) fn set_password(&mut self, password: String) {
        self.password = Some(Zeroizing::new(password));
    }

    pub(crate) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// The fields of a `ServeOptions`' `{:?}`: whether a password is set,
    /// as `<redacted>`, and the read-only flag.
    pub(crate) fn debug_fields(&self, f: &mut fmt::DebugStruct<'_, '_>) {
        f.field("password", &self.password.as_ref().map(|_| Redacted))
            .field("read_only", &self.read_only);
    }

    /// The password as the core takes it, checked as the core would: a NUL
    /// ends it early, so it is refused with [`ErrorCode::Domain`]; an empty
    /// one is the core's "no password", so it is refused with `Domain` too
    /// rather than serve unauthenticated; and one past
    /// `RAY_POLL_PASSWORD_MAX` bytes no client can send, so it is refused
    /// with [`ErrorCode::Range`]. No refusal quotes it.
    fn c_password(&self, api: &str) -> Result<Option<Zeroizing<CString>>> {
        let Some(password) = &self.password else {
            return Ok(None);
        };
        if password.is_empty() {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!("{api}: an empty password would let anyone in; set none for no password"),
            ));
        }
        let max = usize::try_from(sys::RAY_POLL_PASSWORD_MAX).unwrap_or(usize::MAX);
        if password.len() > max {
            return Err(Error::msg(
                ErrorCode::Range,
                format!(
                    "{api}: a password of {} bytes is past the {max} a client can send",
                    password.len()
                ),
            ));
        }
        c_password(password).map(Some)
    }
}

impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Access");
        self.debug_fields(&mut s);
        s.finish()
    }
}

/// The runtime's event loop.
///
/// [`Runtime::poll`](crate::Runtime::poll) returns it. The loop reads every
/// connection it holds, and accepts on every listener, while
/// [`run_for`](Self::run_for) runs. A server
/// ([`ipc`](Self::ipc)`().serve`, [`q`](Self::q)`().serve`) or a
/// [`crate::q::Subscription`] calls it in a loop for as long as it serves or
/// listens. A blocking sync call, such as
/// [`crate::ipc::Connection::execute`], needs none: while it waits for its
/// answer it reads its own connection, and dispatches what else arrives
/// there.
///
/// ```
/// use std::time::Duration;
/// use rayforce::Runtime;
/// Runtime::scope(|rt| {
///     let poll = rt.poll()?;
///     poll.run_for(Duration::from_millis(10))?; // nothing registered, so it waits out the slice
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// `!Send`/`!Sync` like the rest of the crate: every frame this loop reads is
/// decoded into engine objects, so it must run on the thread that owns the
/// [`crate::Runtime`].
///
/// # Ownership and teardown
///
/// The poll belongs to the [`crate::Runtime`], not to this handle, and its
/// [teardown](crate::Runtime::scope) closes the loop first, while the heap the
/// connections hold objects on is alive. A `Poll` is therefore just a handle
/// to it, and any number of them may exist at once. A clone is a second handle
/// to the same loop, and costs a pointer copy: a [`crate::q::Subscription`], a
/// [`crate::q::Listener`] and an [`crate::ipc::Server`] each keep one, and a
/// [`crate::ipc::Connection`] installs one the same way, so none of them
/// borrows the `Poll` it was made from. A struct can hold the `Poll` and a
/// subscription side by side.
///
/// What keeps a `Poll` inside its runtime is that it is `!Send`, which is the
/// bound [`crate::Runtime::scope`] reads: returning one from the closure, or
/// assigning it into a variable declared outside, does not compile. One kept
/// in a `thread_local!` stays on the scope's thread and is dropped with it.
///
/// It can still outlive the loop by a little, until the scope's thread drops
/// its thread-locals. From step 1 of teardown on, [`Poll::is_current`] is
/// false, every method returns an error, and
/// [`Runtime::poll`](crate::Runtime::poll) refuses, so nothing starts a loop
/// during teardown. The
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
#[derive(Clone)]
pub struct Poll {
    ptr: *mut sys::ray_poll_t,
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for Poll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Poll")
            .field("open", &self.is_current())
            .finish_non_exhaustive()
    }
}

impl Poll {
    /// The runtime's poll, created and installed if it has none: what
    /// [`Runtime::poll`](crate::Runtime::poll) returns. A refusal names the
    /// public function `api`.
    pub(crate) fn install_for(api: &str) -> Result<Self> {
        if !crate::runtime::loop_open() {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("{api}: the runtime's event loop is closed"),
            ));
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
            return Err(Error::msg(ErrorCode::Other, "ray_poll_create failed"));
        }
        // The public header types `ray_poll_create` as `ray_poll_t*` while
        // `ray_runtime_set_poll` still takes `void*`, hence the cast.
        // SAFETY: `ptr` is the live poll just made. The core keeps the pointer
        // without taking it; the binding's teardown detaches and destroys it
        // (`Runtime::close_loop`), so the runtime owns it from here on.
        unsafe { sys::ray_runtime_set_poll(ptr.cast()) };
        SETTLED.with(|settled| settled.set(Settled::NOTHING));
        Ok(Self {
            ptr,
            _not_send: PhantomData,
        })
    }

    /// Is the loop this points at still open, on this thread?
    ///
    /// False from step 1 of [teardown](crate::Runtime::scope) on, and off the
    /// runtime's own thread, where the loop exists but must not be touched.
    /// While it is false, every method that reaches the loop returns an
    /// error.
    ///
    /// The loop is the runtime's, one per runtime, so every handle answers
    /// the same; the handle is how the question is asked.
    ///
    /// ```
    /// use rayforce::Runtime;
    /// Runtime::scope(|rt| {
    ///     assert!(rt.poll()?.is_current());
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[inline]
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "asked of a handle: the loop is the runtime's, and a handle \
                  kept past teardown reads false"
    )]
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
            Err(Error::msg(
                ErrorCode::Other,
                format!("{api}: the runtime's event loop is closed"),
            ))
        }
    }

    /// Run the loop for at most `slice`, then return.
    ///
    /// Slicing rather than blocking forever is what makes a disconnect
    /// observable: a peer going away is not an error, it is
    /// [`crate::q::Subscription::is_alive`] turning false, and something has to
    /// come back from the loop to check it.
    ///
    /// `slice` follows the rule a connect timeout does
    /// ([`ipc::ConnectOptions::connect_timeout`](crate::ipc::ConnectOptions::connect_timeout)): zero is
    /// refused with [`Range`](ErrorCode::Range), since the core reads 0 as
    /// "no wait"; it rounds up to whole milliseconds; and one past `i32::MAX`
    /// milliseconds is refused with `Range`.
    ///
    /// The slice is the most it waits for something to happen. It does not
    /// bound a request the loop evaluates, which runs to its end, or to a
    /// [`budget`](crate::ipc::ServeOptions::budget), before the call returns.
    /// Handlers and hooks the loop dispatches run inside this call, on this
    /// thread.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     poll.run_for(Duration::from_millis(10))?;
    ///     let err = poll.run_for(Duration::ZERO).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Range);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Range`]: `slice` is zero or past `i32::MAX`
    ///   milliseconds.
    /// - [`ErrorCode::Other`]: the loop is closed, from step 1 of the
    ///   runtime's [teardown](crate::Runtime::scope) on, naming this function;
    ///   or the core's loop failed.
    pub fn run_for(&self, slice: Duration) -> Result<()> {
        let slice_ms = millis("Poll::run_for slice", slice)?;
        self.check_current_for("Poll::run_for")?;
        // SAFETY: `check_current_for` held: the loop is open on this thread,
        // so `self.ptr` is the runtime's live poll, which only this thread's
        // teardown destroys.
        let rc = unsafe { sys::ray_poll_run_for(self.ptr, slice_ms) };
        if rc < 0 {
            return Err(Error::msg(ErrorCode::Other, "ray_poll_run_for failed"));
        }
        Ok(())
    }

    /// Run `listen`, which starts a server, under `access`, naming `api` in
    /// a refusal. The password is checked first. The poll's first server
    /// sets the poll's password and read-only flag once it listens; a later
    /// server, or one after a connection settled the read-only flag, is
    /// refused with [`ErrorCode::Nyi`] unless it asks for what the poll
    /// has, as the core keeps one of each per poll
    /// (RayforceDB/rayforce#2601). Nothing is set when `listen` fails.
    pub(crate) fn serve_with<T>(
        &self,
        api: &str,
        access: &Access,
        listen: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let password = access.c_password(api)?;
        let ptr = self.live_ptr(api)?;
        let settled = SETTLED.with(Cell::get);
        let password_differs =
            settled.served && !self.holds_password(ptr, password.as_ref().map(|p| p.as_c_str()));
        let read_only_differs = settled.read_only_differs(access.read_only);
        refuse_another(api, password_differs, read_only_differs)?;
        let served = listen()?;
        if !settled.served {
            let password = password.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
            // SAFETY: `ptr` is the runtime's live poll (`live_ptr` held on
            // this thread, the one the header asks for); `password` is null
            // or NUL-terminated, and outlives the call, which copies it.
            unsafe { sys::ray_poll_auth_set(ptr, password, access.read_only) };
            SETTLED.with(|s| {
                s.set(Settled {
                    served: true,
                    read_only: Some(access.read_only),
                });
            });
        }
        Ok(served)
    }

    /// Run `connect`, which makes a connection that copies the poll's
    /// read-only flag, with the flag `read_only` asks for, naming `api` in
    /// a refusal. `None` takes the poll's flag as it is. The first server
    /// or connection to ask settles it; a later one asking for the other is
    /// refused with [`ErrorCode::Nyi`] before `connect` runs
    /// (RayforceDB/rayforce#2601). When `connect` fails, the flag is put
    /// back and nothing is settled.
    pub(crate) fn connect_with<T>(
        &self,
        api: &str,
        read_only: Option<bool>,
        connect: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let Some(read_only) = read_only else {
            return connect();
        };
        let ptr = self.live_ptr(api)?;
        Self::check_read_only(api, Some(read_only))?;
        if SETTLED.with(Cell::get).read_only.is_some() {
            return connect();
        }
        // SAFETY: `ptr` is the runtime's live poll, which the call reads.
        let before = unsafe { sys::ray_poll_auth_restricted(ptr) };
        // SAFETY: as above; the call sets the flag the next connection
        // copies, leaving the password as it is.
        unsafe { sys::ray_poll_set_restricted(ptr, read_only) };
        let made = connect();
        if made.is_ok() {
            SETTLED.with(|s| {
                s.set(Settled {
                    read_only: Some(read_only),
                    ..s.get()
                });
            });
        } else {
            // SAFETY: as above, putting back the flag found.
            unsafe { sys::ray_poll_set_restricted(ptr, before) };
        }
        made
    }

    /// `Ok` unless `read_only` asks for another read-only flag than the
    /// runtime's poll has settled: then the [`ErrorCode::Nyi`] refusal
    /// naming `api`. Without a poll nothing is settled. Requires the
    /// runtime's thread.
    pub(crate) fn check_read_only(api: &str, read_only: Option<bool>) -> Result<()> {
        // SAFETY: on the runtime's thread (the caller's requirement); the
        // call reads which poll the runtime has attached.
        if unsafe { sys::ray_runtime_get_poll() }.is_null() {
            return Ok(());
        }
        let settled = SETTLED.with(Cell::get);
        refuse_another(
            api,
            false,
            read_only.is_some_and(|r| settled.read_only_differs(r)),
        )
    }

    /// Does the poll at `ptr`, the runtime's live one, hold `password`, or
    /// none when `None`? Asked of the core, which keeps no copy here.
    fn holds_password(&self, ptr: *mut sys::ray_poll_t, password: Option<&CStr>) -> bool {
        debug_assert_eq!(ptr, self.ptr);
        // SAFETY: `ptr` is the runtime's live poll; with no password set the
        // core accepts any credentials, a null and empty one included, and
        // with one set it refuses those.
        let has_none = unsafe { sys::ray_poll_auth_check(ptr, std::ptr::null(), 0) };
        match password {
            None => has_none,
            Some(password) => {
                // The core reads the password after the first ':'.
                let mut login = Zeroizing::new(Vec::with_capacity(password.count_bytes() + 1));
                login.push(b':');
                login.extend_from_slice(password.to_bytes());
                // SAFETY: as above; `login` is live for its length, which
                // the core reads and keeps no copy of.
                !has_none && unsafe { sys::ray_poll_auth_check(ptr, login.as_ptr(), login.len()) }
            }
        }
    }

    /// Listen on the first address `addr` resolves to that `bind` takes,
    /// trying each in turn, as std's `TcpListener::bind` does, and answer
    /// the address the listener is bound to. `bind` listens on one IPv4
    /// address and answers the listener's selector id. An IPv6 address is
    /// refused with [`ErrorCode::Nyi`]: the core's listener is IPv4 alone
    /// (RayforceDB/rayforce#2600). When none is taken, the last refusal is
    /// the error, naming `api`.
    pub(crate) fn listen_on(
        &self,
        api: &str,
        addr: impl ToSocketAddrs,
        mut bind: impl FnMut(SocketAddrV4) -> Result<i64>,
    ) -> Result<SocketAddr> {
        let addrs = addr.to_socket_addrs().map_err(|e| {
            Error::caused(
                ErrorCode::Io,
                format!("{api}: the address does not resolve"),
                e,
            )
        })?;
        let mut last = None;
        for addr in addrs {
            let tried = match addr {
                SocketAddr::V4(v4) => match bind(v4) {
                    // Listening: no other address is tried, whatever the
                    // address lookup answers.
                    Ok(id) => {
                        return self.listener_addr(id).ok_or_else(|| {
                            Error::msg(
                                ErrorCode::Other,
                                format!("{api}: the listener on {v4} did not resolve"),
                            )
                        })
                    }
                    Err(e) => Err(e),
                },
                SocketAddr::V6(v6) => Err(Error::msg(
                    ErrorCode::Nyi,
                    format!(
                        "{api}: {v6} is IPv6, and the core listens on IPv4 alone \
                         (RayforceDB/rayforce#2600)"
                    ),
                )),
            };
            match tried {
                Ok(bound) => return Ok(bound),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| {
            Error::msg(
                ErrorCode::Io,
                format!("{api}: the address resolves to no address"),
            )
        }))
    }

    /// The address the listener with selector `id` is bound to, its port
    /// the kernel's choice when it was asked for port 0.
    fn listener_addr(&self, id: i64) -> Option<SocketAddr> {
        let fd = self.selector_fd(id)?;
        // SAFETY: `sockaddr_in` is plain integers, for which zero is valid.
        let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        let mut len = libc::socklen_t::try_from(std::mem::size_of_val(&sa)).ok()?;
        // SAFETY: `fd` is the live listener's socket, which the core keeps
        // open while the loop is and this call only reads; `sa` and `len`
        // are a valid place for an address of `len` bytes. No copy of the
        // socket is made, so this cannot fail for want of a descriptor.
        let rc = unsafe { libc::getsockname(fd, (&raw mut sa).cast(), &raw mut len) };
        // The core listens on IPv4 alone.
        if rc != 0 || i32::from(sa.sin_family) != libc::AF_INET {
            return None;
        }
        Some(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr)),
            u16::from_be(sa.sin_port),
        )))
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
        self.selector(id).is_some_and(|(_, held)| held == data)
    }

    /// The `data` pointer the rx machine holds for selector `id`, if it
    /// resolves. This is the per-connection state `q_conn_attach` allocated,
    /// and doubles as that connection's identity.
    pub(crate) fn selector_data(&self, id: i64) -> Option<*mut c_void> {
        self.selector(id).map(|(_, data)| data)
    }

    /// The socket of selector `id`, if it resolves. The core owns it and
    /// closes it with the connection, and a closed number is handed to the
    /// next socket opened, so a caller that keeps it copies it first.
    pub(crate) fn selector_fd(&self, id: i64) -> Option<RawFd> {
        self.selector(id)
            .and_then(|(fd, _)| RawFd::try_from(fd).ok())
            .filter(|fd| *fd >= 0)
    }

    /// Selector `id`'s socket and `data`, copied out, if the loop is open on
    /// this thread and `id` resolves.
    fn selector(&self, id: i64) -> Option<(i64, *mut c_void)> {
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
        // owns it until a deregister, and none runs during this copy.
        let sel = unsafe { &*sel };
        Some((sel.fd, sel.data))
    }
}
