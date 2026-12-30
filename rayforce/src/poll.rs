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

use std::cell::Cell;
use std::ffi::{c_char, CStr, CString};
use std::fmt;
use std::marker::PhantomData;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, ToSocketAddrs};
use std::num::NonZeroU64;
use std::os::fd::RawFd;
use std::time::Duration;

use rayforce_sys as sys;

use zeroize::Zeroizing;

use crate::connect::{c_password, millis, Redacted};
use crate::error::{Error, ErrorCode, Result};

thread_local! {
    /// The read-only flag the first q server of this thread's poll set, with
    /// its password; `None` while no q server has. A poll is the runtime's,
    /// and the runtime's thread's; a new poll starts unserved.
    ///
    /// Guard for rayforce-q reading the poll's password and flag, not a
    /// listener's own (RayforceDB/rayforce-q#80, tracked on #89). Remove at
    /// the rayforce-q pin bump that fixes it, with [`refuse_another`],
    /// [`Poll::serve_poll_wide`] and [`Poll::holds_password`].
    static SERVED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// The poll's read-only flag, set for one connection and put back when
/// dropped.
struct RestoreReadOnly {
    ptr: *mut sys::ray_poll_t,
    before: bool,
}

impl RestoreReadOnly {
    /// Set `ptr`'s flag to `read_only`, keeping the one found. `ptr` is the
    /// runtime's live poll, on its thread, and stays live while this is.
    fn set(ptr: *mut sys::ray_poll_t, read_only: bool) -> Self {
        // SAFETY: `ptr` is the runtime's live poll, which the call reads.
        let before = unsafe { sys::ray_poll_auth_restricted(ptr) };
        // SAFETY: as above; the call sets the flag the next connection
        // copies, leaving the password as it is.
        unsafe { sys::ray_poll_set_restricted(ptr, read_only) };
        Self { ptr, before }
    }
}

impl Drop for RestoreReadOnly {
    fn drop(&mut self) {
        // SAFETY: `ptr` is still the live poll (`set`'s requirement), and
        // this puts back the flag it found.
        unsafe { sys::ray_poll_set_restricted(self.ptr, self.before) };
    }
}

/// `Ok` unless the password or the read-only flag a q server asks for differs
/// from the one the runtime's first q server set: then the
/// [`ErrorCode::Nyi`] refusal naming `api` and what differs.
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
            "{api}: this runtime already serves q with another {differs}, and rayforce-q \
             keeps one per runtime (RayforceDB/rayforce-q#80)"
        ),
    ))
}

/// What a server asks of its clients: its password and whether they are
/// read-only. A native listener takes its own ([`Poll::guard_listener`]). A
/// q listener reads the poll's, so the first q server sets them and a later
/// one must ask for the same ([`Poll::serve_poll_wide`]). Each wire's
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
    /// as `<redacted>`, and the read-only flag. Every field is named, so a
    /// new one does not compile until it is shown or redacted here.
    pub(crate) fn debug_fields(&self, f: &mut fmt::DebugStruct<'_, '_>) {
        let Self {
            password,
            read_only,
        } = self;
        f.field("password", &password.as_ref().map(|_| Redacted))
            .field("read_only", read_only);
    }

    /// The settings as a server applies them, the password checked as the
    /// core would: a NUL ends it early, so it is refused with
    /// [`ErrorCode::Domain`]; an empty one is the core's "no password", so it
    /// is refused with `Domain` too rather than serve unauthenticated; and one
    /// past `RAY_POLL_PASSWORD_MAX` bytes no client can send, so it is refused
    /// with [`ErrorCode::Range`]. No refusal quotes it.
    pub(crate) fn checked(&self, api: &str) -> Result<CheckedAccess> {
        // Every field is named, so a new one does not compile until it
        // is checked and handed on.
        let Self {
            password,
            read_only,
        } = self;
        Ok(CheckedAccess {
            password: password
                .as_ref()
                .map(|password| Self::check_password(api, password))
                .transpose()?,
            read_only: *read_only,
        })
    }

    fn check_password(api: &str, password: &str) -> Result<Zeroizing<CString>> {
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
        c_password(password)
    }
}

