//! The q wire: talk to kdb+ and other q peers, serve them, and decode q
//! messages read elsewhere.
//!
//! q's IPC is a framed protocol over TCP. A connection opens with a login
//! handshake, `user:password` and a capability byte, and then carries
//! messages: an 8-byte header (endianness, [`MsgType`], a compression flag,
//! the total length) and a body in q's own serialization. A sync message asks
//! for a [`MsgType::Response`]; an async one is a push that gets no answer.
//! The module wraps the `rayforce-q` bridge (`q.c`/`q.h`), built by
//! `rayforce-sys` from the copy it vendors, or from a checkout
//! `RAYFORCE_Q_SRC` names, which translates q's types to the core's on the
//! way in and out.
//!
//! # Connecting and asking
//!
//! [`Connection::connect`] opens a connection and logs in, with the
//! credentials, timeouts and [`Keepalive`] a [`ConnectOptions`] sets. Its
//! [`execute`](Connection::execute) sends q source text for the peer to
//! evaluate, and [`send`](Connection::send) sends a value; each blocks until
//! the answer arrives, decoded into a [`Value`], or the connection's request
//! timeout runs out. An error the peer answers with leaves the connection
//! open; a failed exchange shuts it for good, and every later call fails
//! with [`ErrorCode::Io`]. Dropping the connection, or
//! [`close`](Connection::close), closes the socket.
//!
//! ```no_run
//! // Needs a q process listening on port 5010.
//! use rayforce::{q, Runtime};
//! Runtime::scope(|rt| {
//!     let conn = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?;
//!     let fills = conn.execute("select from fixmsgs where i > 0")?;
//!     println!("{fills}");
//!     Ok(())
//! })?;
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Receiving pushes: the event loop
//!
//! A blocking client cannot take a push: a frame the peer sends unasked
//! would be read as the answer to the next call. To subscribe to a
//! tickerplant, or to any publisher that pushes, hand the connection to the
//! runtime's event loop with [`Connection::attach`]. The loop, a [`Poll`],
//! reads every frame that arrives while [`Poll::run_for`] runs and dispatches
//! a push to the function the publisher names, which you bind with
//! [`Runtime::bind_vary`](crate::Runtime::bind_vary). The
//! [`Subscription`] that `attach` returns still asks and answers, and
//! [`Subscription::is_alive`] turns false once the peer is gone; that, not an
//! error, is how a hang-up shows.
//!
//! # Serving q peers
//!
//! **Anyone who can reach the port can run code in the runtime.** The
//! listener binds the address it is given, and `0.0.0.0` is every
//! interface. With no password set, any client that connects can evaluate
//! code in this runtime. Keep the port behind a firewall, or require a
//! password with [`ServeOptions::password`].
//! [`ServeOptions::read_only`] narrows what a client may run, but a
//! read-only client still reads and queries.
//!
//! `poll.q().serve(addr, &opts)`, [`Wire::serve`], listens on an address of
//! the same loop, as `rayforce -q` does: a string a peer sends sync is
//! evaluated as Rayfall and answered, and a call it pushes,
//! `(upd; payload)`, runs whatever `upd` names. A runtime that defines `upd`
//! and serves a port is an RDB a q publisher can write into.
//!
//! # Messages read elsewhere
//!
//! [`encode`] builds a whole message from a value, and [`decode_response`]
//! and [`decode_response_cols`] turn a response a transport of your own read
//! back into a value. They do no I/O, so a thread of yours can own the
//! socket while the runtime's thread decodes. A keyed table from a q peer
//! decodes as a [`Value<KeyedTable>`](KeyedTable).
//!
//! Everything here reaches the engine, so it runs on the thread of a live
//! [`Runtime::scope`](crate::Runtime::scope), and every handle is `!Send`.

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::{CStr, CString};
use std::marker::PhantomData;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::fd::BorrowedFd;
use std::os::raw::{c_char, c_int};
use std::time::Duration;

use rayforce_sys as sys;

use crate::connect::{millis, ClientOptions, HostPort};
use crate::error::{check, owned, Error, ErrorCode, Result};
use crate::poll::{Access, Poll, Selector};
use crate::runtime::{assert_on_runtime_thread, debug_assert_on_runtime_thread, Runtime};
use crate::types::{Kind, List, Table};
use crate::value::Value;

/// How a [`Connection`] notices a peer that vanished without closing, such as
/// a suspended host or a VPN tunnel reaped with no FIN. Without keepalive
/// nothing arrives and nothing fails, and a [`Subscription`] that only receives
/// stays alive forever.
///
/// The same three choices as the core's own client (`ray_ipc_connect_opts`).
/// The kernel does the probing, so a peer that is alive but slow to push is
/// never affected: probes only go out while nothing is in flight.
///
/// A later release may add a mode, so a `match` from outside the crate needs
/// a wildcard arm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Keepalive {
    /// The core's default: a silent peer is dead after about 60 s, with no
    /// bound on how long sent data may stay unacknowledged.
    #[default]
    Auto,
    /// No keepalive. A silent peer is waited on forever.
    Off,
    /// A silent peer is dead about this long after the last thing it sent. The
    /// first probe goes out after half the budget idle, then three more a sixth
    /// apart, each in whole seconds and at least 1. Sent data that stays
    /// unacknowledged this long also fails the connection (`TCP_USER_TIMEOUT`
    /// on Linux), which a live peer that stops reading would trip too.
    ///
    /// On Linux the kernel acts on a probe tick, so the connection can fail up
    /// to one interval late: rayforce-q measured a 25 s budget failing at
    /// 28.3 s with the peer's packets dropped.
    ///
    /// The probes' waits are bounded at both ends:
    ///
    /// - Each waits at most 32,767 s, the longest Linux takes, on every
    ///   platform
    ///   ([RayforceDB/rayforce#2587](https://github.com/RayforceDB/rayforce/issues/2587)).
    ///   From a budget of 65,534 s (about 18.2 hours) the first probe waits
    ///   that long, and from 196,602 s each later one, so a silent peer is
    ///   found dead before the budget runs out.
    /// - Under 6,000 ms the probes go out 1 s apart, their floor, and under
    ///   2,000 ms the first one waits its 1 s floor too. `TCP_USER_TIMEOUT`
    ///   is still the budget itself, so a short budget limits any
    ///   acknowledgement: one of 500 ms fails a live connection whose peer
    ///   takes longer than that to acknowledge what was sent.
    ///
    /// `connect` refuses a zero budget and one past `i32::MAX` milliseconds
    /// (about 24.8 days) with [`ErrorCode::Range`], and rounds one under 1 ms
    /// up to 1 ms.
    Budget(Duration),
}

impl Keepalive {
    /// The `keepalive_ms` `q_connect_opts` takes.
    fn c_ms(self) -> Result<c_int> {
        match self {
            Self::Auto => Ok(sys::Q_KEEPALIVE_AUTO),
            Self::Off => Ok(sys::Q_KEEPALIVE_OFF),
            Self::Budget(budget) => millis("keepalive budget", budget),
        }
    }
}

/// What [`Connection::connect`] takes beyond the address. The default is no
/// credentials, no limit on the connect or on a request, and
/// [`Keepalive::Auto`]; set what you need by chaining:
///
/// ```no_run
/// use std::time::Duration;
/// use rayforce::{q, Runtime};
/// Runtime::scope(|rt| {
///     let opts = q::ConnectOptions::default()
///         .credentials("me", "secret")
///         .connect_timeout(Duration::from_secs(2))
///         .request_timeout(Duration::from_secs(30));
///     let conn = q::Connection::connect(rt, "localhost:5010", &opts)?;
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// [`ipc::ConnectOptions`](crate::ipc::ConnectOptions) is its twin for
/// Rayforce's own wire, with the same methods where the wires share a
/// setting; it has no [`keepalive`](Self::keepalive).
///
/// `{:?}` shows the user and `<redacted>` for the password. The fields are
/// private, so a later option is not a breaking change, and a builder
/// method's result is `#[must_use]`.
#[derive(Clone, Default)]
pub struct ConnectOptions {
    client: ClientOptions,
    keepalive: Keepalive,
}

// Options are built before a scope and moved in.
assert_send_sync!(ConnectOptions, ServeOptions, Keepalive);

impl std::fmt::Debug for ConnectOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Every field is named, so a new one does not compile until it is
        // shown or redacted here.
        let Self { client, keepalive } = self;
        let mut s = f.debug_struct("ConnectOptions");
        client.debug_fields(&mut s);
        s.field("keepalive", keepalive).finish()
    }
}

impl ConnectOptions {
    /// Log in as `user` with `password`.
    ///
    /// Without credentials q's anonymous login is sent. A q peer sends one
    /// code for a refused login and a failed handshake, so `connect` reports
    /// both as [`Access`](ErrorCode::Access).
    ///
    /// `connect` refuses a NUL byte in either before anything connects, with
    /// [`Domain`](ErrorCode::Domain); the password's refusal does not quote
    /// it.
    ///
    /// `{:?}` prints `<redacted>` in place of the password. The crate's
    /// copies of it are overwritten with zeros before they are freed: the
    /// options' own, a clone's, one that a second `credentials` call
    /// replaces, and the copy `connect` makes for the C call, a refused one
    /// included. A `String` you pass in is moved in and wiped with them; a
    /// `&str` is copied, and stays yours. Not wiped is rayforce-q's login
    /// buffer, which keeps it in freed memory, and in a core dump, until
    /// overwritten
    /// ([RayforceDB/rayforce-q#79](https://github.com/RayforceDB/rayforce-q/issues/79)).
    ///
    /// ```
    /// use rayforce::q::ConnectOptions;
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
    /// login. Without one, q waits as long as the connect takes.
    ///
    /// `connect` checks it before anything connects: zero is refused with
    /// [`Range`](ErrorCode::Range), since q reads a zero timeout as none at
    /// all; it rounds up to whole milliseconds, so one under 1 ms is 1 ms;
    /// and one past `i32::MAX` milliseconds is refused with `Range`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{q, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     // Refused before any socket opens, so no server is needed.
    ///     let zero = q::ConnectOptions::default().connect_timeout(Duration::ZERO);
    ///     let err = q::Connection::connect(rt, "127.0.0.1:5010", &zero).unwrap_err();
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

