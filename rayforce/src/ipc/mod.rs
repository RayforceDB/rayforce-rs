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
//! [`ConnectOptions`] sets: credentials, a connect timeout, a request
//! timeout and a [`Keepalive`]. Its [`execute`](Connection::execute) and
//! [`send`](Connection::send) block until the server answers, or until the
//! request timeout, and their `_timeout` forms give up after a deadline of
//! their own. [`send_async`](Connection::send_async) sends and waits for no
//! answer.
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
//!   unguarded, until the runtime's teardown. [`Server::close`] stops it
//!   listening.
//! - The guard is a stopgap until the core stops a request whose client hung
//!   up (RayforceDB/rayforce#2505). The core has a time limit per request
//!   now, which the budget is to move to (RayforceDB/rayforce-rs#152).
//!
//! Everything here reaches the engine, so it runs on the thread of a live
//! [`Runtime::scope`](crate::Runtime::scope), and every handle is `!Send`.

pub(crate) mod serve;

pub use serve::{By, Ended, RequestEnd, ServeOptions, Server, Wire};

pub use crate::connect::Keepalive;

use crate::connect::{ClientOptions, HostPort};
use crate::error::{check, materialize, Error, ErrorCode, Result};
use crate::poll::{Poll, Selector};
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::types::Kind;
use crate::value::Value;
use rayforce_sys as sys;
use std::fmt;
use std::num::NonZeroU64;
use std::ptr;
use std::time::Duration;

