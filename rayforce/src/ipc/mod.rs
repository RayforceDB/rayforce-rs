//! Rayforce's own IPC: the wire `rayforce -p` serves and `.ipc.open` speaks.
//! The q protocol is in [`crate::q`].
//!
//! The wire carries values in the core's own serialization, the bytes
//! [`Value::serialize`] writes, over TCP. A connection opens with a handshake
//! that offers credentials and agrees on a wire version. A client then sends
//! a request, Rayfall source text as a string or any other value, and the
//! server evaluates it: a sync request is answered with the result, and an
//! async one gets no answer. Answers carry no request id, so a connection
//! has one sync request in flight at a time.
//!
//! # A client's lifecycle
//!
//! [`Connection::connect`] opens a connection with what a
//! [`ConnectOptions`] sets: credentials, a connect timeout and a request
//! timeout. Its [`execute`](Connection::execute) and
//! [`send`](Connection::send) block until the server answers, or until the
//! request timeout, and their `_timeout` forms give up after a deadline of
//! their own. [`send_async`](Connection::send_async) sends and returns at once.
//! An error the server answers with leaves the connection open. A deadline
//! that passes, or a server that goes away, closes it for good: every later
//! call fails with [`ErrorCode::Io`], and the cure is a new `connect`.
//! Dropping the client, or [`close`](Connection::close), closes the
//! connection.
//!
//! ```no_run
//! // Needs a server: rayforce -p 5000
//! use std::time::Duration;
//! use rayforce::{ipc, Runtime};
//! Runtime::scope(|rt| {
//!     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
//!     assert_eq!(i64::try_from(&conn.execute("(+ 1 2)")?)?, 3);
//!     let sum = conn.execute_timeout("(sum (til 1000))", Duration::from_secs(2))?;
//!     println!("{sum}");
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # The event loop
//!
//! The connection lives in the runtime's event loop, the [`Poll`] that
//! [`Runtime::poll`](crate::Runtime::poll) returns, which `connect` creates
//! if nothing has yet. A blocking call runs its own exchange and needs no
//! [`Poll::run_for`]. A frame the server pushes unasked, and a hang-up, are
//! read while a sync call waits for its answer or while the loop runs. The
//! runtime's
//! [teardown](crate::Runtime::scope) closes the loop, and every connection in
//! it, before anything else; a client kept past that refuses every call.
//!
//! # Serving
//!
//! **Anyone who can reach the port can run code in the runtime.** The
//! listener binds the address it is given, and `0.0.0.0` is every
//! interface. With no password set, any client that connects can evaluate
//! code in this runtime. Keep the port behind a firewall, or require a
//! password with [`ServeOptions::password`]. [`ServeOptions::read_only`]
//! narrows what a client may run, but a read-only client still reads and
//! queries.
//!
//! `poll.ipc().serve(addr, &opts)`, [`Wire::serve`], serves the same wire
//! from a runtime, every request guarded by a time budget and a stop when its
//! client hangs up. The [`ServeOptions`] set the budget, `serve` listens and
//! returns the [`Server`], and the loop serves requests while
//! [`Poll::run_for`] runs. With a [request
//! log](ServeOptions::request_log) set, [`Server::drain`] reports how each
//! request ended, as a [`RequestEnd`].
//!
//! - The server evaluates one request at a time, so a request holds every
//!   other client, and every writer on the q wire, until it ends. The budget
//!   bounds that wait to one budget per request queued ahead.
//! - Only a client's request is guarded. What arrives on the q wire, and a
//!   hook the embedding calls itself, runs to its end unbudgeted. An async
//!   request runs to its end after its client hangs up; the budget still
//!   bounds it.
//! - The guard works through the core's `.ipc.on.sync` and `.ipc.on.async`
//!   hooks, one per process, so a second server is refused. They are globals
//!   a client can redefine: a server that holds its budget against its own
//!   clients serves them [`read_only`](ServeOptions::read_only), and a
//!   client's `set` or `del` of a hook is refused with `access`.
//! - Dropping the [`Server`] removes the guard, but the port goes on serving,
//!   unguarded, until the runtime's teardown: the core has no way to stop
//!   listening.
//! - The guard is a stopgap until the core has a per-request time limit and
//!   a stop on a hang-up (RayforceDB/rayforce#2505).
//!
//! Everything here reaches the engine, so it runs on the thread of a live
//! [`Runtime::scope`](crate::Runtime::scope), and every handle is `!Send`.

pub(crate) mod serve;

pub use serve::{By, Ended, RequestEnd, ServeOptions, Server, Wire};

use crate::connect::{ClientOptions, HostPort};
use crate::error::{check, materialize, Error, ErrorCode, Result};
use crate::poll::Poll;
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::types::Kind;
use crate::value::Value;
use rayforce_sys as sys;
use std::cell::Cell;
use std::fmt;
use std::mem::MaybeUninit;
use std::ptr;
use std::time::Duration;