    /// Give up on a request after `timeout`: it bounds every
    /// [`execute`](Connection::execute) and [`send`](Connection::send), and
    /// once the connection is [attached](Connection::attach), every
    /// [`Subscription::send`]. A request that runs out of it shuts the
    /// connection. Without one, a request waits as long as the peer takes.
    ///
    /// It is the socket's receive and send timeout (`SO_RCVTIMEO`,
    /// `SO_SNDTIMEO`), set once the login is done; rayforce-q reads it at
    /// attach as a subscription's round-trip budget.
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

    /// How the connection notices a peer that vanished without closing; see
    /// [`Keepalive`].
    ///
    /// `connect` refuses a zero budget with [`Range`](ErrorCode::Range), as
    /// it does a timeout, and one past `i32::MAX` milliseconds; see
    /// [`Keepalive::Budget`].
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::q::{ConnectOptions, Keepalive};
    /// let opts = ConnectOptions::default().keepalive(Keepalive::Budget(Duration::from_secs(25)));
    /// ```
    #[must_use]
    pub fn keepalive(mut self, keepalive: Keepalive) -> Self {
        self.keepalive = keepalive;
        self
    }

    /// Run what the peer pushes on this connection read-only, or not: this
    /// protects the program from its peer, such as a tickerplant that
    /// pushes source text. It takes hold at
    /// [`attach`](Connection::attach), where pushes start to run; a
    /// connection that is not attached runs nothing its peer sends. A
    /// read-only subscription refuses the peer's writes as a read-only
    /// server refuses its clients', and a call to a function the program
    /// bound still runs: the table on
    /// [`ServeOptions::read_only`](crate::ipc::ServeOptions::read_only) has
    /// the q column.
    ///
    /// It is this connection's own, as
    /// [`ipc::ConnectOptions::read_only`](crate::ipc::ConnectOptions::read_only)
    /// says: `attach` sets the runtime's flag for that moment, where
    /// rayforce-q copies it, and puts back the one it found.
    ///
    /// ```
    /// use rayforce::q::ConnectOptions;
    /// let opts = ConnectOptions::default().read_only(true);
    /// ```
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.client.set_read_only(read_only);
        self
    }
}

/// Set the calling thread's errno to 0, so a failure that sets none reads
/// as 0 rather than as an earlier call's: the guard in [`connect_error`].
fn clear_errno() {
    #[cfg(target_os = "linux")]
    // SAFETY: no precondition; answers the calling thread's errno slot.
    let slot = unsafe { libc::__errno_location() };
    #[cfg(target_os = "macos")]
    // SAFETY: no precondition; answers the calling thread's errno slot.
    let slot = unsafe { libc::__error() };
    // SAFETY: `slot` is this thread's own errno, live while the thread is.
    unsafe { *slot = 0 };
}

/// The error for a failed `q_connect_opts`, which answered `code`; `os` is
/// `errno` as the call left it. A failure of the link carries a
/// `std::io::Error` of its kind as the cause, as an ipc connect's does.
fn connect_error(code: c_int, os: std::io::Error, context: String) -> Error {
    match code {
        // Guard for two rayforce-q bugs that leave errno naming no failure,
        // so the cause says only that it failed: a host that does not
        // resolve fails in getaddrinfo, which answers its own code and
        // leaves errno as it found it, 0 by `clear_errno`, and a connect with
        // a timeout reads the failure with SO_ERROR and leaves errno at the
        // EINPROGRESS of its non-blocking connect
        // (RayforceDB/rayforce-q#82, tracked on #89). Remove at the
        // rayforce-q pin bump that fixes them, with `clear_errno`;
        // `a_host_that_does_not_resolve_names_no_os_error` and
        // `a_refused_connect_carries_the_os_error` fail then.
        sys::Q_ERR_SOCKET if matches!(os.raw_os_error(), Some(0 | libc::EINPROGRESS)) => {
            Error::caused(
                ErrorCode::Io,
                context,
                std::io::Error::other("connection failed"),
            )
        }
        sys::Q_ERR_SOCKET => Error::caused(ErrorCode::Io, context, os),
        sys::Q_ERR_TIMEOUT => Error::caused(
            ErrorCode::Io,
            context,
            std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"),
        ),
        sys::Q_ERR_HANDSHAKE => Error::msg(
            ErrorCode::Access,
            format!("{context}: handshake/auth failed"),
        ),
        _ => Error::msg(ErrorCode::Other, format!("{context}: error {code}")),
    }
}

/// An open connection to a Q server, made by [`Connection::connect`]. Closed
/// on drop.
///
/// It asks and waits: [`execute`](Self::execute) and [`send`](Self::send)
/// block until the answer arrives. A peer that pushes needs the event loop;
/// [`attach`](Self::attach) hands the connection to it as a [`Subscription`].
///
/// Confined to its [`crate::Runtime::scope`], like a [`Value`]: `q_close` runs
/// on drop and reaches into the runtime, so the heap has to still be mapped
/// then. Being `!Send` is what keeps it inside, because the bounds on
/// `Runtime::scope` are spelled in terms of `Send`.
///
/// `{:?}` shows the address and whether a failed exchange has shut the
/// connection, never the credentials.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so, twice over: `execute` interns symbols and
/// builds engine objects, which belong to the thread that owns the
/// [`crate::Runtime`]; and that marker is also what confines it to its scope.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::q::Connection>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::q::Connection>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::q::Connection>();
/// ```
pub struct Connection {
    fd: i32,
    /// The address connected to, as given, for `Debug`; a [`Subscription`]
    /// takes it over.
    addr: String,
    /// Set by the first failed exchange, which shuts the socket: every later
    /// call fails. For `Debug`; the socket itself refuses the calls.
    shut: Cell<bool>,
    /// The read-only setting the options asked for, applied at `attach`.
    read_only: Option<bool>,
    _not_send: PhantomData<*mut ()>,
}