/// An [`Access`] with its password checked and NUL-terminated for the core:
/// the one form both wires' servers take, made by [`Access::checked`].
pub(crate) struct CheckedAccess {
    /// Wiped when dropped.
    password: Option<Zeroizing<CString>>,
    read_only: bool,
}

impl CheckedAccess {
    /// The settings as the core's calls take them: the password, null for
    /// none and live as long as `self`, and the read-only flag.
    fn as_raw(&self) -> (*const c_char, bool) {
        // Every field is named, so a new one does not compile until it
        // reaches the core.
        let Self {
            password,
            read_only,
        } = self;
        let password = password.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
        (password, *read_only)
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

/// A selector the core registered on the loop: its id, a slot the core
/// hands to the next selector once this one is gone, and its serial, which
/// no later selector in the slot has (see [`Poll::serial`]). Each is read
/// from the core when the selector is registered, by
/// [`Poll::registered`]; an IPC connection reads its own through
/// `ray_ipc_handle_serial`. [`is_held`](Self::is_held) is the one check
/// that tells it from a later selector in its slot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Selector {
    id: i64,
    serial: NonZeroU64,
}

impl Selector {
    /// The selector slot `id` holds now, by `serial_of`, the core's read of
    /// a slot's serial; `None` when the slot holds none.
    pub(crate) fn read(id: i64, serial_of: impl FnOnce(i64) -> Option<NonZeroU64>) -> Option<Self> {
        serial_of(id).map(|serial| Self { id, serial })
    }

    /// The slot, which the core reuses once the selector is gone.
    pub(crate) fn id(self) -> i64 {
        self.id
    }

    /// The serial, which no later selector in the slot has.
    pub(crate) fn serial(self) -> NonZeroU64 {
        self.serial
    }