/// What [`Connection::connect`] takes beyond the address. The default is no
/// credentials, the core's 5 s to connect and no limit on a request; set
/// what you need by chaining:
///
/// ```no_run
/// use std::time::Duration;
/// use rayforce::{ipc, Runtime};
/// Runtime::scope(|rt| {
///     let opts = ipc::ConnectOptions::default()
///         .credentials("me", "secret")
///         .connect_timeout(Duration::from_secs(2))
///         .request_timeout(Duration::from_secs(30));
///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &opts)?;
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// [`q::ConnectOptions`](crate::q::ConnectOptions) is its twin for the q
/// wire, with the same methods where the wires share a setting. It has a
/// keepalive this one lacks: the core's public API has no keepalive setting
/// for its own client
/// ([RayforceDB/rayforce#2602](https://github.com/RayforceDB/rayforce/issues/2602)),
/// so a native connection keeps the core's default, a silent peer dead after
/// about 60 s. Asking for one does not compile:
///
/// ```compile_fail
/// use rayforce::{ipc, q::Keepalive};
/// let opts = ipc::ConnectOptions::default().keepalive(Keepalive::Off);
/// ```
/// Control, the q twin:
/// ```
/// use rayforce::q::{self, Keepalive};
/// let opts = q::ConnectOptions::default().keepalive(Keepalive::Off);
/// ```
///
/// `{:?}` shows the user and `<redacted>` for the password.
///
/// The fields are private, so a later option is not a breaking change. A
/// struct literal does not compile:
///
/// ```compile_fail
/// let opts = rayforce::ipc::ConnectOptions { connect_timeout: None, ..Default::default() };
/// ```
/// Control, the builder:
/// ```
/// let opts = rayforce::ipc::ConnectOptions::default()
///     .connect_timeout(std::time::Duration::from_secs(1));
/// ```
///
/// A builder method returns the options it set; dropping them is a warning,
/// as the setting would be lost:
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// let opts = rayforce::ipc::ConnectOptions::default();
/// opts.connect_timeout(std::time::Duration::from_secs(1));
/// ```
/// Control, the result kept:
/// ```
/// #![deny(unused_must_use)]
/// let opts = rayforce::ipc::ConnectOptions::default();
/// let _opts = opts.connect_timeout(std::time::Duration::from_secs(1));
/// ```
#[derive(Clone, Default)]
pub struct ConnectOptions {
    client: ClientOptions,
}

// Options are built before a scope and moved in.
assert_send_sync!(ConnectOptions);

impl fmt::Debug for ConnectOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one does not compile until it is
        // shown or redacted here.
        let Self { client } = self;
        let mut s = f.debug_struct("ConnectOptions");
        client.debug_fields(&mut s);
        s.finish()
    }
}

impl ConnectOptions {
    /// Log in as `user` with `password`.
    ///
    /// Without credentials none are offered, and a server that requires them
    /// refuses the connect with [`Access`](ErrorCode::Access),
    /// `server requires authentication`.
    ///
    /// `connect` refuses a NUL byte in either before anything connects, with
    /// [`Domain`](ErrorCode::Domain); the password's refusal does not quote
    /// it. The core sends the pair only to a server that asks for it, and
    /// refuses `user:password` past the 254 bytes the handshake carries
    /// then, with [`Range`](ErrorCode::Range), after the socket has
    /// connected. A server that asks for nothing never sees the pair.
    ///
    /// `{:?}` prints `<redacted>` in place of the password. The crate's
    /// copies of it are overwritten with zeros before they are freed: the
    /// options' own, a clone's, one that a second `credentials` call
    /// replaces, and the copy `connect` makes for the C call, a refused one
    /// included. A `String` you pass in is moved in and wiped with them; a
    /// `&str` is copied, and stays yours. Not wiped is the core's login
    /// buffer, which keeps it in freed memory, and in a core dump, until
    /// overwritten
    /// ([RayforceDB/rayforce#2589](https://github.com/RayforceDB/rayforce/issues/2589)).
    ///
    /// ```
    /// use rayforce::ipc::ConnectOptions;
    /// let opts = ConnectOptions::default().credentials("me", "secret");
    /// let shown = format!("{opts:?}");
    /// assert!(shown.contains(r#"user: Some("me")"#), "{shown}");
    /// assert!(shown.contains("<redacted>") && !shown.contains("secret"), "{shown}");
    /// ```
    #[must_use]
    pub fn credentials(mut self, user: impl Into<String>, password: impl Into<String>) -> Self {
        self.client.set_credentials(user.into(), password.into());
        self
    }