/// The address and whether the connection is still usable, until a failed
/// exchange shut it. Never the credentials it logged in with.
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("addr", &self.addr)
            .field("open", &self.is_alive())
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Connect to the q peer at `addr` and log in, with what `opts` sets:
    /// credentials, the connect and request timeouts and the [`Keepalive`].
    /// See [`ConnectOptions`].
    ///
    /// `addr` is `HOST:PORT`: an IPv4 or IPv6 address, the latter in
    /// brackets as in `[::1]:5000`, or a host name. The name is resolved
    /// by rayforce-q, which tries each address it resolves to in turn. That
    /// is why it is a string and not std's `ToSocketAddrs`, unlike a
    /// server's, as
    /// [`ipc::Connection::connect`](crate::ipc::Connection::connect) says.
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use std::time::Duration;
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let opts = q::ConnectOptions::default().connect_timeout(Duration::from_secs(5));
    ///     let conn = q::Connection::connect(rt, "localhost:5010", &opts)?;
    ///     assert_eq!(i64::try_from(&conn.execute("1+2")?)?, 3);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// The options are checked before anything connects.
    ///
    /// - [`ErrorCode::Io`]: the socket failed or the connect timed out. It
    ///   carries a `std::io::Error` as its cause, which
    ///   [`Error::get_ref`](crate::Error::get_ref) returns: the OS error,
    ///   such as `std::io::ErrorKind::ConnectionRefused`, or `TimedOut`.
    ///   rayforce-q keeps no OS error for a host that does not resolve, nor,
    ///   with a connect timeout set, for a refused connect, and there the
    ///   cause's kind is `Other`.
    /// - [`ErrorCode::Access`]: the handshake failed. rayforce-q has one code
    ///   for a rejected login and a peer that hung up during the handshake.
    /// - [`ErrorCode::Range`]: a zero timeout or keepalive budget, or one
    ///   past `i32::MAX` milliseconds.
    /// - [`ErrorCode::Domain`]: `addr` is not `HOST:PORT` with a port from
    ///   1 to 65535, or a NUL byte in the host, the user or the password.
    /// - [`ErrorCode::Other`]: a failure rayforce-q gives no code for.
    pub fn connect(_rt: &Runtime, addr: &str, opts: &ConnectOptions) -> Result<Self> {
        assert_on_runtime_thread("q::Connection::connect");
        // 0 is no timeout to q; `millis` refuses a zero timeout.
        let timeout_ms = opts.client.connect_timeout_ms()?.unwrap_or(0);
        let request_timeout_ms = opts.client.request_timeout_ms()?;
        let keepalive_ms = opts.keepalive.c_ms()?;
        let HostPort { host, port } = HostPort::parse("q::Connection::connect", addr)?;
        let read_only = opts.client.read_only();
        let credentials = opts.client.c_credentials()?;
        // Null without credentials, which q.c reads as an empty name.
        let (user, password) = credentials
            .as_ref()
            .map_or((std::ptr::null(), std::ptr::null()), |(user, password)| {
                (user.as_ptr(), password.as_ptr())
            });
        clear_errno();
        // SAFETY: `host` is NUL-terminated and `user` and `password` null or
        // NUL-terminated, all outliving the call, which only reads them; the
        // fd it answers is ours to close.
        let fd = unsafe {
            sys::q_connect_opts(
                host.as_ptr(),
                i32::from(port),
                user,
                password,
                timeout_ms,
                keepalive_ms,
            )
        };
        if fd < 0 {
            // Read first: the formatting below allocates, which may set it.
            let os = std::io::Error::last_os_error();
            return Err(connect_error(fd, os, format!("Q: connect to {addr}")));
        }
        let conn = Self {
            fd,
            addr: addr.to_owned(),
            shut: Cell::new(false),
            read_only,
            _not_send: PhantomData,
        };
        conn.set_request_timeout(request_timeout_ms)?;
        Ok(conn)
    }

    /// Set the socket's receive and send timeout, which bound each request,
    /// to `ms`, or to none. `q_connect_opts` left the connect timeout there.
    fn set_request_timeout(&self, ms: Option<c_int>) -> Result<()> {
        // `millis` answers a positive count, so `unsigned_abs` is the count.
        let timeout = ms.map(|ms| Duration::from_millis(ms.unsigned_abs().into()));
        let io = |e| Error::caused(ErrorCode::Io, "Q: could not set the request timeout", e);
        // SAFETY: `self.fd` is this connection's open socket, which it closes
        // only on drop, borrowed for the copy alone.
        let fd = unsafe { BorrowedFd::borrow_raw(self.fd) };
        // A copy shares the socket, so its options are the connection's.
        let sock = TcpStream::from(fd.try_clone_to_owned().map_err(io)?);
        sock.set_read_timeout(timeout)
            .and_then(|()| sock.set_write_timeout(timeout))
            .map_err(io)
    }

    /// Send a query string for remote evaluation; return the response decoded
    /// into a [`Value`] (atoms, vectors, tables, …).
    ///
    /// An error the server answers with, such as `'type`, surfaces as `Err`
    /// with the connection still open. A server can answer `'io`, which
    /// carries [`ErrorCode::Io`] too, so `Io` alone does
    /// not mean the connection is shut.
    ///
    /// A failed exchange fails with `Io` and shuts the connection, so every
    /// later call fails with `Io` too; connect again to carry on. That is a
    /// send or receive that fails, the server having gone away or the
    /// [`request_timeout`](ConnectOptions::request_timeout) the connection
    /// was opened with having run out, and also a
    /// reply that is not a well-formed response frame, such as an async
    /// message the server pushed or a body of 2 GiB or more. Such a frame
    /// comes from the server, so it may come back on a new connection.
    ///
    /// A reply that arrives whole but cannot be decoded, such as a q lambda,
    /// a truncated body, one that does not decompress or one with bytes
    /// left over, fails with [`ErrorCode::Domain`]. The connection stays
    /// open.
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use rayforce::{q, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     let conn = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?;
    ///     assert_eq!(i64::try_from(&conn.execute("sum 1 2 3")?)?, 6);
    ///     // The peer's own error; the connection stays open.
    ///     let err = conn.execute("1+`a").unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Type);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - The peer's error, with the code the core gives its name, and
    ///   [`ErrorCode::Domain`] for a name the core does not know.
    /// - [`ErrorCode::Io`]: a failed exchange, as above, or a connection an
    ///   earlier one shut.
    /// - [`ErrorCode::Domain`]: a reply that arrived whole but does not
    ///   decode, as above.
    pub fn execute(&self, query: &str) -> Result<Value> {
        self.send(Value::string_bytes(query.as_bytes())?)
    }

    /// Send `msg` as a sync q frame and return the peer's answer decoded, as
    /// [`Subscription::send`] does on an attached connection. It fails as
    /// [`execute`](Self::execute) does, and a value `encode` refuses fails
    /// before anything is sent.
    ///
    /// q evaluates a list whose first item is a function name or a function
    /// as a call, so a call with arguments needs no source text:
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use rayforce::text::sym;
    /// use rayforce::types::List;
    /// use rayforce::{q, Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let conn = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?;
    ///     let call = Value::<List>::try_from([Value::try_from(sym("til"))?, Value::try_from(3)?])?;
    ///     println!("{}", conn.send(&call)?);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - The error converting `msg` into a [`Value`].
    /// - [`ErrorCode::Domain`]: `encode` refused the value, such as a
    ///   lambda, which q's wire cannot carry. Nothing is sent, and the
    ///   connection stays open.
    /// - Otherwise as [`execute`](Self::execute).
    pub fn send(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<Value> {
        let msg: Value = msg.try_into().map_err(Into::into)?;
        self.exchange(&encode(&msg, MsgType::Sync)?)
    }

    /// Whether the connection is still usable: no exchange on it has failed,
    /// which shuts it. A peer gone since the last exchange shows at the next
    /// one, which fails and shuts it. Asks nothing of the network.
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let opts = q::ConnectOptions::default();
    ///     let mut conn = q::Connection::connect(rt, "localhost:5010", &opts)?;
    ///     if conn.execute("1+1").is_err() && !conn.is_alive() {
    ///         conn = q::Connection::connect(rt, "localhost:5010", &opts)?;
    ///     }
    ///     conn.execute("1+1")?;
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn is_alive(&self) -> bool {
        !self.shut.get()
    }

    /// Close the connection now rather than on drop. A failed `close(2)` is
    /// not reported: the connection is gone either way, and there is nothing
    /// to retry.
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let conn = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?;
    ///     conn.execute("x:1")?;
    ///     conn.close();
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    pub fn close(self) {
        // Consuming `self` runs `Drop`, which is where the close lives.
    }

    /// Send `req`, a whole wire message, and decode the reply.
    fn exchange(&self, req: &[u8]) -> Result<Value> {
        let mut resp: *mut u8 = std::ptr::null_mut();
        let mut resp_len: i64 = 0;
        let mut compressed: c_int = 0;
        let mut err = [0 as c_char; 256];
        // `encode` refuses a message past 4 GiB, so the length fits.
        // SAFETY: `self.fd` is this connection's open socket, which it owns
        // until `Drop`; `req` is read for its own length; the out-parameters
        // and `err`, with its length, are valid places for the call to write.
        let rc = unsafe {
            sys::q_exchange(
                self.fd,
                req.as_ptr(),
                crate::raw::to_i64(req.len()),
                &raw mut resp,
                &raw mut resp_len,
                &raw mut compressed,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc < 0 {
            // Every failure past the argument checks shuts the socket, and the
            // fd is still ours: a later call fails its send on it, and `Drop`
            // closes it.
            self.shut.set(true);
            let msg = c_reason(&err, "q_exchange failed");
            return Err(Error::msg(ErrorCode::Io, format!("Q: {msg}")));
        }
        // q.c never succeeds without a body, but q.h does not promise one, so
        // the slice below does not rest on it. `free(NULL)` does nothing.
        let len = usize::try_from(resp_len).unwrap_or(0);
        if resp.is_null() || len == 0 {
            // SAFETY: on success `resp` is null or the body `q_exchange`
            // malloc'd for us, freed once here and not read.
            unsafe { libc_free(resp.cast()) };
            return Err(Error::fixed(ErrorCode::Io, &"Q: empty reply"));
        }
        // SAFETY: `resp` is non-null and points at the `len` bytes `q_exchange`
        // malloc'd and filled, which stay live until the free below. The
        // decoded value owns none of them.
        let body = unsafe { std::slice::from_raw_parts(resp, len) };
        let res = decode_body(body, compressed);
        // SAFETY: the body `q_exchange` malloc'd for us; `body`, its last
        // reader, is gone, and nothing reads it after.
        unsafe { libc_free(resp.cast()) };
        res
    }
}

impl Connection {
    /// Hand this connection to the event loop and return a [`Subscription`].
    ///
    /// Consumes the `Connection`: from here the poll owns the fd and closing
    /// it directly is illegal, so there is no way to hold both handles at once.
    /// The `Subscription` keeps a clone of `poll`, not a borrow.
    ///
    /// From here on frames arrive only while [`Poll::run_for`] runs; the
    /// [`Subscription`] page has the whole loop.
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let conn = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?;
    ///     let sub = conn.attach(&poll)?;
    ///     assert!(sub.is_alive());
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Other`] when `poll`'s loop is closed, from step 1 of the
    /// runtime's [teardown](crate::Runtime::scope) on, or when the loop does
    /// not take the connection. Either way the connection is closed.
    pub fn attach(mut self, poll: &Poll) -> Result<Subscription> {
        debug_assert_on_runtime_thread("q::Connection::attach");
        // Before the fd is handed over: refused here, `self` still closes it.
        let poll_ptr = poll.live_ptr("q::Connection::attach")?;
        let fd = self.fd;
        let read_only = self.read_only;
        let addr = std::mem::take(&mut self.addr);
        // The poll takes the fd on success; suppress our `q_close`. The
        // fields left are plain data, which leak nothing.
        std::mem::forget(self);
        // Nothing else is owed here. A handle carries no heap bookkeeping to
        // hand back — what keeps engine objects inside their scope is that the
        // types are `!Send`, so `Runtime::scope`'s bound refuses to let one
        // leave. The `Subscription` reaches the engine only through `Poll`,
        // which checks that its loop is open before every call.
        let attached = poll.connect_with("q::Connection::attach", read_only, || {
            // SAFETY: `poll_ptr` is the runtime's live poll (`live_ptr` held
            // on this thread), and `fd` a connected, handshaken `q_connect`
            // fd that `self` owned and now hands over.
            let id = unsafe { sys::q_conn_attach(poll_ptr, fd) };
            if id < 0 {
                return Err(Error::fixed(
                    ErrorCode::Other,
                    &"Q: could not attach to the event loop",
                ));
            }
            Ok(id)
        });
        let id = match attached {
            Ok(id) => id,
            Err(e) => {
                // Refused or failed, the fd is still ours to close.
                // SAFETY: a refused or failed attach registers nothing and
                // leaves `fd` open and ours (q_server.c); it is closed once
                // and not used after.
                unsafe { sys::q_close(fd) };
                return Err(e);
            }
        };
        // Ids are slot indices and get reused: the serial is what tells this
        // connection from a later one in the slot, an attach or an accept.
        let Some(selector) = poll.registered(id) else {
            // SAFETY: `id` is the connection just attached to the live poll;
            // closing it releases the state the attach made, once.
            unsafe { sys::q_conn_close(poll_ptr, id) };
            return Err(Error::fixed(
                ErrorCode::Other,
                &"Q: attached selector did not resolve",
            ));
        };
        Ok(Subscription {
            addr,
            poll: poll.clone(),
            selector,
            waiting: Cell::new(false),
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Closing releases engine objects held for the connection, so this has
        // to run while the heap is still mapped. It does: a connection cannot
        // leave the scope that owns the heap.
        // SAFETY: `self.fd` is the socket this connection owns (`attach`
        // forgets `self` instead of dropping it); it is closed once, here.
        unsafe { sys::q_close(self.fd) };
    }
}

impl Poll {
    /// The q wire on this loop, to [`serve`](Wire::serve):
    /// `poll.q().serve(addr, &opts)`. [`Poll::ipc`] is Rayforce's own wire's
    /// twin.
    #[must_use]
    pub fn q(&self) -> Wire<'_> {
        Wire { poll: self }
    }
}

/// The q wire on a [`Poll`], which [`Poll::q`] returns.
#[derive(Debug, Clone, Copy)]
pub struct Wire<'a> {
    poll: &'a Poll,
}

/// What [`Wire::serve`] takes beyond the address. The default is no
/// password and peers that may write; set what you need by chaining:
///
/// ```no_run
/// use rayforce::{q, Runtime};
/// Runtime::scope(|rt| {
///     let opts = q::ServeOptions::default().password("secret").read_only(true);
///     let listener = rt.poll()?.q().serve("127.0.0.1:5010", &opts)?;
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// [`ipc::ServeOptions`](crate::ipc::ServeOptions) is its twin for
/// Rayforce's own wire, with the same methods where the wires share a
/// setting; it has a budget and a request log this one lacks, as nothing
/// guards a q request.
///
/// `{:?}` shows `<redacted>` for a password. The fields are private, so a
/// later option is not a breaking change, and a builder method's result is
/// `#[must_use]`.
#[derive(Clone, Default)]
pub struct ServeOptions {
    access: Access,
}

impl std::fmt::Debug for ServeOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Every field is named, so a new one does not compile until it is
        // shown or redacted here.
        let Self { access } = self;
        let mut s = f.debug_struct("ServeOptions");
        access.debug_fields(&mut s);
        s.finish()
    }
}

impl ServeOptions {
    /// Require `password` of every peer at login. A peer that sends another,
    /// or none, is refused; the user it sends is not checked.
    ///
    /// The core keeps one password per runtime, for the servers of both
    /// wires, so [`Wire::serve`] refuses a server whose password, or
    /// [`read_only`](Self::read_only) setting, is not the one the runtime
    /// already has, with [`ErrorCode::Nyi`]
    /// ([RayforceDB/rayforce#2601](https://github.com/RayforceDB/rayforce/issues/2601)).
    /// [`ipc::ServeOptions::password`](crate::ipc::ServeOptions::password)
    /// says how it is checked and wiped; it is the same here.
    ///
    /// ```
    /// use rayforce::q::ServeOptions;
    /// let opts = ServeOptions::default().password("secret");
    /// let shown = format!("{opts:?}");
    /// assert!(shown.contains("<redacted>") && !shown.contains("secret"), "{shown}");
    /// ```
    #[must_use]
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.access.set_password(password.into());
        self
    }

    /// Serve peers read-only, or not: the core's restricted mode. A
    /// read-only peer's bare string of source text is refused, and so is a
    /// builtin that writes or reaches out; reads and queries run.
    /// [`ipc::ServeOptions::read_only`](crate::ipc::ServeOptions::read_only)
    /// has the table of what it does on each wire, and which connections of
    /// the runtime it reaches: the flag is one per runtime, as the password
    /// is.
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.access.set_read_only(read_only);
        self
    }
}