/// What [`Connection::connect`] takes beyond the address. The default is no
/// credentials, the core's 5 s to connect, no limit on a request and
/// [`Keepalive::Auto`]; set what you need by chaining:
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
/// wire, with the same methods where the wires share a setting.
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
    /// `&str` is copied, and stays yours. The core clears its login buffer
    /// once the handshake is over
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

    /// How the connection notices a server that vanished without closing; see
    /// [`Keepalive`]. Without one it is [`Keepalive::Auto`]. A server found
    /// dead closes the connection, as one that hung up does: a request
    /// waiting for its answer fails with [`Io`](ErrorCode::Io).
    ///
    /// `connect` refuses a zero budget with [`Range`](ErrorCode::Range), as
    /// it does a timeout, and one past `i32::MAX` milliseconds.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::ipc::{ConnectOptions, Keepalive};
    /// let opts = ConnectOptions::default().keepalive(Keepalive::Budget(Duration::from_secs(25)));
    /// ```
    #[must_use]
    pub fn keepalive(mut self, keepalive: Keepalive) -> Self {
        self.client.set_keepalive(keepalive);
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
    /// servers keep theirs. A connection copies the runtime's read-only flag
    /// when it is made, so `connect` sets the flag for that moment and puts
    /// back the one it found.
    ///
    /// With none set, a connection is read-only if the runtime's q server is,
    /// or, while no q server has been served, if its native server is: the
    /// table on [`Wire::serve`](Wire#connections-out-of-the-runtime) has each
    /// case.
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

/// The serial of the connection in slot `handle` of the runtime's poll, or
/// `None` when the slot holds no connection.
///
/// A slot is reused: the next connection opened takes the lowest free one, so
/// the slot alone does not say which connection sits there. The serial does:
/// the core numbers every selector it registers from one process-wide count
/// that never repeats and never answers 0 (`ray_poll_next_serial`,
/// src/core/poll.c), so a later connection in the slot never has this one's.
/// The serial is the identity RayforceDB/rayforce#2380 asked for; the core
/// documents and tests it as such.
fn serial(handle: i64) -> Option<NonZeroU64> {
    // SAFETY: on the runtime's thread, as every caller is, with its loop
    // open: the core reads the runtime's poll unlocked. A handle that names
    // no connection of that poll is answered 0, not dereferenced.
    NonZeroU64::new(unsafe { sys::unstable::ray_ipc_handle_serial(handle) })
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

/// The error for a failed `ray_ipc_connect_with`, which answered `code`; `os` is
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
        // errno 0 for a reply this client does not know, ECONNRESET for a
        // server that closed (`RAY_IPC_ERR_HANDSHAKE`, include/rayforce.h).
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
/// Confined to its [`crate::Runtime::scope`], like a [`Value`]:
/// `ray_ipc_close_serial` runs on drop and reaches into the runtime, so the
/// heap has to still be mapped then. Being `!Send` is what keeps it inside,
/// because the bounds on `Runtime::scope` are spelled in terms of `Send`.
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
    /// The connection's selector, read through [`serial`]: its slot in the
    /// loop, which another connection takes once this one closes, and its
    /// serial, which that one does not share.
    selector: Selector,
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
    ///   the 254 bytes the handshake carries, or a timeout or keepalive
    ///   budget is zero or past `i32::MAX` milliseconds.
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
        let defaults = sys::RAY_IPC_OPEN_OPTS_DEFAULT;
        let open = sys::ray_ipc_open_opts_t {
            timeout_ms: opts
                .client
                .connect_timeout_ms()?
                .unwrap_or(defaults.timeout_ms),
            keepalive_ms: opts.client.keepalive_ms()?,
            ..defaults
        };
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
                // `password` null or NUL-terminated, all outliving the call
                // with `open`, which only reads them.
                let handle = unsafe {
                    sys::ray_ipc_connect_with(host.as_ptr(), port, user, password, &raw const open)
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
        let Some(selector) = Selector::read(handle, serial) else {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("connect to {addr} failed: the new connection did not resolve"),
            ));
        };
        Ok(Self {
            addr: addr.to_owned(),
            poll,
            selector,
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
    /// The deadline covers the request write and the wait for the answer. It
    /// does not cut short a request the server pushes here meanwhile, which
    /// runs to its end first, so a server that keeps pushing can hold the
    /// call past it.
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
        // deadline, or a peer gone mid-exchange. The next use asks the slot,
        // which tells them apart.
        // SAFETY: `check` passed `r` on as owned and not an error.
        let r = unsafe { materialize(r?) }?;
        // SAFETY: `materialize` answers an owned, non-error object, whose
        // reference passes to the returned `Value`.
        Ok(unsafe { Value::from_owned(r) })
    }

    /// The handle, unless the loop it lives in is closed or the core has
    /// closed the connection: a send timed out, the server went away during
    /// an exchange, or the loop read its hang-up; either way its slot no
    /// longer holds the connection with this client's [`serial`]. The slot
    /// may hold another connection by then, which this client must never
    /// reach.
    ///
    /// The loop is asked first ([`Poll::live_ptr_holding_by`]). From step 1 of
    /// [teardown](crate::Runtime::scope) on, its destroy closes every
    /// connection, and the crate refuses every send, a close hook's
    /// included: a peer that has stopped reading or answering would hold the
    /// teardown up. The core's destroy fails a sync send with no deadline at
    /// once, but one with a deadline waits up to it, and an async send waits
    /// with none until the peer takes its bytes.
    fn live_handle(&self) -> Result<i64> {
        self.poll.live_ptr_holding_by(
            "ipc::Connection",
            || self.selector.is_held(serial),
            &"ipc::Connection: the connection is closed (a send timed out, or the \
             server went away)",
        )?;
        Ok(self.selector.id())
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

    /// Send `msg` for the server to evaluate, and wait for no answer: the
    /// server sends none, and an error it hits is not reported here.
    ///
    /// The call returns once the connection has taken the message. It has no
    /// deadline, the [`request_timeout`](ConnectOptions::request_timeout)
    /// included, so a server that has stopped reading holds it once the
    /// buffers between are full.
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
        if self.poll.is_current() {
            // SAFETY: the loop is open on this thread; the core closes the
            // connection in `handle` only while it has this client's serial,
            // so a later connection in the slot is left open.
            unsafe {
                sys::unstable::ray_ipc_close_serial(
                    self.selector.id(),
                    self.selector.serial().get(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ipc::{handshake_peer, read_body, silent_peer};
    use crate::test_support::pump_until_holds;
    use crate::{ErrorCode, Runtime};

    /// A client whose peer hangs up after the handshake, once the loop has
    /// read the hang-up and closed its connection, which nothing has asked
    /// the client about.
    fn connect_and_wait_until_closed(rt: &Runtime) -> Result<Connection> {
        let peer = handshake_peer(drop);
        let stale =
            Connection::connect(rt, &format!("127.0.0.1:{peer}"), &ConnectOptions::default())?;
        assert!(
            pump_until_holds(&rt.poll()?, || serial(stale.selector.id()).is_none()),
            "the loop never read the hang-up"
        );
        Ok(stale)
    }

    /// Connect again, which takes the slot `stale`'s closed connection
    /// freed, and check that `stale` cannot reach the new connection and
    /// that dropping it leaves the new one open.
    fn assert_told_from_its_successor(rt: &Runtime, stale: Connection) -> Result<()> {
        let live = Connection::connect(
            rt,
            &format!("127.0.0.1:{}", silent_peer()),
            &ConnectOptions::default(),
        )?;
        assert_eq!(
            live.selector.id(),
            stale.selector.id(),
            "the freed slot is reused"
        );
        let refused = stale
            .send_async(1)
            .expect_err("the stale client reached the next connection");
        assert_eq!(refused.code(), ErrorCode::Io, "{refused}");
        // With a deadline: a request that reached the silent peer would
        // wait on it.
        let refused = stale
            .execute_timeout("1", Duration::from_millis(50))
            .expect_err("the stale client reached the next connection");
        assert_eq!(refused.code(), ErrorCode::Io, "{refused}");
        // A deadline that passed is `Io` too: only `live_handle`'s refusal
        // says the request never left.
        assert!(
            refused.to_string().contains("the connection is closed"),
            "{refused}"
        );
        drop(stale);
        assert!(
            live.is_alive(),
            "dropping the stale client closed the next connection"
        );
        Ok(())
    }

    #[test]
    fn a_timed_out_client_is_told_from_the_next_connection_in_its_slot() {
        // The expiry closes the connection, and the next connection takes
        // the freed slot.
        Runtime::scope(|rt| {
            let port = silent_peer();
            let stale =
                Connection::connect(rt, &format!("127.0.0.1:{port}"), &ConnectOptions::default())?;
            assert!(stale
                .execute_timeout("1", Duration::from_millis(50))
                .is_err());
            assert_told_from_its_successor(rt, stale)
        })
        .unwrap();
    }

    #[test]
    fn a_client_refused_once_is_told_from_the_next_connection_in_its_slot() {
        // The loop reads the peer's hang-up and closes the connection, so the
        // client learns of it only when it is next used. Told the connection
        // is gone, the caller connects again, and the next connection takes
        // the freed slot before the stale client drops.
        Runtime::scope(|rt| {
            let stale = connect_and_wait_until_closed(rt)?;
            let refused = stale
                .send_async(1)
                .expect_err("the loop closed the connection");
            assert_eq!(refused.code(), ErrorCode::Io, "{refused}");
            assert_told_from_its_successor(rt, stale)
        })
        .unwrap();
    }

    #[test]
    fn a_client_whose_server_died_mid_exchange_is_told_from_the_next_connection() {
        // The exchange itself closes the connection: the peer reads the
        // request and hangs up, the exchange reads its EOF, and the core
        // deregisters the connection before the next one takes the freed
        // slot.
        Runtime::scope(|rt| {
            let port = handshake_peer(|mut sock| drop(read_body(&mut sock)));
            let stale =
                Connection::connect(rt, &format!("127.0.0.1:{port}"), &ConnectOptions::default())?;
            let e = stale
                .execute("1")
                .expect_err("the peer hung up mid-exchange");
            assert_eq!(e.code(), ErrorCode::Io, "{e}");
            assert_told_from_its_successor(rt, stale)
        })
        .unwrap();
    }

    #[test]
    fn a_client_never_asked_since_the_loop_closed_it_is_told_from_the_next_connection() {
        // The loop reads the peer's hang-up and closes the connection, and
        // nothing asks the client before the next connection takes the freed
        // slot: the stale client, with the same handle, is refused, and
        // dropping it leaves the next connection open.
        Runtime::scope(|rt| assert_told_from_its_successor(rt, connect_and_wait_until_closed(rt)?))
            .unwrap();
    }
}