    /// Give up connecting after `timeout`: it bounds the TCP connect and the
    /// handshake, the login included. Without one, the core waits 5 s.
    ///
    /// `connect` checks it before anything connects: zero is refused with
    /// [`Range`](ErrorCode::Range), since the core reads a zero timeout as
    /// its 5 s default; it rounds up to whole milliseconds, so one under 1 ms
    /// is 1 ms; and one past `i32::MAX` milliseconds, the most the core
    /// takes, is refused with `Range`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ipc, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     // Refused before any socket opens, so no server is needed.
    ///     let zero = ipc::ConnectOptions::default().connect_timeout(Duration::ZERO);
    ///     let err = ipc::Connection::connect(rt, "127.0.0.1:5000", &zero).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Range);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.client.set_connect_timeout(timeout);
        self
    }

    /// Give up on a request after `timeout`: the deadline of every
    /// [`execute`](Connection::execute) and [`send`](Connection::send) on
    /// the connection, which an expiry closes, as
    /// [`send_timeout`](Connection::send_timeout) says. A `send_timeout` or
    /// `execute_timeout` call sets its own deadline in its place. Without
    /// one, a request waits as long as the server takes.
    ///
    /// `connect` checks it as it does
    /// [`connect_timeout`](Self::connect_timeout): zero and one past
    /// `i32::MAX` milliseconds are refused with [`Range`](ErrorCode::Range),
    /// and it rounds up to whole milliseconds.
    #[must_use]
    pub fn request_timeout(mut self, timeout: Duration) -> Self {
        self.client.set_request_timeout(timeout);
        self
    }

    /// Run what the server pushes on this connection read-only, or not:
    /// this protects the program from its peer. A server can push requests
    /// back to its client, which the runtime runs as it would a client's,
    /// so a read-only connection refuses the peer's writes as a read-only
    /// server refuses its clients': the table on
    /// [`ServeOptions::read_only`] says what that refuses. A call to a
    /// function the program bound still runs.
    ///
    /// It is this connection's own: other connections and the runtime's
    /// servers keep theirs. The core keeps one read-only flag per runtime,
    /// which each connection copies when it is made, so `connect` sets the
    /// flag for that moment and puts back the one it found. A connection
    /// that does not ask takes the runtime's flag: read-only once a
    /// read-only server has started.
    ///
    /// ```
    /// use rayforce::ipc::ConnectOptions;
    /// let opts = ConnectOptions::default().read_only(true);
    /// ```
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.client.set_read_only(read_only);
        self
    }
}

/// When the connection in slot `handle` of the runtime's poll was opened, in
/// the core's nanoseconds, or `None` when the slot holds no connection.
///
/// A slot is reused: the next connection opened takes the lowest free one, so
/// the slot alone does not say which connection sits there. The slot and this
/// time together tell two connections apart only when the clock ticked between
/// them. The core reads `CLOCK_REALTIME`, a wall clock: not monotonic, and its
/// resolution is not promised (4 ms on Linux's jiffies clocksource), so a
/// connection that takes a freed slot within the same tick looks the same.
/// [`Connection`] closes that gap once it has seen the close; see its `closed`
/// field. A core connection id that is never reused, requested upstream as
/// RayforceDB/rayforce#2380, will replace this check.
fn opened_ns(handle: i64) -> Option<i64> {
    let mut info = MaybeUninit::<sys::unstable::ray_ipc_tx_info_t>::uninit();
    // SAFETY: `info` is a valid place for the core to write; an unknown
    // `handle` is answered `RAY_ERR_IO`, not dereferenced.
    let rc = unsafe { sys::unstable::ray_ipc_tx_info(handle, info.as_mut_ptr()) };
    // SAFETY: on `RAY_OK` the core has written every field. No header
    // promises it: the one `RAY_OK` path of `ray_ipc_tx_info`'s body
    // (src/core/ipc.c) does, at this core version. `info` is read only then.
    (rc == sys::ray_err_t_RAY_OK).then(|| unsafe { info.assume_init() }.opened_ns)
}

/// The core adds the timeout to its monotonic millisecond clock to get a
/// deadline, so the cap leaves that sum room to never overflow.
const MAX_TIMEOUT_MS: i64 = i64::MAX / 2;

/// `timeout` in the whole milliseconds `ray_ipc_send_timeout` takes, rounded
/// up: truncated, a sub-millisecond budget would become 0, which the core reads
/// as no deadline at all. Zero itself is refused for the same reason.
fn timeout_ms(timeout: Duration) -> Result<i64> {
    if timeout.is_zero() {
        return Err(Error::fixed(
            ErrorCode::Range,
            &"ipc::Connection: a send timeout must be greater than zero",
        ));
    }
    let ms = timeout.as_nanos().div_ceil(1_000_000);
    Ok(i64::try_from(ms).map_or(MAX_TIMEOUT_MS, |ms| ms.min(MAX_TIMEOUT_MS)))
}