/// The public function a refusal of [`Wire::serve`] names.
const SERVE: &str = "q::Wire::serve";

impl Wire<'_> {
    /// Serve the q wire on `addr`: accept peers, evaluate what they send
    /// synchronously and answer it, dispatch what they push asynchronously
    /// to the function they name. This is the `rayforce -q` listener,
    /// available to an embedding: a runtime that defines `upd` in Rayfall
    /// and serves a port is an RDB a q publisher can write into.
    ///
    /// `addr` is what [`std::net::TcpListener::bind`] takes, such as
    /// `"127.0.0.1:5010"` or `("0.0.0.0", 5010)`, and it is tried the same
    /// way: each address it resolves to in turn, until one is bound. A host
    /// name is served on the first of its addresses that binds and on no
    /// other: `"localhost:5010"` may bind `::1` alone, which serves IPv6
    /// alone, and a peer that dials `127.0.0.1` is then refused; serve
    /// `"127.0.0.1:5010"` to keep IPv4 peers. Name the interface: `0.0.0.0`
    /// serves every one, and anyone who reaches the port can run code in the
    /// runtime.
    ///
    /// Frames arrive only while the loop runs, so the caller keeps calling
    /// [`Poll::run_for`]. The listener lives as long as the loop does; see
    /// [`Listener`].
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{q, Runtime};
    /// # // Below every ephemeral range, so no port-0 bind elsewhere takes it
    /// # // between this check and `serve`.
    /// # let port = (5010..).find(|&p| std::net::TcpListener::bind(("127.0.0.1", p)).is_ok()).unwrap();
    /// Runtime::scope(|rt| {
    ///     rt.eval("(set upd (fn [p] (set last p)))")?;
    ///     let poll = rt.poll()?;
    ///     let listener = poll.q().serve(("127.0.0.1", port), &q::ServeOptions::default())?;
    ///     assert_eq!(listener.local_addr().port(), port);
    ///     // A server runs the loop for as long as it serves; three slices here.
    ///     for _ in 0..3 {
    ///         poll.run_for(Duration::from_millis(10))?; // peers are accepted and served in here
    ///     }
    ///     Ok(())
    /// })?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Nyi`]: the port is 0, which rayforce-q refuses
    ///   ([RayforceDB/rayforce-q#80](https://github.com/RayforceDB/rayforce-q/issues/80)):
    ///   pick the port yourself; or the runtime already serves, on either
    ///   wire, with another password or read-only setting, as the core
    ///   keeps one of each per runtime
    ///   ([RayforceDB/rayforce#2601](https://github.com/RayforceDB/rayforce/issues/2601));
    ///   or the last address `addr` resolves to is IPv6 with a scope, such
    ///   as `[fe80::1%1]`, which the core's listener does not take.
    /// - [`ErrorCode::Domain`]: the password is empty or holds a NUL byte.
    /// - [`ErrorCode::Range`]: the password is past 253 bytes.
    /// - [`ErrorCode::Io`]: `addr` does not resolve, or rayforce-q cannot
    ///   listen on it, such as a port already bound on the same address,
    ///   or on `0.0.0.0` against a specific one such as `127.0.0.1`, or an
    ///   address that is not this host's. rayforce-q also prints that
    ///   reason to standard error.
    /// - [`ErrorCode::Other`]: the loop is closed, from step 1 of the
    ///   runtime's [teardown](crate::Runtime::scope) on, or rayforce-q
    ///   listened but its listener did not resolve.
    ///
    /// ```
    /// use rayforce::{q, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     let err = rt.poll()?.q().serve("127.0.0.1:0", &q::ServeOptions::default()).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Nyi);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    pub fn serve(self, addr: impl ToSocketAddrs, opts: &ServeOptions) -> Result<Listener> {
        debug_assert_on_runtime_thread(SERVE);
        self.poll.check_current_for(SERVE)?;
        let listen = || self.poll.listen_on(SERVE, addr, |addr| self.listen(addr));
        let listening = self.poll.serve_with(SERVE, &opts.access, listen)?;
        Ok(Listener {
            local_addr: listening.addr(),
            poll: self.poll.clone(),
        })
    }

    /// Listen on `addr` with rayforce-q's listener and answer its selector
    /// id: the `bind` [`serve`](Self::serve) hands
    /// [`Poll::listen_on`]. Port 0 is refused with [`ErrorCode::Nyi`], as
    /// rayforce-q does not take it.
    pub(crate) fn listen(&self, addr: SocketAddr) -> Result<i64> {
        let poll = self.poll.live_ptr(SERVE)?;
        if addr.port() == 0 {
            return Err(Error::msg(
                ErrorCode::Nyi,
                format!(
                    "{SERVE}: rayforce-q does not listen on port 0 \
                     (RayforceDB/rayforce-q#80): pick the port"
                ),
            ));
        }
        let host =
            CString::new(addr.ip().to_string()).map_err(|e| Error::nul("host contains NUL", e))?;
        // SAFETY: `poll` is the runtime's live poll (`live_ptr` held on this
        // thread), which owns the listener the call registers; `host` is
        // NUL-terminated and outlives the call, which only reads it.
        let id = unsafe { sys::q_serve_at(poll, host.as_ptr(), i32::from(addr.port())) };
        if id < 0 {
            return Err(Error::msg(
                ErrorCode::Io,
                format!("{SERVE}: could not listen on {addr}"),
            ));
        }
        Ok(id)
    }
}

/// A Q listener registered on the [`Poll`] by [`Wire::serve`].
///
/// A handle, not an owner: the listening socket belongs to the poll, which
/// belongs to the runtime, and it is closed when the runtime is torn down.
/// Dropping this does not stop serving, and it has no `close` yet. That waits
/// for rayforce-q to mark its listener, so a close goes through the core's
/// public `ray_poll_listener_close`, as
/// [`ipc::Server::close`](crate::ipc::Server::close) does.
/// It keeps a clone of the [`Poll`], so it carries no
/// lifetime; once the runtime's teardown has closed the loop, the listening
/// socket is gone with it.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so: it names a listener on a loop that
/// belongs to one thread, and `!Send` is also what confines the handle to its
/// [`crate::Runtime::scope`]. It has both from the [`Poll`] it holds.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::q::Listener>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::q::Listener>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::q::Listener>();
/// ```
pub struct Listener {
    local_addr: SocketAddr,
    /// The loop the listener is registered on.
    poll: Poll,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("local_addr", &self.local_addr)
            .field("open", &self.poll.is_current())
            .finish_non_exhaustive()
    }
}