    /// Does its slot still hold this selector, by `serial_of`, the read it
    /// was made with?
    pub(crate) fn is_held(self, serial_of: impl FnOnce(i64) -> Option<NonZeroU64>) -> bool {
        serial_of(self.id) == Some(self.serial)
    }
}

/// A listener [`Poll::listen_on`] registered: its selector and the address
/// it is bound to. The core reuses an id once its listener is closed, and a
/// listener on the same address can take it, so [`Poll::close_listener`]
/// closes only the selector itself.
#[derive(Debug)]
pub(crate) struct Listening {
    selector: Selector,
    addr: SocketAddr,
}

impl Listening {
    /// The address the listener is bound to, its port the kernel's choice
    /// when it was asked for port 0.
    pub(crate) fn addr(&self) -> SocketAddr {
        self.addr
    }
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
            return Err(Error::fixed(ErrorCode::Other, &"ray_poll_create failed"));
        }
        // The public header types `ray_poll_create` as `ray_poll_t*` while
        // `ray_runtime_set_poll` still takes `void*`, hence the cast.
        // SAFETY: `ptr` is the live poll just made. The core keeps the pointer
        // without taking it; the binding's teardown detaches and destroys it
        // (`Runtime::close_loop`), so the runtime owns it from here on.
        unsafe { sys::ray_runtime_set_poll(ptr.cast()) };
        SERVED.with(|served| served.set(None));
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
    /// `slice` rounds up to whole milliseconds, and one past `i32::MAX`
    /// milliseconds is refused with [`Range`](ErrorCode::Range).
    /// [`Duration::ZERO`] is one pass that waits for nothing: it handles the
    /// events ready, up to the core's batch, and the timers due, then
    /// returns. A loop of zero slices spins, a core busy while nothing
    /// happens; give the slice the time you can wait.
    ///
    /// The slice is the most it waits for something to happen. It does not
    /// bound a request the loop evaluates, which runs to its end, or to a
    /// [`budget`](crate::ipc::ServeOptions::budget), before the call returns.
    /// Handlers and hooks the loop dispatches run inside this call, on this
    /// thread. Called inside a handler, it serves requests nested in the
    /// running one, which share that request's budget and have no
    /// [`RequestEnd`](crate::ipc::RequestEnd) of their own.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::Runtime;
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     poll.run_for(Duration::from_millis(10))?;
    ///     poll.run_for(Duration::ZERO)?; // one pass, no wait
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Range`]: `slice` is past `i32::MAX` milliseconds.
    /// - [`ErrorCode::Other`]: the loop is closed, from step 1 of the
    ///   runtime's [teardown](crate::Runtime::scope) on, naming this function;
    ///   or the core's loop failed.
    pub fn run_for(&self, slice: Duration) -> Result<()> {
        // The core reads 0 as no wait, the one pass a zero slice asks for;
        // `millis` refuses zero for the timeouts that read it otherwise.
        let slice_ms = if slice.is_zero() {
            0
        } else {
            millis("Poll::run_for slice", slice)?
        };
        self.check_current_for("Poll::run_for")?;
        // SAFETY: `check_current_for` held: the loop is open on this thread,
        // so `self.ptr` is the runtime's live poll, which only this thread's
        // teardown destroys.
        let rc = unsafe { sys::ray_poll_run_for(self.ptr, slice_ms) };
        if rc < 0 {
            return Err(Error::fixed(ErrorCode::Other, &"ray_poll_run_for failed"));
        }
        Ok(())
    }

    /// Give `listener`, a native one just opened, `access` as its own,
    /// whatever the poll's is, for the clients it accepts from now on. A
    /// failure closes it: the core would leave it refusing every login.
    ///
    /// The poll takes the same until a q server sets its own: it reaches
    /// the connections made out of the runtime, and a listener opened in
    /// Rayfall.
    pub(crate) fn guard_listener(
        &self,
        api: &str,
        listener: Listening,
        access: &CheckedAccess,
    ) -> Result<Listening> {
        let ptr = self.live_ptr(api)?;
        let (password, read_only) = access.as_raw();
        let id = listener.selector.id();
        // SAFETY: `ptr` is the runtime's live poll (`live_ptr` held on this
        // thread); `password` is null or NUL-terminated, and outlives the
        // call, which copies it.
        let e = unsafe { sys::ray_poll_listener_auth_set(ptr, id, password, read_only) };
        if let Err(e) = Error::check_code(e, || format!("{api}: the listener's password")) {
            self.close_listener(api, listener)?;
            return Err(e);
        }
        if SERVED.with(Cell::get).is_none() {
            self.set_access(api, access)?;
        }
        Ok(listener)
    }

    /// Set the password and the read-only flag of the poll, for what has none
    /// of its own: a q server (RayforceDB/rayforce-q#80), and a dialled
    /// connection and a `.sys.listen` port (RayforceDB/rayforce#3483).
    fn set_access(&self, api: &str, access: &CheckedAccess) -> Result<()> {
        let ptr = self.live_ptr(api)?;
        let (password, read_only) = access.as_raw();
        // SAFETY: `ptr` is the runtime's live poll (`live_ptr` held on this
        // thread); `password` is null or NUL-terminated, and outlives the
        // call, which copies it.
        unsafe { sys::ray_poll_auth_set(ptr, password, read_only) };
        Ok(())
    }

    /// Run `listen`, which starts a q server, under `access`, naming `api`
    /// in a refusal. The first one sets the poll's password and read-only
    /// flag once it listens; a later one is refused with [`ErrorCode::Nyi`]
    /// unless it asks for what the poll has, as rayforce-q reads the poll's
    /// (RayforceDB/rayforce-q#80). Nothing is set when `listen` fails.
    pub(crate) fn serve_poll_wide<T>(
        &self,
        api: &str,
        access: &CheckedAccess,
        listen: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        // Every field is named, so a new one does not compile until this
        // check compares it with the poll's.
        let CheckedAccess {
            password,
            read_only,
        } = access;
        self.check_current_for(api)?;
        let served = SERVED.with(Cell::get);
        let password_differs =
            served.is_some() && !self.holds_password(api, password.as_deref())?;
        let read_only_differs = served.is_some_and(|served| served != *read_only);
        refuse_another(api, password_differs, read_only_differs)?;
        let listening = listen()?;
        if served.is_none() {
            self.set_access(api, access)?;
            SERVED.with(|s| s.set(Some(*read_only)));
        }
        Ok(listening)
    }

    /// Run `connect`, which makes one connection that copies the poll's
    /// read-only flag as it is made, with the flag set to `read_only` for
    /// that call alone, naming `api` in a refusal. `None` leaves the flag
    /// as it is. The flag found is put back however `connect` ends, a panic
    /// included, so the poll's servers and later connections keep theirs.
    ///
    /// `connect` must not run the event loop, where a server's listener
    /// would accept with the flag changed: the core's connect serves only
    /// the new connection's own frames, and rayforce-q's attach none.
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
        let _restore = RestoreReadOnly::set(ptr, read_only);
        connect()
    }

    /// Does the poll hold `password`, or none when `None`? Asked of the core,
    /// so no copy is kept here.
    fn holds_password(&self, api: &str, password: Option<&CString>) -> Result<bool> {
        let ptr = self.live_ptr(api)?;
        // SAFETY: `ptr` is the runtime's live poll (`live_ptr` held on this
        // thread); with no password set the core accepts any credentials, a
        // null and empty one included, and with one set it refuses those.
        let has_none = unsafe { sys::ray_poll_auth_check(ptr, std::ptr::null(), 0) };
        Ok(match password {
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
        })
    }

    /// Listen on the first address `addr` resolves to that `bind` takes,
    /// trying each in turn, as std's `TcpListener::bind` does, and answer
    /// the listener. `bind` listens on one address and answers the
    /// listener's selector id. An IPv6 address with a scope, a link-local
    /// `[fe80::1%1]`, is refused with [`ErrorCode::Nyi`] and not handed to
    /// `bind`: both wires reach the core's `ray_sock_listen_at`, which
    /// parses the host with `inet_pton` and sets no scope id. When none is
    /// taken, the last refusal is the error, naming `api`.
    pub(crate) fn listen_on(
        &self,
        api: &str,
        addr: impl ToSocketAddrs,
        mut bind: impl FnMut(SocketAddr) -> Result<i64>,
    ) -> Result<Listening> {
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
                SocketAddr::V6(v6) if v6.scope_id() != 0 => Err(Error::msg(
                    ErrorCode::Nyi,
                    format!("{api}: {v6} has a scope, which the core's listener does not take"),
                )),
                _ => bind(addr),
            };
            match tried {
                // Listening: no other address is tried, whatever the address
                // lookup answers.
                Ok(id) => {
                    let (Some(selector), Some(bound)) =
                        (self.registered(id), self.listener_addr(id))
                    else {
                        // `bind` registered a listener: close it, or the port
                        // accepts clients until teardown under an earlier
                        // serve's password, if any, and no guard. Not
                        // `ray_poll_listener_close`: it reads the port this
                        // branch may have failed on, and skips rayforce-q's
                        // listener, which carries no listener mark.
                        // SAFETY: the runtime's live poll (`live_ptr` held on
                        // this thread); `id` is what `bind` just registered,
                        // and an id that does not resolve is left alone.
                        unsafe { sys::unstable::ray_poll_deregister(self.live_ptr(api)?, id) };
                        return Err(Error::msg(
                            ErrorCode::Other,
                            format!("{api}: the listener on {addr} did not resolve"),
                        ));
                    };
                    return Ok(Listening {
                        selector,
                        addr: bound,
                    });
                }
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

    /// Listen on `addr` alone, a `bind` for [`listen_on`](Self::listen_on):
    /// `listen` gets the runtime's live poll, the host and the port, and
    /// answers the listener's selector id, or a negative one with the reason
    /// in `errno`, which the error, naming `api`, has as its cause.
    pub(crate) fn listen_at(
        &self,
        api: &str,
        addr: SocketAddr,
        listen: impl FnOnce(*mut sys::ray_poll_t, &CStr, u16) -> i64,
    ) -> Result<i64> {
        let ptr = self.live_ptr(api)?;
        let host =
            CString::new(addr.ip().to_string()).map_err(|e| Error::nul("host contains NUL", e))?;
        let id = listen(ptr, &host, addr.port());
        if id < 0 {
            // Read first: the formatting below allocates, which may set it.
            let os = std::io::Error::last_os_error();
            let context = format!("{api}: could not listen on {addr}");
            return Err(Error::caused(ErrorCode::Io, context, os));
        }
        Ok(id)
    }

    /// Stop `listener`, which [`listen_on`](Self::listen_on) registered on
    /// this loop; the connections it accepted stay open. An id that no
    /// longer holds that listener, by its serial, is left as it is. An error
    /// naming `api` once the loop is closed.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "taken whole, so a closed listener cannot be closed again"
    )]
    pub(crate) fn close_listener(&self, api: &str, listener: Listening) -> Result<()> {
        let Listening { selector, .. } = listener;
        let ptr = self.live_ptr(api)?;
        if self.holds(selector) {
            // SAFETY: `ptr` is the runtime's live poll (`live_ptr` held on
            // this thread). The core closes the id only if it is a TCP
            // listener of the poll, and leaves the connections it accepted.
            unsafe { sys::ray_poll_listener_close(ptr, selector.id()) };
        }
        Ok(())
    }

    /// The address the listener with selector `id` is bound to, its port
    /// the kernel's choice when it was asked for port 0.
    fn listener_addr(&self, id: i64) -> Option<SocketAddr> {
        let fd = self.selector_fd(id)?;
        // SAFETY: `sockaddr_storage` is plain integers, for which zero is
        // valid.
        let mut ss: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = libc::socklen_t::try_from(std::mem::size_of_val(&ss)).ok()?;
        // SAFETY: `fd` is the live listener's socket, which the core keeps
        // open while the loop is and this call only reads; `ss` and `len`
        // are a valid place for an address of `len` bytes, room for any
        // family. No copy of the socket is made, so this cannot fail for
        // want of a descriptor.
        let rc = unsafe { libc::getsockname(fd, (&raw mut ss).cast(), &raw mut len) };
        if rc != 0 {
            return None;
        }
        match i32::from(ss.ss_family) {
            libc::AF_INET => {
                // SAFETY: the family says `ss` holds a `sockaddr_in`, which
                // `sockaddr_storage` is sized and aligned for.
                let sa = unsafe { &*(&raw const ss).cast::<libc::sockaddr_in>() };
                Some(SocketAddr::V4(SocketAddrV4::new(
                    Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr)),
                    u16::from_be(sa.sin_port),
                )))
            }
            libc::AF_INET6 => {
                // SAFETY: the family says `ss` holds a `sockaddr_in6`, which
                // `sockaddr_storage` is sized and aligned for.
                let sa = unsafe { &*(&raw const ss).cast::<libc::sockaddr_in6>() };
                Some(SocketAddr::V6(SocketAddrV6::new(
                    Ipv6Addr::from(sa.sin6_addr.s6_addr),
                    u16::from_be(sa.sin6_port),
                    u32::from_be(sa.sin6_flowinfo),
                    sa.sin6_scope_id,
                )))
            }
            _ => None,
        }
    }

    /// Raw handle, for the `q_conn_*` calls in [`crate::q`]. An error naming
    /// `api` once the loop is closed.
    pub(crate) fn live_ptr(&self, api: &str) -> Result<*mut sys::ray_poll_t> {
        self.check_current_for(api)?;
        Ok(self.ptr)
    }

    /// The raw handle, unless the loop is closed (the `Other` refusal of
    /// [`check_current_for`](Self::check_current_for), naming `api`) or
    /// this loop no longer [`holds`](Self::holds) `selector` (an `Io`
    /// refusal, `closed`): what a connection checks before it is used or
    /// closed.
    pub(crate) fn live_ptr_holding(
        &self,
        api: &str,
        selector: Selector,
        closed: &'static &'static str,
    ) -> Result<*mut sys::ray_poll_t> {
        self.live_ptr_holding_by(api, || self.holds(selector), closed)
    }

    /// [`live_ptr_holding`](Self::live_ptr_holding), by `held`, whether the
    /// caller's selector is still in its slot, by the serial read the
    /// selector was made with; it runs only once the loop is open, since a
    /// serial read reaches the loop, which only an open one may.
    ///
    /// Off a closed loop the slot reads empty too, so asking `held` first
    /// would read a closed loop as a gone connection.
    pub(crate) fn live_ptr_holding_by(
        &self,
        api: &str,
        held: impl FnOnce() -> bool,
        closed: &'static &'static str,
    ) -> Result<*mut sys::ray_poll_t> {
        let ptr = self.live_ptr(api)?;
        if !held() {
            return Err(Error::fixed(ErrorCode::Io, closed));
        }
        Ok(ptr)
    }

    /// The serial of the selector `id` holds, a connection or a listener, if
    /// it resolves: the core's count, set by `ray_poll_register` and never
    /// repeated in the process, so it tells a selector from any later one in
    /// the slot.
    /// Neither the id nor the selector's `data` does: `ray_poll_register`
    /// hands out the first free index, and `malloc` the freed address.
    fn serial(&self, id: i64) -> Option<NonZeroU64> {
        self.selector(id)
            .and_then(|(_, serial)| NonZeroU64::new(serial))
    }

    /// The selector `id` holds, read once it is registered on this loop;
    /// `None` when `id` does not resolve.
    pub(crate) fn registered(&self, id: i64) -> Option<Selector> {
        Selector::read(id, |id| self.serial(id))
    }

    /// Does `selector`'s slot still hold it, by this loop's own serial read,
    /// as [`registered`](Self::registered) made it? False once the loop is
    /// closed.
    pub(crate) fn holds(&self, selector: Selector) -> bool {
        selector.is_held(|id| self.serial(id))
    }

    /// The socket of selector `id`, if it resolves. The core owns it and
    /// closes it with the connection, and a closed number is handed to the
    /// next socket opened, so a caller that keeps it copies it first.
    pub(crate) fn selector_fd(&self, id: i64) -> Option<RawFd> {
        self.selector(id)
            .and_then(|(fd, _)| RawFd::try_from(fd).ok())
            .filter(|fd| *fd >= 0)
    }

    /// Selector `id`'s socket and serial, copied out, if the loop is open on
    /// this thread and `id` resolves.
    fn selector(&self, id: i64) -> Option<(i64, u64)> {
        if !self.is_current() {
            return None;
        }
        // SAFETY: the loop is open on this thread, so `self.ptr` is the
        // runtime's live poll; an `id` out of range answers NULL.
        let sel = unsafe { sys::unstable::ray_poll_get(self.ptr, id) };
        if sel.is_null() {
            return None;
        }
        // SAFETY: a non-null selector is registered in the live poll, which
        // owns it until a deregister, and none runs during this copy.
        let sel = unsafe { &*sel };
        Some((sel.fd, sel.serial))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Runtime;
    use std::net::TcpStream;

    /// A listener the core dropped under the crate frees its id, and Rayfall's
    /// own `.sys.listen` on the same address takes it. Closing the first
    /// listener's `Listening` leaves that one serving.
    #[test]
    fn closing_a_listener_leaves_a_later_one_in_its_id() {
        Runtime::scope(|rt| {
            let poll = rt.poll()?;
            let first = poll.listen_on("test", "127.0.0.1:0", |addr| poll.ipc().listen(addr))?;
            let (id, addr) = (first.selector.id(), first.addr());
            // SAFETY: the runtime's live poll, on its thread; `id` is the
            // listener just registered, closed once here.
            unsafe { sys::ray_poll_listener_close(poll.live_ptr("test")?, id) };
            let later = i64::try_from(&rt.eval(&format!("(.sys.listen \"{addr}\")"))?)?;
            assert_eq!(later, id, "the core reuses the freed id");

            poll.close_listener("test", first)?;
            assert!(
                TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok(),
                "closing the first listener closed the later one on {addr}"
            );
            Ok(())
        })
        .unwrap();
    }

    /// A listener the core does not give its password is closed, the port no
    /// longer accepts, and the poll keeps what it had. Driven with a password
    /// past the core's limit, which `Access::checked` would refuse: the core
    /// answers it as it answers no memory, a listener that refuses every
    /// login.
    #[test]
    fn a_listener_refused_its_password_is_closed() {
        Runtime::scope(|rt| {
            let poll = rt.poll()?;
            let listener = poll.listen_on("test", "127.0.0.1:0", |addr| poll.ipc().listen(addr))?;
            let addr = listener.addr();
            let long = CheckedAccess {
                password: Some(Zeroizing::new(CString::new("x".repeat(254)).unwrap())),
                read_only: true,
            };
            let err = poll
                .guard_listener("test", listener, &long)
                .expect_err("a password past the core's limit");
            assert_eq!(err.code(), ErrorCode::Limit, "{err}");
            assert!(
                TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err(),
                "the port on {addr} still accepts"
            );
            // SAFETY: the runtime's live poll, on its thread.
            let restricted = unsafe { sys::ray_poll_auth_restricted(poll.live_ptr("test")?) };
            assert!(!restricted, "the refused server set the poll's flag");
            Ok(())
        })
        .unwrap();
    }

    /// Listen with `listen` on 127.0.0.1 at `port`, then zero the new
    /// listener's serial, so the read [`Poll::listen_on`] makes after `bind`
    /// finds none. Asserts that `listen_on` fails with "did not resolve" and
    /// that the port no longer accepts a connection.
    fn assert_unresolved_listener_closed(
        poll: &Poll,
        port: u16,
        listen: impl Fn(SocketAddr) -> Result<i64>,
    ) {
        let mut bound = None;
        let err = poll
            .listen_on("test", ("127.0.0.1", port), |addr| {
                let id = listen(addr)?;
                bound = poll.listener_addr(id);
                // SAFETY: the runtime's live poll, on its thread; `id` is the
                // listener just registered, so it resolves.
                let sel = unsafe { sys::unstable::ray_poll_get(poll.live_ptr("test")?, id) };
                // SAFETY: a resolved selector, which the poll owns until a
                // deregister; nothing else reads it during the write.
                unsafe { (*sel).serial = 0 };
                Ok(id)
            })
            .expect_err("a listener without a serial does not resolve");
        let addr = bound.expect("the listener had an address");
        assert!(err.to_string().contains("did not resolve"), "{err}");
        assert!(
            TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err(),
            "the port on {addr} still accepts after listen_on failed"
        );
    }

    /// A native listener `bind` registered and `listen_on` then failed to
    /// resolve is closed before the error, so its port does not go on
    /// accepting clients nothing guards.
    #[test]
    fn a_native_listener_that_does_not_resolve_is_closed() {
        Runtime::scope(|rt| {
            let poll = rt.poll()?;
            assert_unresolved_listener_closed(&poll, 0, |addr| poll.ipc().listen(addr));
            Ok(())
        })
        .unwrap();
    }

    /// As above, for rayforce-q's listener.
    #[test]
    fn a_q_listener_that_does_not_resolve_is_closed() {
        Runtime::scope(|rt| {
            let poll = rt.poll()?;
            let port = crate::test_support::free_port(crate::test_support::SERVE_UNIT_PORTS);
            assert_unresolved_listener_closed(&poll, port, |addr| poll.q().listen(addr));
            Ok(())
        })
        .unwrap();
    }
}