/// The error for a failed `ray_ipc_connect`, which answered `code`; `os` is
/// `errno` as the call left it, the cause of a socket error. A failure of
/// the link carries a `std::io::Error` of its kind as the cause, so a caller
/// tells a refusal from a timeout by `kind()`, not by the text.
fn connect_error(code: i64, os: std::io::Error, context: String) -> Error {
    use std::io::ErrorKind::{
        ConnectionAborted, ConnectionRefused, InvalidData, Other, TimedOut, Unsupported,
    };
    // The link's failures name a `std::io::ErrorKind`; the server's answers
    // and the options' refusals have none.
    let (error_code, link, reason) = match i32::try_from(code) {
        Ok(sys::RAY_IPC_ERR_SOCKET) => return Error::caused(ErrorCode::Io, context, os),
        Ok(sys::RAY_IPC_ERR_REFUSED) => {
            (ErrorCode::Io, Some(ConnectionRefused), "connection refused")
        }
        Ok(sys::RAY_IPC_ERR_TIMEOUT) => (ErrorCode::Io, Some(TimedOut), "timed out"),
        // The core sets errno 0 for a reply byte this client does not know,
        // and ECONNRESET for a server that closed (`ray_ipc_connect_opts`,
        // src/core/ipc.c).
        Ok(sys::RAY_IPC_ERR_HANDSHAKE) if os.raw_os_error() == Some(0) => (
            ErrorCode::Io,
            Some(InvalidData),
            "unexpected handshake reply",
        ),
        Ok(sys::RAY_IPC_ERR_HANDSHAKE) => (
            ErrorCode::Io,
            Some(ConnectionAborted),
            "handshake cut short",
        ),
        Ok(sys::RAY_IPC_ERR_TRANSPORT) => (
            ErrorCode::Io,
            Some(Unsupported),
            "transport not available on this link",
        ),
        Ok(sys::RAY_IPC_ERR_UPGRADE) => (ErrorCode::Io, Some(Other), "transport upgrade failed"),
        Ok(sys::RAY_IPC_ERR_AUTH_NEEDED) => {
            (ErrorCode::Access, None, "server requires authentication")
        }
        Ok(sys::RAY_IPC_ERR_AUTH_FAILED) => (ErrorCode::Access, None, "authentication failed"),
        Ok(sys::RAY_IPC_ERR_CREDENTIALS) => (ErrorCode::Range, None, "user:password too long"),
        Ok(sys::RAY_IPC_ERR_WIRE) => (ErrorCode::Version, None, "wire version mismatch"),
        Ok(sys::RAY_IPC_ERR_RESOURCES) => (ErrorCode::Limit, None, "out of memory or connections"),
        // Cannot happen: `connect` installs the poll first.
        Ok(sys::RAY_IPC_ERR_NO_POLL) => (ErrorCode::Other, None, "no poll attached"),
        // a future core may return a code this build has never heard of
        _ => return Error::msg(ErrorCode::Other, format!("{context}: error {code}")),
    };
    match link {
        Some(kind) => Error::caused(error_code, context, std::io::Error::new(kind, reason)),
        None => Error::msg(error_code, format!("{context}: {reason}")),
    }
}

/// A synchronous IPC connection to a RayforceDB server, made by
/// [`Connection::connect`]. Closed on drop.
///
/// The [module overview](crate::ipc) walks through its lifecycle. `{:?}` shows the
/// address and whether the connection is still usable, never the
/// credentials.
///
/// Confined to its [`crate::Runtime::scope`], like a [`Value`]: `ray_ipc_close`
/// runs on drop and reaches into the runtime, so the heap has to still be mapped
/// then. Being `!Send` is what keeps it inside, because the bounds on
/// `Runtime::scope` are spelled in terms of `Send`.
///
/// Its connection lives in the runtime's event loop, which closes in step 1 of
/// [teardown](crate::Runtime::scope). From then on a client kept in a
/// `thread_local!` refuses every send, one from an `.ipc.on.close` hook
/// included.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so, twice over: it builds engine objects,
/// which belong to the runtime thread; and `!Send` is also what confines it to
/// its scope. It has both from the [`Poll`] it holds.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::ipc::Connection>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::ipc::Connection>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::ipc::Connection>();
/// ```
pub struct Connection {
    /// The address connected to, as given, for `Debug`.
    addr: String,
    /// The loop the connection lives in. Every use of the connection is
    /// gated on it being open.
    poll: Poll,
    /// The connection's slot in the loop, which another connection takes
    /// once this one closes.
    handle: i64,
    /// When the connection was opened: with `handle`, its identity, unless
    /// a later connection in the slot was opened within the same clock tick.
    /// See [`opened_ns`].
    opened_ns: i64,
    /// Set the first time the client finds its slot without this connection,
    /// and never cleared: from then on a later connection in the slot cannot
    /// pass as this one, however coarse the clock. A failed exchange asks as
    /// the send returns, before a later connect can take the slot. A close the
    /// loop read is found the next time the client is used, dropped included.
    /// Two gaps are left, both needing the next connection in the slot to be
    /// opened within the clock tick this one was: the loop closed the
    /// connection and nothing asked the client before the next connection
    /// took the slot; or a frame the server pushed during an exchange closed
    /// this connection and opened another here before the send returned.
    closed: Cell<bool>,
    /// The deadline of a request sent without one of its own, in the core's
    /// milliseconds; 0 waits as long as the server takes.
    request_timeout_ms: i64,
}