impl Listener {
    /// The address being served. The example on [`Wire::serve`] calls it.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

/// A Q connection running on the [`Poll`], able to receive pushed frames.
///
/// # Why this exists
///
/// [`Connection::execute`] is blocking request/response over a raw socket, so
/// a frame the peer pushes unsolicited would be read as the answer to the next
/// call. That makes a subscription impossible with the client alone: you send
/// `.u.sub` and then every batch that arrives corrupts the next round-trip.
///
/// Attaching the fd to the event loop moves the reads into the loop, which
/// routes each frame by message type: a RESPONSE wakes a parked [`send`], and
/// anything else is dispatched to the function the publisher named. Bind that
/// name with [`Runtime::bind_vary`](crate::Runtime::bind_vary) and pushed data
/// lands in your code.
///
/// ```no_run
/// # use std::time::Duration;
/// # use rayforce::{env, q::{self, Connection}, Poll, Runtime, Value};
/// struct OnUpd;
/// impl env::VaryFn for OnUpd {
///     fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
///         println!("batch: {} arg(s)", args.len());
///         Ok(Value::null())
///     }
/// }
///
/// Runtime::scope(|rt| {
///     let poll = rt.poll()?;
///     rt.bind_vary::<OnUpd>("upd")?;
///
///     let sub = Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?.attach(&poll)?;
///     sub.execute(".u.sub[`trade;`]")?;
///     while sub.is_alive() {
///         poll.run_for(Duration::from_millis(200))?;   // on_upd fires from in here
///     }
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// [`send`]: Subscription::send
///
/// It keeps a clone of the [`Poll`] it runs on, not a borrow, so a struct can
/// hold both, and a `thread_local!` can keep a `Subscription` with no
/// `Box::leak`. Teardown closes the loop whatever handles exist: from then on
/// every call refuses, naming itself, and dropping it closes nothing.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so, for two reasons at once: it decodes
/// frames into engine objects, which belong to the thread that owns the
/// runtime, and `!Send` is what keeps a `Subscription` inside its
/// [`crate::Runtime::scope`]. Make it `Send` and one could be returned out of
/// the closure, to be used against a torn-down loop.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::q::Subscription>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::q::Subscription>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::q::Subscription>();
/// ```
pub struct Subscription {
    /// The address of the connection it was attached from, for `Debug`.
    addr: String,
    poll: Poll,
    /// The poll selector this connection was registered under, its
    /// identity: a later connection in its slot, one this crate attached or
    /// one a listener accepted, is another selector.
    selector: Selector,
    /// A sync send on this connection is waiting for its response. A
    /// handler it dispatches cannot send sync on it: both would claim the
    /// next response.
    waiting: Cell<bool>,
}

/// The address and [`is_alive`](Subscription::is_alive), as `open`.
impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("addr", &self.addr)
            .field("open", &self.is_alive())
            .finish_non_exhaustive()
    }
}

impl Subscription {
    /// Sync round-trip on the attached connection.
    ///
    /// Unlike a bare socket exchange this *pumps* the connection while it
    /// waits, dispatching rather than swallowing any frame that arrives before
    /// the response, so a handler bound with
    /// [`Runtime::bind_vary`](crate::Runtime::bind_vary) can fire before this
    /// call returns. A subscribe whose first batch overtakes
    /// its own acknowledgement is normal, not a race.
    ///
    /// A handler that this call dispatches cannot send sync on the same
    /// subscription: while a send on this connection is waiting, both would
    /// claim the next response, so the inner send is refused with
    /// [`ErrorCode::Domain`] and the waiting one gets its answer. A handler
    /// the poll dispatches outside any send can.
    ///
    /// The send waits as long as the
    /// [`request_timeout`](ConnectOptions::request_timeout) the connection
    /// was opened with, and forever without one. A send that times out closes the
    /// connection.
    ///
    /// ```no_run
    /// // Needs a q process listening on port 5010.
    /// use rayforce::text::sym;
    /// use rayforce::types::List;
    /// use rayforce::{q, Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let sub = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?
    ///         .attach(&poll)?;
    ///     let call = Value::<List>::try_from([Value::try_from(sym("til"))?, Value::try_from(3)?])?;
    ///     println!("{}", sub.send(&call)?);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - The error converting `msg` into a [`Value`].
    /// - The peer's error, with the code the core gives its name, and
    ///   [`ErrorCode::Domain`] for a name the core does not know. The
    ///   connection stays open.
    /// - [`ErrorCode::Domain`]: a value the encoder refuses, such as a
    ///   lambda. Nothing is sent, and the connection stays open.
    ///   [`Connection::send`] and [`encode`] give the same.
    /// - [`ErrorCode::Domain`]: a send on this connection is waiting, as
    ///   above. Nothing is sent, and the connection stays open.
    /// - [`ErrorCode::Io`]: the connection is gone, its peer having hung up
    ///   or this send having timed out; the code the core gives a send on a
    ///   closed connection.
    /// - [`ErrorCode::Other`]: the event loop is closed, from step 1 of the
    ///   runtime's [teardown](crate::Runtime::scope) on, and the error names
    ///   this function; or the bridge failed the send without an answer.
    pub fn send(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<Value> {
        self.send_as(&msg.try_into().map_err(Into::into)?, "Subscription::send")
    }

    /// Send `expr` as a char vector for the peer to evaluate, and return its
    /// answer.
    ///
    /// The peer evaluates the string itself, q on a q process and Rayfall on
    /// a `rayforce -q` server, which is also how you tell the two apart.
    ///
    /// ```no_run
    /// // Needs a q tickerplant listening on port 5010.
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let sub = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?
    ///         .attach(&poll)?;
    ///     sub.execute(".u.sub[`trade;`]")?;
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send), naming this function when the event loop is
    /// closed.
    pub fn execute(&self, expr: &str) -> Result<Value> {
        self.send_as(
            &Value::string_bytes(expr.as_bytes())?,
            "Subscription::execute",
        )
    }

    /// [`send`](Self::send), a closed loop's refusal naming `api`, the public
    /// function the caller called.
    fn send_as<K: Kind>(&self, msg: &Value<K>, api: &str) -> Result<Value> {
        let poll = self.live_poll(api)?;
        if self.waiting.get() {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!("{api}: a send on this connection is waiting for its response"),
            ));
        }
        let _waiting = Waiting::set(&self.waiting);
        // SAFETY: `poll` is the runtime's live poll and `self.selector` still
        // this subscription's connection (`live_poll`); `msg` is live on this
        // thread (a `Value`'s invariant), and the send borrows it. The answer
        // is owned.
        let res = unsafe { sys::q_conn_send(poll, self.selector.id(), msg.as_ptr()) };
        if res.is_null() {
            return Err(Error::fixed(
                ErrorCode::Other,
                &"Q: send on the attached connection failed",
            ));
        }
        // An error is either the peer's answer, with the connection intact, or
        // the core's own, some of which close it: a timed-out send gives the
        // code string "timeout", which reads as `domain`. Only the connection
        // tells them apart, as a peer can answer with any error.
        // SAFETY: the send's answer, owned and not yet used: what `check` takes.
        let ok = unsafe { check(res) }.map_err(|e| {
            if self.is_alive() {
                e
            } else {
                e.with_code(ErrorCode::Io)
            }
        })?;
        // SAFETY: `check` hands back an owned answer only when it is not an
        // error, and `res` is not null here: what `from_owned` takes.
        Ok(unsafe { Value::from_owned(ok) })
    }

    /// The poll, unless its event loop is closed (an `Other` refusal naming
    /// `api`) or the connection is gone (`io`). `ipc::Connection::live_handle`
    /// in ipc/mod.rs keeps the same order, and says why a closed loop refuses
    /// a send; change both together.
    ///
    /// The loop is asked first: off a closed loop `is_alive` reads false too,
    /// as `Poll::holds` asks the loop itself, so a closed loop would read as a
    /// gone connection.
    fn live_poll(&self, api: &str) -> Result<*mut sys::ray_poll_t> {
        let poll = self.poll.live_ptr(api)?;
        if !self.is_alive() {
            return Err(Error::fixed(ErrorCode::Io, &"Q: subscription is closed"));
        }
        Ok(poll)
    }

    /// Is the connection still up?
    ///
    /// A peer disconnect is not an error and does not interrupt
    /// [`Poll::run_for`]: the rx machine simply deregisters the selector, and
    /// this turns false. Poll it between slices: that is the only notice you
    /// get, and without it a process behind a VPN whose tunnel was reaped sits
    /// there looking healthy while receiving nothing. A peer that vanishes
    /// without closing is noticed only by the connection's [`Keepalive`].
    ///
    /// False too once the event loop is closed, from step 1 of the runtime's
    /// [teardown](crate::Runtime::scope) on.
    ///
    /// ```no_run
    /// // Needs a q tickerplant listening on port 5010.
    /// use std::time::Duration;
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let sub = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?
    ///         .attach(&poll)?;
    ///     sub.execute(".u.sub[`trade;`]")?;
    ///     while sub.is_alive() {
    ///         poll.run_for(Duration::from_millis(200))?;
    ///     }
    ///     println!("the tickerplant went away");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.poll.holds(self.selector)
    }

    /// Close the connection now rather than on drop.
    ///
    /// Once the event loop is closed, the loop has closed the connection
    /// already, and this closes nothing.
    ///
    /// ```no_run
    /// // Needs a q tickerplant listening on port 5010.
    /// use rayforce::{q, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let sub = q::Connection::connect(rt, "localhost:5010", &q::ConnectOptions::default())?
    ///         .attach(&poll)?;
    ///     sub.execute(".u.sub[`trade;`]")?;
    ///     sub.close();
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    pub fn close(self) {
        // Consuming `self` runs `Drop`, which is where the close lives.
    }
}

/// Marks a [`Subscription`]'s sync send as waiting until it returns, or
/// unwinds.
struct Waiting<'a>(&'a Cell<bool>);

impl<'a> Waiting<'a> {
    fn set(flag: &'a Cell<bool>) -> Self {
        flag.set(true);
        Waiting(flag)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // `live_poll` checks the selector's identity, not just its slot, so
        // this cannot deregister a connection that inherited our id after the
        // peer went away — nor touch a poll whose runtime is already gone.
        if let Ok(poll) = self.live_poll("Subscription::drop") {
            // SAFETY: `poll` is the runtime's live poll and `self.selector`
            // still this subscription's connection (`live_poll` checked its
            // identity); dropped once, so closed once.
            unsafe { sys::q_conn_close(poll, self.selector.id()) };
        }
    }
}

/// The kind of a q wire message, byte 1 of its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgType {
    /// A push: the peer evaluates or dispatches it and answers nothing.
    Async,
    /// A request: the peer answers it with a `Response`.
    Sync,
    /// The answer to a `Sync` request.
    Response,
}

impl MsgType {
    /// The header byte q gives this kind.
    fn header_byte(self) -> u8 {
        match self {
            Self::Async => 0,
            Self::Sync => 1,
            Self::Response => 2,
        }
    }
}