/// The address and whether the connection is still usable: its loop open and
/// its slot still holding it. Never the credentials it logged in with.
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("addr", &self.addr)
            .field("open", &self.is_alive())
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Connect to `addr`, with what `opts` sets: credentials and the
    /// connect and request timeouts. See [`ConnectOptions`]. The
    /// connection lives in the runtime's event loop, which this creates if
    /// [`Runtime::poll`] has not.
    ///
    /// `addr` is `HOST:PORT`: an IPv4 or IPv6 address, the latter in
    /// brackets as in `[::1]:5000`, or a host name. The name is resolved
    /// by the core, which tries each address it resolves to in turn. That
    /// is why it is a string and not std's `ToSocketAddrs`, unlike a
    /// server's: resolving here would hand the core one address, and a
    /// host whose first address refuses would fail where the core goes on
    /// to the next.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     assert_eq!(i64::try_from(&conn.execute("(+ 1 2)")?)?, 3);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// A port nothing listens on is refused at once, so this runs without a
    /// server, provided nothing listens on port 1:
    ///
    /// ```
    /// use rayforce::{ipc, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     let err = ipc::Connection::connect(rt, "127.0.0.1:1", &ipc::ConnectOptions::default())
    ///         .unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Io);
    ///     assert!(err.to_string().ends_with("connection refused"), "{err}");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// A failure names its cause, and its [`ErrorCode`]
    /// sorts it:
    ///
    /// - [`Io`](crate::ErrorCode::Io): the server refused the connection, did
    ///   not answer in time, cut the handshake short or answered it with a
    ///   reply this client does not know, or the socket failed with some
    ///   other OS error; also a transport the link cannot take, or a failed
    ///   move off TCP. Each carries a `std::io::Error` as its cause, which
    ///   [`Error::get_ref`](crate::Error::get_ref) returns, so a retry
    ///   decides by its `std::io::ErrorKind`: `ConnectionRefused`,
    ///   `TimedOut`, `ConnectionAborted` for a handshake cut short,
    ///   `InvalidData` for a reply not understood, `Unsupported` for the
    ///   transport, `Other` for the move, and the OS error's own.
    /// - [`Access`](crate::ErrorCode::Access): the server requires
    ///   credentials and `opts` has none, or it rejected the ones given.
    /// - [`Version`](crate::ErrorCode::Version): the server speaks a
    ///   different wire version.
    /// - [`Range`](crate::ErrorCode::Range): `user:password` is longer than
    ///   the 254 bytes the handshake carries, or a timeout is zero or past
    ///   `i32::MAX` milliseconds.
    /// - [`Limit`](crate::ErrorCode::Limit): the core ran out of memory or
    ///   connections; back off and retry.
    /// - [`Domain`](crate::ErrorCode::Domain): `addr` is not `HOST:PORT`
    ///   with a port from 1 to 65535, or the host, the user or the password
    ///   holds a NUL byte.
    /// - [`Other`](crate::ErrorCode::Other): the runtime's event loop is
    ///   closed, from step 1 of its [teardown](crate::Runtime::scope) on.
    ///
    /// Two of those read less plainly than they look:
    ///
    /// - `timed out` also covers a server that is alive and listening but busy
    ///   inside a long evaluation: the core folds `EAGAIN`/`EWOULDBLOCK` in
    ///   with `ETIMEDOUT`, because from here they are the same silence.
    /// - The OS error text behind the last case comes from `errno`, which the
    ///   core does not reliably bridge from `WSAGetLastError()` on Windows.
    ///   Only the Unix targets are built and tested here. A host that fails
    ///   to resolve arrives through it as `No route to host`, because that is
    ///   the `errno` the core stamps on a name-resolution failure.
    pub fn connect(_rt: &Runtime, addr: &str, opts: &ConnectOptions) -> Result<Self> {
        assert_on_runtime_thread("ipc::Connection::connect");
        // 0 is the core's 5 s default; `millis` refuses a zero timeout.
        let timeout_ms = opts.client.connect_timeout_ms()?.unwrap_or(0);
        let request_timeout_ms = opts.client.request_timeout_ms()?.map_or(0, i64::from);
        let HostPort { host, port } = HostPort::parse("ipc::Connection::connect", addr)?;
        let credentials = opts.client.c_credentials()?;
        // Null without credentials: the core then reports a server that
        // requires them, where an empty password would be a rejected one.
        let (user, password) = credentials
            .as_ref()
            .map_or((ptr::null(), ptr::null()), |(user, password)| {
                (user.as_ptr(), password.as_ptr())
            });
        // The connection lives in the loop, which the runtime owns.
        let poll = Poll::install_for("ipc::Connection::connect")?;
        let handle =
            poll.connect_with("ipc::Connection::connect", opts.client.read_only(), || {
                // SAFETY: on the runtime's thread (asserted above), with the loop
                // `install_for` attached; `host` is NUL-terminated and `user` and
                // `password` null or NUL-terminated, all outliving the call,
                // which only reads them.
                let handle = unsafe {
                    sys::ray_ipc_connect(host.as_ptr(), port, user, password, timeout_ms)
                };
                if handle < 0 {
                    // Read first: the formatting below allocates, which may set it.
                    let os = std::io::Error::last_os_error();
                    return Err(connect_error(
                        handle,
                        os,
                        format!("connect to {addr} failed"),
                    ));
                }
                Ok(handle)
            })?;
        let Some(opened_ns) = opened_ns(handle) else {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("connect to {addr} failed: the new connection did not resolve"),
            ));
        };
        Ok(Self {
            addr: addr.to_owned(),
            poll,
            handle,
            opened_ns,
            closed: Cell::new(false),
            request_timeout_ms,
        })
    }

    /// Send a Rayfall source string for the server to evaluate, returning the
    /// response. Waits until the connection's
    /// [`request_timeout`](ConnectOptions::request_timeout), and without one
    /// as long as the server takes; see
    /// [`execute_timeout`](Self::execute_timeout) for a deadline of its own.
    ///
    /// The server reads the bytes of `query` as source text, as its own REPL
    /// would.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::{ipc, Runtime, ErrorCode};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     assert_eq!(i64::try_from(&conn.execute("(+ 1 2)")?)?, 3);
    ///     // The server's own error; the connection stays open.
    ///     let err = conn.execute("(undefined_symbol_xyz)").unwrap_err();
    ///     assert_ne!(err.code(), ErrorCode::Io);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub fn execute(&self, query: &str) -> Result<Value> {
        self.send(Value::string_bytes(query.as_bytes())?)
    }

    /// [`execute`](Self::execute), giving up once `timeout` has passed; see
    /// [`send_timeout`](Self::send_timeout) for what an expiry does to the
    /// connection.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::{ipc, Runtime, ErrorCode};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     use std::time::Duration;
    ///     match conn.execute_timeout("(sum (til 1000000))", Duration::from_millis(500)) {
    ///         Ok(v) => println!("{v}"),
    ///         // The deadline passed: the connection is closed, so connect again.
    ///         Err(e) if e.code() == ErrorCode::Io => println!("gave up: {e}"),
    ///         Err(e) => return Err(e),
    ///     }
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As [`send_timeout`](Self::send_timeout).
    pub fn execute_timeout(&self, query: &str, timeout: Duration) -> Result<Value> {
        self.send_timeout(Value::string_bytes(query.as_bytes())?, timeout)
    }

    /// Send a pre-built message value, returning the response. Waits until
    /// the connection's [`request_timeout`](ConnectOptions::request_timeout),
    /// and without one as long as the server takes.
    ///
    /// `msg` is anything that converts into a [`Value`]: a handle of any
    /// kind, by value or by reference, or a Rust value such as an `i64`. The
    /// server evaluates a string as source text, as
    /// [`execute`](Self::execute) sends it, and a list whose first item is a
    /// function name as a call.
    ///
    /// If the server goes away mid-exchange, this fails and the client is
    /// closed, as after a [`send_timeout`](Self::send_timeout) expiry.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::text::sym;
    /// use rayforce::types::List;
    /// use rayforce::{ipc, Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     let call = Value::<List>::try_from([Value::try_from(sym("til"))?, Value::try_from(3)?])?;
    ///     println!("{}", conn.send(&call)?);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - The error converting `msg` into a [`Value`]; nothing is sent.
    /// - The server's error, with its own code. The connection stays open.
    /// - [`ErrorCode::Io`]: the server went away mid-exchange, the request
    ///   timeout passed, which closes the connection as a
    ///   [`send_timeout`](Self::send_timeout) expiry does, or this client was
    ///   closed before the call by an earlier expiry or hang-up.
    /// - [`ErrorCode::Other`]: the runtime's event loop is closed, from step 1
    ///   of its [teardown](crate::Runtime::scope) on, or the core failed the
    ///   send without an answer.
    pub fn send(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<Value> {
        self.round_trip(
            &msg.try_into().map_err(Into::into)?,
            self.request_timeout_ms,
        )
    }

    /// [`send`](Self::send), giving up once `timeout` has passed.
    ///
    /// The deadline covers the whole round trip, the request write included.
    /// On expiry the core sends the server the same cancel as Ctrl-C, closes
    /// the connection, and this returns an `io` error. The client stays closed:
    /// every later call on it fails with an `io` error too, without touching
    /// the network, so connect again to carry on. Closing is the core's call,
    /// and a forced one: a response carries no request id, so a late one
    /// would be taken as the answer to the next request.
    ///
    /// `timeout` is rounded up to whole milliseconds. Zero is refused with
    /// [`ErrorCode::Range`] before anything is sent, as a zero connect or
    /// request timeout is. One too long for
    /// the core's clock is cut to about 146 million years, the most it can
    /// add without overflow.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::{ipc, Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     use std::time::Duration;
    ///     let reply = conn.send_timeout(Value::try_from(42)?, Duration::from_secs(1))?;
    ///     assert_eq!(i64::try_from(&reply)?, 42);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - As [`send`](Self::send).
    /// - [`ErrorCode::Io`]: the deadline passed. The connection is closed.
    /// - [`ErrorCode::Range`]: `timeout` is zero.
    pub fn send_timeout(
        &self,
        msg: impl TryInto<Value, Error: Into<Error>>,
        timeout: Duration,
    ) -> Result<Value> {
        self.round_trip(&msg.try_into().map_err(Into::into)?, timeout_ms(timeout)?)
    }

    /// One synchronous exchange; `timeout_ms` 0 waits as long as it takes.
    fn round_trip<K: Kind>(&self, msg: &Value<K>, timeout_ms: i64) -> Result<Value> {
        let handle = self.live_handle()?;
        // SAFETY: `msg` is live on the runtime's thread (a `Value`'s
        // invariant), and the send borrows it; `handle` is this client's open
        // connection in the open loop (`live_handle`). The answer is owned.
        let r = unsafe { sys::ray_ipc_send_timeout(handle, msg.as_ptr(), timeout_ms) };
        if r.is_null() {
            return Err(Error::fixed(ErrorCode::Other, &"ipc send failed"));
        }
        // SAFETY: the send's answer, owned and not yet used: what `check` takes.
        let r = unsafe { check(r) };
        // An error is either the server's answer, with the connection
        // intact, or the core's own, some of which close it: an expired
        // deadline, or a peer gone mid-exchange. Only the slot tells them
        // apart, as a server can answer with any error. Asked as the send
        // returns, before a later connect can take the slot, it answers on
        // any clock, and the answer latches.
        if r.is_err() {
            self.is_closed();
        }
        // SAFETY: `check` passed `r` on as owned and not an error.
        let r = unsafe { materialize(r?) }?;
        // SAFETY: `materialize` answers an owned, non-error object, whose
        // reference passes to the returned `Value`.
        Ok(unsafe { Value::from_owned(r) })
    }

    /// Whether the core has closed this client's connection: its slot no
    /// longer holds the connection this client opened, as far as
    /// [`opened_ns`] can tell. The first `true` latches in `closed`.
    fn is_closed(&self) -> bool {
        if !self.closed.get() && opened_ns(self.handle) != Some(self.opened_ns) {
            self.closed.set(true);
        }
        self.closed.get()
    }

    /// The handle, unless the loop it lives in is closed or the core has
    /// closed the connection: a send timed out, the server went away during
    /// an exchange, or the loop read its hang-up. Its slot may hold another
    /// connection by then, which this client must never reach.
    ///
    /// The loop is asked first. From step 1 of
    /// [teardown](crate::Runtime::scope) on, its destroy closes every
    /// connection, and a send from a close hook would free the selector the
    /// destroy is still walking. `Subscription::live_poll` in q.rs keeps the
    /// same order; change both together.
    fn live_handle(&self) -> Result<i64> {
        self.poll.check_current_for("ipc::Connection")?;
        if self.is_closed() {
            return Err(Error::fixed(
                ErrorCode::Io,
                &"ipc::Connection: the connection is closed (a send timed out, or the \
                 server went away)",
            ));
        }
        Ok(self.handle)
    }

    /// Whether the connection is still usable: its event loop is open, and
    /// the core has not closed it after a send timed out, the server went
    /// away mid-exchange, or the loop read its hang-up. A peer gone since
    /// the last exchange shows once [`Poll::run_for`] reads its hang-up, or
    /// at the next send, which fails. Asks nothing of the network.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     let opts = ipc::ConnectOptions::default();
    ///     let mut conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &opts)?;
    ///     if !conn.is_alive() {
    ///         conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &opts)?;
    ///     }
    ///     conn.execute("(+ 1 2)")?;
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.live_handle().is_ok()
    }

    /// Send `msg` for the server to evaluate, and return without waiting: the
    /// server sends no answer, and an error it hits is not reported here.
    ///
    /// `Ok` means the core wrote the message, not that the server evaluated
    /// it.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::text::sym;
    /// use rayforce::{ipc, Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     conn.send_async(Value::try_from(sym("ping"))?)?;
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - The error converting `msg` into a [`Value`]; nothing is sent.
    /// - [`ErrorCode::Io`]: this client was closed before the call.
    /// - The core's error when the write fails.
    /// - [`ErrorCode::Other`]: the runtime's event loop is closed, from step 1
    ///   of its [teardown](crate::Runtime::scope) on.
    pub fn send_async(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<()> {
        let msg: Value = msg.try_into().map_err(Into::into)?;
        let handle = self.live_handle()?;
        // SAFETY: `msg` is live on the runtime's thread (a `Value`'s
        // invariant), and the send borrows it; `handle` is this client's open
        // connection in the open loop (`live_handle`).
        let e = unsafe { sys::ray_ipc_send_async(handle, msg.as_ptr()) };
        Error::check_code(e, || "ipc send_async".into())
    }

    /// Close the connection now rather than on drop.
    ///
    /// Closing a client the core has already closed, after an expiry or a
    /// hang-up, or once the event loop is closed, does nothing.
    ///
    /// ```no_run
    /// // Needs a server: rayforce -p 5000
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;
    ///     conn.execute("(set x 1)")?;
    ///     conn.close();
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    pub fn close(self) {
        drop(self);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Closing a connection releases engine objects held for it, so this
        // has to run while the heap is still mapped. It does: a client cannot
        // leave its scope's thread, which drops it before the runtime. Once
        // the loop is closed, the loop's teardown closes the connection.
        if let Ok(handle) = self.live_handle() {
            // SAFETY: the open loop still holds this client's connection in
            // `handle` (`live_handle`), and nothing uses the handle after.
            unsafe { sys::ray_ipc_close(handle) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ErrorCode, Runtime};
    use std::io::{self, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Instant;

    /// A peer that completes each client's handshake as a server without
    /// authentication does, then hands the socket to `then`. The integration
    /// tests' `support::ipc::handshake_peer`, which a unit test cannot reach.
    fn handshake_peer(then: fn(TcpStream)) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut sock in listener.incoming().flatten() {
                thread::spawn(move || {
                    let mut hs = [0u8; 2];
                    if sock.read_exact(&mut hs).is_ok() && sock.write_all(&[hs[0], 0]).is_ok() {
                        then(sock);
                    }
                });
            }
        });
        port
    }

    /// A peer that never answers.
    fn silent_peer() -> u16 {
        handshake_peer(|mut sock| {
            let _ = io::copy(&mut sock, &mut io::sink());
        })
    }

    #[test]
    fn a_timed_out_client_stays_closed_when_the_next_connection_shares_its_stamp() {
        // On a coarse wall clock, Linux's jiffies clocksource for one, the
        // connection that takes the freed slot can be stamped with the same
        // opened time. Copying the stamp over stands in for that clock.
        Runtime::scope(|rt| {
            let port = silent_peer();
            let mut stale =
                Connection::connect(rt, &format!("127.0.0.1:{port}"), &ConnectOptions::default())
                    .unwrap();
            assert!(stale
                .execute_timeout("1", Duration::from_millis(50))
                .is_err());

            let live =
                Connection::connect(rt, &format!("127.0.0.1:{port}"), &ConnectOptions::default())
                    .unwrap();
            assert_eq!(live.handle, stale.handle, "the freed slot is reused");
            stale.opened_ns = live.opened_ns;

            let sent = stale.send_async(1);
            assert!(
                sent.is_err(),
                "the stale client reached the next connection"
            );
            drop(stale);
            assert_eq!(
                opened_ns(live.handle),
                Some(live.opened_ns),
                "dropping the stale client closed the next connection"
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_client_refused_once_stays_closed_when_the_next_connection_shares_its_stamp() {
        // The loop reads the peer's hang-up and closes the connection, so the
        // client learns of it only when it is next used. Told the connection
        // is gone, the caller connects again, and the next connection takes
        // the freed slot before the stale client drops. Copying the stamp
        // over stands in for a coarse clock, as above.
        Runtime::scope(|rt| {
            let peer = handshake_peer(drop);
            let mut stale =
                Connection::connect(rt, &format!("127.0.0.1:{peer}"), &ConnectOptions::default())?;
            let poll = rt.poll()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while opened_ns(stale.handle).is_some() {
                assert!(Instant::now() < deadline, "the loop never read the hang-up");
                poll.run_for(Duration::from_millis(10))?;
            }
            let refused = stale
                .send_async(1)
                .expect_err("the loop closed the connection");
            assert_eq!(refused.code(), ErrorCode::Io, "{refused}");

            let live = Connection::connect(
                rt,
                &format!("127.0.0.1:{}", silent_peer()),
                &ConnectOptions::default(),
            )?;
            assert_eq!(live.handle, stale.handle, "the freed slot is reused");
            stale.opened_ns = live.opened_ns;

            let sent = stale.send_async(1);
            assert!(
                sent.is_err(),
                "the stale client reached the next connection"
            );
            drop(stale);
            assert_eq!(
                opened_ns(live.handle),
                Some(live.opened_ns),
                "dropping the stale client closed the next connection"
            );
            Ok(())
        })
        .unwrap();
    }
}