/// Encode `msg` as a complete q wire message of the kind `kind` names: the
/// 8-byte header followed by the serialized body, ready to hand to any
/// transport.
///
/// The mirror of [`decode_response`], and the half a *publisher* needs: build a
/// value, encode it, write the bytes on a socket you own. A push is
/// [`MsgType::Async`]:
///
/// ```
/// use rayforce::{q, Runtime, Value};
/// Runtime::scope(|_rt| {
///     let frame = q::encode(&Value::try_from(42)?, q::MsgType::Async)?;
///     // Little-endian, async, uncompressed; then the whole length.
///     assert_eq!(frame[..4], [1, 0, 0, 0]);
///     assert_eq!(u32::from_le_bytes(frame[4..8].try_into().unwrap()) as usize, frame.len());
///     // A long atom: q's type -7, then its 8 bytes.
///     assert_eq!(frame[8], (-7i8) as u8);
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// The body is never compressed. It takes no runtime token: the handle it
/// encodes already lives on the runtime's thread, whose symbol table the
/// encoder reads.
///
/// # Errors
///
/// [`ErrorCode::Domain`] for a value q's wire cannot carry, such as a
/// lambda, or a message past 4 GiB, as [`Subscription::send`] refuses it.
///
/// # Dictionaries
///
/// The encoder has no native dictionary branch: it expects a dict as a
/// 2-element list carrying the dict attribute, and that marker does not survive
/// the wire. A peer expecting a true q dict (type 99) will not see one. Encode
/// the keys and values separately and splice the `0x63` marker between their
/// bodies if you need to emit that shape.
pub fn encode<K: Kind>(msg: &Value<K>, kind: MsgType) -> Result<Vec<u8>> {
    let mut buf: *mut u8 = std::ptr::null_mut();
    let mut len: i64 = 0;
    let mut err = [0 as std::os::raw::c_char; 256];
    // SAFETY: `msg` is live on the runtime's thread (a `Value`'s invariant), so
    // the symbol table the encoder reads is this thread's; the out-parameters
    // and `err`, with its length, are valid places for the call to write.
    let rc = unsafe {
        sys::q_encode(
            msg.as_ptr(),
            &raw mut buf,
            &raw mut len,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if rc < 0 || buf.is_null() {
        let reason = c_reason(&err, "q_encode failed");
        return Err(Error::msg(ErrorCode::Domain, format!("Q: {reason}")));
    }
    // The buffer is malloc'd by C; copy it out and hand it straight back.
    // SAFETY: on success `buf` is the request `q_encode` malloc'd and filled,
    // `len` bytes of it (at most 4 GiB, q.c refuses more), live until the free.
    let mut out = unsafe { std::slice::from_raw_parts(buf, crate::raw::to_usize(len)) }.to_vec();
    // SAFETY: `buf` came from C's malloc; `out` is a copy, and nothing reads
    // `buf` after.
    unsafe { libc_free(buf.cast()) };
    // `q_encode` stamps every message SYNC; byte 1 is the kind, after the
    // endianness byte of a header q.c always writes whole.
    if let Some(byte) = out.get_mut(1) {
        *byte = kind.header_byte();
    }
    Ok(out)
}

/// `free(3)`, for the buffers rayforce-q allocates with `malloc`: the request
/// `q_encode` builds and the response body `q_exchange` reads. They must go
/// back to the same allocator rather than through Rust's.
///
/// # Safety
/// `p` must be null or a block C's `malloc` returned and nothing freed yet,
/// and it must not be used after.
unsafe fn libc_free(p: *mut std::ffi::c_void) {
    extern "C" {
        fn free(p: *mut std::ffi::c_void);
    }
    // SAFETY: `p` is null or a live `malloc` block, by this function's contract.
    unsafe { free(p) };
}

/// Decode a complete Q response message (8-byte wire header and body) that
/// an **external transport** received, such as a worker thread that owns a
/// plain `std::net::TcpStream` with read timeouts, into a [`Value`].
///
/// This is the engine-thread half of a split client: socket I/O is plain
/// bytes and thread-safe anywhere, while this call allocates engine objects
/// and runs on the thread that owns the [`crate::Runtime`]. It takes the
/// [runtime token](crate::Runtime#the-runtime-token) for that, so decoding on
/// the thread that read the socket does not compile:
///
/// ```compile_fail
/// # use rayforce::{q, Runtime};
/// # fn frame() -> Vec<u8> { unimplemented!() }
/// Runtime::scope(|rt| {
///     std::thread::scope(|s| {
///         s.spawn(|| q::decode_response(rt, &frame()).map(drop));
///     });
///     Ok(())
/// })
/// # .unwrap();
/// ```
/// Control, read there and decode on the scope's own thread. The thread
/// hands back a response [`encode`] built, standing in for bytes it read
/// from a socket:
/// ```
/// use rayforce::{q, Runtime, Value};
/// Runtime::scope(|rt| {
///     let read = q::encode(&Value::try_from(42)?, q::MsgType::Response)?;
///     let msg = std::thread::scope(|s| s.spawn(move || read).join().unwrap());
///     assert_eq!(i64::try_from(&q::decode_response(rt, &msg)?)?, 42);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// To keep only some columns of a wide table, use [`decode_response_cols`].
///
/// # Errors
///
/// - The q server's error, when the message carries one, with the code the
///   core gives its name: `'type` is [`ErrorCode::Type`], and a name the
///   core does not know is [`ErrorCode::Domain`].
/// - [`ErrorCode::Domain`]: the message is not a whole little-endian
///   response (shorter than its 8-byte header, a message type other than
///   [`MsgType::Response`], a length that does not match the header's, or
///   an empty body), or a body the decoder cannot read, such as a q lambda,
///   a truncated body, one that does not decompress or one with bytes left
///   over.
pub fn decode_response(_rt: &Runtime, msg: &[u8]) -> Result<Value> {
    assert_on_runtime_thread("q::decode_response");
    let (body, compressed) = response_body(msg)?;
    decode_body(body, compressed)
}

/// [`decode_response`], keeping only the named columns of a table.
///
/// A table comes back with the columns `cols` names, in the order named, as
/// q's `` cols#t `` does. The others are skipped by their serialized length:
/// no string is built for a cell of a string column and no symbol of a symbol
/// column is interned, so a caller that lands a few columns of a wide table no
/// longer pays for all of them. Skipping reads only lengths, so a skipped
/// column is never checked beyond its length.
///
/// The response here is one [`encode`] builds, standing in for bytes your
/// own transport read:
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::{Sym, Table, Vector, F64, I64};
/// use rayforce::{q, ErrorCode, Runtime, Value};
/// Runtime::scope(|rt| {
///     let wide = Value::table(
///         ["seq", "sym", "px"],
///         [
///             Value::<Vector<I64>>::try_from([1i64, 2])?.into_any(),
///             Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?.into_any(),
///             Value::<Vector<F64>>::try_from([1.5, 2.5])?.into_any(),
///         ],
///     )?;
///     let msg = q::encode(&wide, q::MsgType::Response)?;
///
///     let t: Value<Table> = q::decode_response_cols(rt, &msg, &["px", "seq"])?.try_into()?;
///     assert_eq!(t.column_names()?, ["px", "seq"]);
///
///     let err = q::decode_response_cols(rt, &msg, &["nope"]).unwrap_err();
///     assert!(err.to_string().contains("`nope`"), "{err}");
///     assert_eq!(err.code(), ErrorCode::Domain);
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// - A name the table lacks is an `Err` naming it, and so is a name given
///   twice or one holding a NUL. Every name is checked before any column is
///   decoded.
/// - A keyed table comes back as [`decode_response`] returns one, a
///   [`KeyedTable`] of its key table and value table. The key table is
///   whole, and `cols` picks among the value columns; naming a key column is
///   allowed and changes nothing.
/// - A message that is not a table, and an empty `cols`, decode as
///   [`decode_response`] decodes them. That includes a server error, which is
///   an `Err` either way.
/// - A compressed message is still decompressed whole: q's compression does
///   not let a reader skip, so the saving starts after it.
/// - A text column, q's general list of char vectors, comes back as a string
///   vector (`RAY_STR`), as [`decode_response`] returns it. rayforce-q
///   leaves it a list of string atoms here, and this converts it. One shape
///   rayforce-q cannot project: a text column whose every cell is one
///   character, which q sends as a single char vector, is an `Err`
///   (`` domain: table add_col: column must be list/vector-like ``), though
///   [`decode_response`] decodes it
///   ([RayforceDB/rayforce-q#98](https://github.com/RayforceDB/rayforce-q/issues/98)).
///
/// Needs `rayforce-q` 2.5.0 or later. Like [`decode_response`], it takes the
/// runtime token.
///
/// # Errors
///
/// - As [`decode_response`].
/// - [`ErrorCode::Domain`]: a name holding a NUL, one the table lacks, or
///   one given twice.
/// - [`ErrorCode::Range`]: more names than a C `int` counts.
/// - [`ErrorCode::Domain`]: a one-character text column, as above
///   ([RayforceDB/rayforce-q#98](https://github.com/RayforceDB/rayforce-q/issues/98)).
pub fn decode_response_cols<S: AsRef<str>>(_rt: &Runtime, msg: &[u8], cols: &[S]) -> Result<Value> {
    assert_on_runtime_thread("q::decode_response_cols");
    let (body, compressed) = response_body(msg)?;
    let names = cols
        .iter()
        .map(|c| {
            let c = c.as_ref();
            CString::new(c).map_err(|e| Error::nul(format!("Q: column name {c:?} contains NUL"), e))
        })
        .collect::<Result<Vec<_>>>()?;
    let ptrs: Vec<*const c_char> = names.iter().map(|c| c.as_ptr()).collect();
    let ncols = c_int::try_from(ptrs.len())
        .map_err(|_| Error::fixed(ErrorCode::Range, &"Q: too many column names"))?;
    let mut err = [0 as c_char; 256];
    // SAFETY: `names` owns the strings `ptrs` points into and outlives the
    // call, which only reads them, as it reads `body` (q.c writes neither;
    // a compressed body is inflated into a buffer of its own); `err`, with its
    // length, is a valid place to write. On the runtime's thread (asserted
    // above), whose symbol table the decoder interns into.
    let res = unsafe {
        sys::q_decode_cols(
            body.as_ptr().cast_mut(),
            crate::raw::to_i64(body.len()),
            compressed,
            ptrs.as_ptr(),
            ncols,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    // SAFETY: `res` is null or the decoder's owned answer, and `err` its buffer.
    let v = unsafe { decoded(res, &err, "q_decode_cols failed") }?;
    projected_str_columns(v)
}

/// The kind of a kdb+ keyed table from a q peer: `Value<q::KeyedTable>`, with
/// its methods on [`Value<q::KeyedTable>`](Value#impl-Value%3CKeyedTable%3E).
///
/// The core has no keyed table. The q bridge decodes one as a two-item list,
/// its key table and its value table, carrying an attribute of the bridge's
/// own; that list narrows here, and `Value<List>` refuses it. A list of two
/// tables built here carries no such attribute, so it is a plain list, never
/// a keyed table: only a q peer, or bytes in q's form, make one.
///
/// q writes a keyed table as a dict, `0x63`, of its key table and its value
/// table. Here that body is spliced from two tables [`encode`] serializes,
/// standing in for a response a q peer sent:
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::{Sym, Table, Vector, I64};
/// use rayforce::{q, Runtime, Value};
/// Runtime::scope(|rt| {
///     let keys = Value::table(["k"], [Value::<Vector<Sym>>::try_from([sym("x"), sym("y")])?.into_any()])?;
///     let vals = Value::table(["a"], [Value::<Vector<I64>>::try_from([1i64, 2])?.into_any()])?;
///     let body = |t: &Value<Table>| q::encode(t, q::MsgType::Response).map(|m| m[8..].to_vec());
///     let mut msg = vec![1, 2, 0, 0, 0, 0, 0, 0, 0x63];
///     msg.extend(body(&keys)?);
///     msg.extend(body(&vals)?);
///     let len = u32::try_from(msg.len()).unwrap();
///     msg[4..8].copy_from_slice(&len.to_le_bytes());
///
///     let v = q::decode_response(rt, &msg)?;
///     let keyed = v.downcast_ref::<q::KeyedTable>().expect("a keyed table");
///     assert_eq!(keyed.keys().column_names()?, ["k"]);
///     assert_eq!(keyed.values().column_names()?, ["a"]);
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
#[derive(Debug)]
pub struct KeyedTable(());

/// rayforce-q's keyed-table attribute bit (`RAY_ATTR_DICT` in its q.c), which
/// the core's header does not export. The keyed-table tests in tests/it/q/
/// fail if it drifts.
const ATTR_KEYED: u8 = 0x02;

/// True when `v` is a keyed table as the q bridge's own test
/// (`q_is_keyed_table`) has it: a list carrying the bridge's attribute, of
/// two items, both tables. The attribute alone is not enough.
pub(crate) fn is_keyed_table(v: &Value) -> bool {
    if v.ty() != crate::types::Type::List || v.count() != 2 {
        return false;
    }
    // SAFETY: `v` is live on the runtime's thread (a `Value`'s invariant).
    if unsafe { crate::raw::attrs(v.as_ptr()) } & ATTR_KEYED == 0 {
        return false;
    }
    (0..2).all(|i| {
        // SAFETY: `v` is a live list of two items and `i` below that; the
        // answer is borrowed from `v`, or NULL.
        let item = unsafe { sys::ray_list_get(v.as_ptr(), i) };
        // SAFETY: a non-null item is live while `v` holds it.
        !item.is_null()
            && unsafe { crate::raw::type_code(item) } == crate::raw::type_id(sys::RAY_TABLE)
    })
}

impl crate::types::kinds::sealed::Sealed for KeyedTable {
    const NAME: &'static str = "keyed table";
    fn write_handle(f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Value<q::KeyedTable>")
    }
    fn holds(v: &Value) -> bool {
        is_keyed_table(v)
    }
}
impl Kind for KeyedTable {}
impl crate::types::Typed for KeyedTable {}

impl Value<KeyedTable> {
    /// The key table, a new reference to it: its columns are the key
    /// columns, one row per key. The example on [`KeyedTable`] calls it.
    #[must_use]
    pub fn keys(&self) -> Value<Table> {
        self.side(0)
    }

    /// The value table, a new reference to it: the other columns, row for
    /// row with [`keys`](Self::keys). The example on [`KeyedTable`] calls
    /// it.
    #[must_use]
    pub fn values(&self) -> Value<Table> {
        self.side(1)
    }

    /// Item `i` of the pair, a table.
    fn side(&self, i: i64) -> Value<Table> {
        // SAFETY: `self` is a live keyed table, a list of two items, and `i`
        // is 0 or 1; the answer is borrowed from it, not NULL.
        let item = unsafe { sys::ray_list_get(self.as_ptr(), i) };
        // SAFETY: an item `self` holds, live while it does; the `Value` takes a
        // reference of its own, on the runtime's thread (`self` is a `Value`).
        let item: Value = unsafe { Value::from_borrowed(item) };
        // SAFETY: both items of a keyed table are tables (`is_keyed_table`).
        unsafe { item.into_kind() }
    }
}

/// Give the table [`decode_response_cols`] returns the string columns
/// [`decode_response`] would.
///
/// q has no string vector: a text column travels as a general list of char
/// vectors. Since rayforce-q 2.7.0 (its #44), `q_decode` turns such a column
/// into a `RAY_STR` vector when it builds a table, but `q_decode_cols` builds
/// the projected table without that step, so a kept text column comes back as
/// a `RAY_LIST` of string atoms (RayforceDB/rayforce-q#98). This applies the
/// same rule as `q_decode`: a non-empty list whose every element is a string
/// atom becomes a string vector of those bytes. The projected table is a
/// keyed table's value side, the second of the two tables it decodes to, or
/// the whole message. A table that holds no such column comes back
/// untouched; one that went through `q_decode` holds none, so this is a no-op
/// once rayforce-q converts the projected columns itself.
fn projected_str_columns(v: Value) -> Result<Value> {
    if let Some(t) = v.downcast_ref::<Table>() {
        return Ok(str_columns(t.as_any())?.unwrap_or(v));
    }
    if let Some(keyed) = v.downcast_ref::<KeyedTable>() {
        if let Some(val) = str_columns(keyed.values().as_any())? {
            return keyed_pair(keyed.keys().into_any(), val);
        }
    }
    Ok(v)
}

/// A keyed table of `key` and `val`, as the q bridge builds one
/// (`q_make_dict`): a two-item list carrying its attribute.
fn keyed_pair(key: Value, val: Value) -> Result<Value> {
    let pair = Value::list(&[key, val])?.into_any();
    // SAFETY: `pair` is a live list on the runtime's thread.
    let attrs = unsafe { crate::raw::attrs(pair.as_ptr()) };
    // SAFETY: `pair` is a live list just made, whose only reference this
    // holds, so no other handle sees its attribute byte change.
    unsafe { crate::raw::set_attrs(pair.as_ptr(), attrs | ATTR_KEYED) };
    Ok(pair)
}

/// The table `tbl` with each column [`str_vector`] converts replaced by its
/// conversion, or `None` when no column converts. The other columns are shared
/// with `tbl`, not copied.
fn str_columns(tbl: &Value) -> Result<Option<Value>> {
    let t = tbl.as_ptr();
    // SAFETY: `tbl` is live on the runtime's thread (a `Value`'s invariant);
    // the call borrows it.
    let ncols = unsafe { sys::ray_table_ncols(t) };
    let mut cols = Vec::with_capacity(crate::raw::to_usize(ncols));
    let mut converted = false;
    for i in 0..ncols {
        // SAFETY: `tbl` is live and `i` below its column count; the answer is
        // borrowed from `tbl`, or NULL.
        let col = unsafe { sys::ray_table_get_col_idx(t, i) };
        // As `Value::column_at`: a column that does not resolve leaves the
        // table as it was decoded.
        // SAFETY: a non-null `col` is a column `tbl` holds, live while it does.
        if col.is_null() || unsafe { crate::raw::is_err(col) } {
            return Ok(None);
        }
        // SAFETY: `col` is not null and not an error, so a column `tbl` holds,
        // live while it does; the retain gives the `Value` a reference of its
        // own, on the runtime's thread (`tbl` is a `Value`).
        let col = unsafe { Value::from_borrowed(col) };
        match str_vector(&col)? {
            Some(s) => {
                converted = true;
                cols.push(s);
            }
            None => cols.push(col),
        }
    }
    if !converted {
        return Ok(None);
    }
    // SAFETY: on the runtime's thread (`tbl` is a `Value` there); answers an
    // owned table or an owned error.
    let out = unsafe { sys::ray_table_new(ncols) };
    // SAFETY: `ray_table_new`'s answer, owned and not yet used: what `check`
    // takes.
    let mut out = unsafe { check(out) }?;
    for (i, col) in cols.iter().enumerate() {
        // SAFETY: `tbl` is live and `i` below its column count.
        let name = unsafe { sys::ray_table_col_name(t, crate::raw::to_i64(i)) };
        // ray_table_add_col retains `col`, and on error releases `out`.
        // SAFETY: `out` is the owned table, whose reference the call takes on
        // every path; `col` is live (`cols` holds it) and borrowed.
        let added = unsafe { sys::ray_table_add_col(out, name, col.as_ptr()) };
        // SAFETY: `ray_table_add_col`'s answer, owned and not yet used (the
        // old `out` it consumed is not read again): what `check` takes.
        out = unsafe { check(added) }?;
    }
    // SAFETY: `out` is owned and not an error (`check` passed it).
    Ok(Some(unsafe { Value::from_owned(out) }))
}

/// `col` as a `RAY_STR` vector when it is a non-empty list of string atoms,
/// else `None`.
fn str_vector(col: &Value) -> Result<Option<Value>> {
    let Some(col) = col.downcast_ref::<List>() else {
        return Ok(None);
    };
    if col.is_empty() {
        return Ok(None);
    }
    let n = col.len();
    let mut items = Vec::with_capacity(n);
    for i in 0..n {
        // SAFETY: `col` is a live list (a `Value`'s invariant, and `is_list`
        // above) and `i` below its length; the answer is borrowed from `col`.
        let item = unsafe { sys::ray_list_get(col.as_ptr(), crate::raw::to_i64(i)) };
        if item.is_null() {
            return Ok(None);
        }
        // SAFETY: a non-null `item` is an element `col` holds, live while it does.
        if unsafe { crate::raw::type_code(item) } != -(crate::raw::type_id(sys::RAY_STR)) {
            return Ok(None);
        }
        items.push(item);
    }
    // SAFETY: on the runtime's thread (`col` is a `Value` there); answers an
    // owned vector or an owned error.
    let out = unsafe { sys::ray_vec_new(crate::raw::type_id(sys::RAY_STR), crate::raw::to_i64(n)) };
    // SAFETY: `ray_vec_new`'s answer, owned and not yet used, on this thread:
    // what `owned` takes.
    let mut out = unsafe { owned(out) }?;
    for item in items {
        // `col` holds `item` alive.
        // SAFETY: `item` is a live string atom; the bytes are borrowed from it.
        let ptr = unsafe { sys::ray_str_ptr(item) };
        // SAFETY: `item` is still a live string atom; the length is read from it.
        let len = unsafe { sys::ray_str_len(item) };
        // SAFETY: `out` is a live string vector this function holds the only
        // reference to; the call copies the `len` bytes at `ptr`, which `item`
        // keeps alive.
        let r = unsafe { sys::ray_str_vec_append(out.as_ptr(), ptr, len) };
        // SAFETY: `r` is what that growing write answered for `out`.
        unsafe { out.install_mutation(r, "str_vector") }?;
    }
    Ok(Some(out))
}

/// Check the 8-byte wire header of a complete Q response message and return
/// its body and whether that body is compressed, as the decoders take them.
fn response_body(msg: &[u8]) -> Result<(&[u8], c_int)> {
    // q_header_t (q.c): endianness, msgtype, compressed, reserved, u32 size.
    // `size` counts the whole message, header included. Little-endian wire only.
    const HEADER_LEN: usize = 8;
    if msg.len() < HEADER_LEN {
        return Err(Error::fixed(
            ErrorCode::Domain,
            &"Q: message shorter than wire header",
        ));
    }
    if msg[0] != 1 {
        return Err(Error::fixed(
            ErrorCode::Domain,
            &"Q: only little-endian response messages are supported",
        ));
    }
    if msg[1] != 2 {
        return Err(Error::msg(
            ErrorCode::Domain,
            format!("Q: expected response message type 2, got {}", msg[1]),
        ));
    }
    let size = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]) as usize;
    if size != msg.len() {
        return Err(Error::fixed(
            ErrorCode::Domain,
            &"Q: message length does not match wire header",
        ));
    }
    let compressed = c_int::from(msg[2] != 0);
    let body = &msg[HEADER_LEN..];
    if body.is_empty() {
        return Err(Error::fixed(ErrorCode::Domain, &"Q: empty response body"));
    }
    Ok((body, compressed))
}

/// Decode a response body with `q_decode`, `compressed` as its wire header
/// says.
fn decode_body(body: &[u8], compressed: c_int) -> Result<Value> {
    let mut err = [0 as c_char; 256];
    // SAFETY: the decoder reads `body` for its own length and never writes it
    // (q.c; a compressed body is inflated into a buffer of its own); `err`,
    // with its length, is a valid place to write. Every caller is on the
    // runtime's thread, whose symbol table the decoder interns into.
    let res = unsafe {
        sys::q_decode(
            body.as_ptr().cast_mut(),
            crate::raw::to_i64(body.len()),
            compressed,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    // SAFETY: `res` is null or the decoder's owned answer, and `err` its buffer.
    unsafe { decoded(res, &err, "q_decode failed") }
}

/// Turn what a decoder returned into a [`Value`]. Null is a decode failure
/// whose reason the decoder wrote to `err` (`fallback` when it wrote none); a
/// `RAY_ERROR`, such as a q server error, becomes `Err`.
///
/// # Safety
/// `res` must be null or an owned pointer the decoder just returned, and `err`
/// the buffer it was given.
unsafe fn decoded(res: *mut sys::ray_t, err: &[c_char], fallback: &str) -> Result<Value> {
    if res.is_null() {
        let msg = c_reason(err, fallback);
        return Err(Error::msg(ErrorCode::Domain, format!("Q: {msg}")));
    }
    // SAFETY: `res` is the decoder's answer, owned and not yet used, on this
    // thread: what `owned` takes.
    unsafe { owned(res) }
}

/// The reason a rayforce-q call wrote to its `err` buffer, or `fallback` when
/// it wrote none.
fn c_reason<'a>(err: &'a [c_char], fallback: &'a str) -> Cow<'a, str> {
    // SAFETY: `c_char` is `i8` or `u8` by target, and both have `u8`'s layout.
    let bytes = unsafe { std::slice::from_raw_parts(err.as_ptr().cast::<u8>(), err.len()) };
    match CStr::from_bytes_until_nul(bytes) {
        Ok(reason) if !reason.is_empty() => reason.to_string_lossy(),
        _ => fallback.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::wire::{q_client_login, q_login};
    use crate::test_support::{
        free_port, one_client_peer, pump_until, with_client, SERVE_UNIT_PORTS,
    };
    use std::io::{ErrorKind, Read};
    use std::thread;

    /// A client the runtime's own q listener accepts takes the slot a dead
    /// subscription's connection freed, and in about half the rounds the
    /// address of its rx state too, which `malloc` hands back. The stale
    /// subscription is not alive, and dropping it leaves the accepted client
    /// open.
    #[test]
    fn a_stale_subscription_does_not_close_a_client_the_listener_accepted() {
        Runtime::scope(|rt| {
            let poll = rt.poll()?;
            let port = free_port(SERVE_UNIT_PORTS);
            let _listener = poll.q().serve(("127.0.0.1", port), &ServeOptions::default())?;
            // Kept open, as clients of a serving runtime are.
            let mut clients = Vec::new();
            for round in 0..20 {
                // Logs the subscription in, then hangs up.
                let publisher =
                    one_client_peer(q_login, |_| thread::sleep(Duration::from_millis(50)));
                let stale = Connection::connect(
                    rt,
                    &format!("127.0.0.1:{publisher}"),
                    &ConnectOptions::default(),
                )?
                .attach(&poll)?;
                assert!(
                    pump_until(&poll, || (!stale.is_alive()).then_some(())).is_some(),
                    "round {round}: the publisher never went"
                );

                let accepted = with_client(&poll, move || q_client_login(port, None))
                    .expect("the listener logs the client in");
                let taker = poll.registered(stale.selector.id());
                assert!(
                    taker.is_some_and(|taker| taker != stale.selector),
                    "round {round}: the accepted client is not in the stale slot"
                );
                assert!(
                    !stale.is_alive(),
                    "round {round}: the stale subscription reads the accepted client as its own"
                );
                drop(stale);
                poll.run_for(Duration::from_millis(20))?;
                accepted.set_nonblocking(true).unwrap();
                let read = (&accepted).read(&mut [0u8; 1]);
                assert!(
                    matches!(&read, Err(e) if e.kind() == ErrorKind::WouldBlock),
                    "round {round}: dropping the stale subscription closed the accepted client: {read:?}"
                );
                clients.push(accepted);
            }
            Ok(())
        })
        .unwrap();
    }
}
