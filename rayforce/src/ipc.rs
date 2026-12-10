//! Rayforce's own IPC: the wire `rayforce -p` serves and `.ipc.open` speaks.
//! The q protocol is in [`crate::q`].
//!
//! [`Connection`] is the client. It wraps the core's blocking client API
//! (`ray_ipc_connect` / `ray_ipc_send_timeout` / `ray_ipc_send_async` /
//! `ray_ipc_close`); its handles are process-local, and it is `!Send`/`!Sync`
//! like the rest of the crate. [`Poll::serve_ipc`] serves the wire from a
//! runtime, every request guarded, through a [`ServerBuilder`] and the
//! [`Server`] it starts.

pub use crate::serve::{By, Ended, RequestEnd, Server, ServerBuilder};

use crate::connect::ConnectOptions;
use crate::error::{check, materialize, Error, ErrorCode, Result};
use crate::kinds::Kind;
use crate::poll::Poll;
use crate::q::Keepalive;
use crate::runtime::{assert_on_runtime_thread, Runtime};
use crate::value::Value;
use rayforce_sys as sys;
use std::cell::Cell;
use std::ffi::CString;
use std::mem::MaybeUninit;
use std::ptr;
use std::time::Duration;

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
    let mut info = MaybeUninit::<sys::ray_ipc_tx_info_t>::uninit();
    // SAFETY: `info` is a valid place for the core to write; an unknown
    // `handle` is answered `RAY_ERR_IO`, not dereferenced.
    let rc = unsafe { sys::ray_ipc_tx_info(handle, info.as_mut_ptr()) };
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
        return Err(Error::msg(
            ErrorCode::Other,
            "ipc::Connection: a send timeout must be greater than zero",
        ));
    }
    let ms = timeout.as_nanos().div_ceil(1_000_000);
    Ok(i64::try_from(ms).map_or(MAX_TIMEOUT_MS, |ms| ms.min(MAX_TIMEOUT_MS)))
}

/// The error for a failed `ray_ipc_connect`, which answered `code`; `os` is
/// `errno` as the call left it, the cause of a socket error.
fn connect_error(code: i64, os: std::io::Error, context: String) -> Error {
    let (kind, reason) = match i32::try_from(code) {
        Ok(sys::RAY_IPC_ERR_SOCKET) => return Error::caused(ErrorCode::Io, context, os),
        Ok(sys::RAY_IPC_ERR_REFUSED) => (ErrorCode::Io, "connection refused"),
        Ok(sys::RAY_IPC_ERR_TIMEOUT) => (ErrorCode::Io, "timed out"),
        Ok(sys::RAY_IPC_ERR_HANDSHAKE) => (ErrorCode::Io, "handshake cut short"),
        Ok(sys::RAY_IPC_ERR_TRANSPORT) => (ErrorCode::Io, "transport not available on this link"),
        Ok(sys::RAY_IPC_ERR_UPGRADE) => (ErrorCode::Io, "transport upgrade failed"),
        Ok(sys::RAY_IPC_ERR_AUTH_NEEDED) => (ErrorCode::Access, "server requires authentication"),
        Ok(sys::RAY_IPC_ERR_AUTH_FAILED) => (ErrorCode::Access, "authentication failed"),
        Ok(sys::RAY_IPC_ERR_CREDENTIALS) => (ErrorCode::Range, "user:password too long"),
        Ok(sys::RAY_IPC_ERR_WIRE) => (ErrorCode::Version, "wire version mismatch"),
        Ok(sys::RAY_IPC_ERR_RESOURCES) => (ErrorCode::Limit, "out of memory or connections"),
        // Cannot happen: `connect` installs the poll first.
        Ok(sys::RAY_IPC_ERR_NO_POLL) => (ErrorCode::Other, "no poll attached"),
        // a future core may return a code this build has never heard of
        _ => return Error::msg(ErrorCode::Other, format!("{context}: error {code}")),
    };
    Error::msg(kind, format!("{context}: {reason}"))
}

/// A synchronous IPC connection to a RayforceDB server.
///
/// Confined to its [`crate::Runtime::scope`], like a [`Value`]: `ray_ipc_close`
/// runs on drop and reaches into the runtime, so the heap has to still be mapped
/// then. Being `!Send` is what keeps it inside — the bounds on `Runtime::scope`
/// are spelled in terms of `Send`.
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
    host: String,
    port: u16,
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
}

/// The address and whether the connection is still usable: its loop open and
/// its slot still holding it. Never the credentials it logged in with.
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("open", &self.live_handle().is_ok())
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Connect to `host:port`, with what `opts` sets: credentials and a
    /// timeout. See [`ConnectOptions`] for what each means here. The
    /// connection lives in the runtime's event loop, which this creates if
    /// [`Runtime::poll`] has not.
    ///
    /// ```no_run
    /// use rayforce::{ipc, ConnectOptions, Runtime};
    /// Runtime::scope(|rt| {
    ///     let conn = ipc::Connection::connect(rt, "127.0.0.1", 5000, &ConnectOptions::default())?;
    ///     assert_eq!(i64::try_from(&conn.execute("(+ 1 2)")?)?, 3);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// A failure names its cause, and its [`ErrorCode`]
    /// sorts it:
    ///
    /// - [`Io`](crate::ErrorCode::Io): the server refused the connection, did
    ///   not answer in time, cut the handshake short, or the socket failed
    ///   with some other OS error, which is the error's
    ///   [`source`](std::error::Error::source); also a transport the link
    ///   cannot take, or a failed move off TCP.
    /// - [`Access`](crate::ErrorCode::Access): the server requires
    ///   credentials and `opts` has none, or it rejected the ones given.
    /// - [`Version`](crate::ErrorCode::Version): the server speaks a
    ///   different wire version.
    /// - [`Range`](crate::ErrorCode::Range): `user:password` is longer than
    ///   the 254 bytes the handshake carries, or the timeout is zero or past
    ///   `i32::MAX` milliseconds.
    /// - [`Limit`](crate::ErrorCode::Limit): the core ran out of memory or
    ///   connections; back off and retry.
    /// - [`Other`](crate::ErrorCode::Other): `opts` sets a keepalive other
    ///   than [`Keepalive::Auto`], which the core's
    ///   public API has no setting for on its own client.
    ///
    /// Two of those read less plainly than they look:
    ///
    /// - `timed out` also covers a server that is alive and listening but busy
    ///   inside a long evaluation — the core folds `EAGAIN`/`EWOULDBLOCK` in
    ///   with `ETIMEDOUT`, because from here they are the same silence.
    /// - The OS error text behind the last case comes from `errno`, which the
    ///   core does not reliably bridge from `WSAGetLastError()` on Windows.
    ///   Only the Unix targets are built and tested here. A `host` that fails
    ///   to resolve arrives through it as `No route to host`, because that is
    ///   the `errno` the core stamps on a name-resolution failure.
    pub fn connect(_rt: &Runtime, host: &str, port: u16, opts: &ConnectOptions) -> Result<Self> {
        assert_on_runtime_thread("ipc::Connection::connect");
        if opts.keepalive_setting() != Keepalive::Auto {
            return Err(Error::msg(
                ErrorCode::Other,
                "ipc::Connection::connect: keepalive is not supported on native IPC: \
                 the core's public API has no keepalive setting for its own client",
            ));
        }
        // 0 is the core's 5 s default; `timeout_ms` refuses a zero timeout.
        let timeout_ms = opts.timeout_ms()?.unwrap_or(0);
        let host_c = CString::new(host).map_err(|e| Error::nul("host contains NUL", e))?;
        let credentials = opts.c_credentials()?;
        // Null without credentials: the core then reports a server that
        // requires them, where an empty password would be a rejected one.
        let (user, password) = credentials
            .as_ref()
            .map_or((ptr::null(), ptr::null()), |(user, password)| {
                (user.as_ptr(), password.as_ptr())
            });
        // The connection lives in the loop, which the runtime owns.
        let poll = Poll::install_for("ipc::Connection::connect")?;
        // SAFETY: on the runtime's thread (asserted above), with the loop
        // `install_for` attached; `host_c` is NUL-terminated and `user` and
        // `password` null or NUL-terminated, all outliving the call, which
        // only reads them.
        let handle =
            unsafe { sys::ray_ipc_connect(host_c.as_ptr(), port, user, password, timeout_ms) };
        if handle < 0 {
            // Read first: the formatting below allocates, which may set it.
            let os = std::io::Error::last_os_error();
            return Err(connect_error(
                handle,
                os,
                format!("connect to {host}:{port} failed"),
            ));
        }
        let Some(opened_ns) = opened_ns(handle) else {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("connect to {host}:{port} failed: the new connection did not resolve"),
            ));
        };
        Ok(Self {
            host: host.to_owned(),
            port,
            poll,
            handle,
            opened_ns,
            closed: Cell::new(false),
        })
    }

    /// Send a Rayfall source string for the server to evaluate, returning the
    /// response.
    pub fn execute(&self, query: &str) -> Result<Value> {
        self.send(Value::string_bytes(query.as_bytes()))
    }

    /// [`execute`](Self::execute), giving up once `timeout` has passed; see
    /// [`send_timeout`](Self::send_timeout).
    pub fn execute_timeout(&self, query: &str, timeout: Duration) -> Result<Value> {
        self.send_timeout(Value::string_bytes(query.as_bytes()), timeout)
    }

    /// Send a pre-built message value, returning the response. Waits as long as
    /// the server takes.
    ///
    /// If the server goes away mid-exchange, this fails and the client is
    /// closed, as after a [`send_timeout`](Self::send_timeout) expiry.
    pub fn send(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<Value> {
        self.round_trip(&msg.try_into().map_err(Into::into)?, 0)
    }

    /// [`send`](Self::send), giving up once `timeout` has passed.
    ///
    /// The deadline covers the whole round trip, the request write included.
    /// On expiry the core sends the server the same cancel as Ctrl-C, closes
    /// the connection, and this returns an `io` error. The client stays closed:
    /// every later call on it fails with an `io` error too, without touching
    /// the network, so connect again to carry on. Closing is the core's call,
    /// and a forced one — a response carries no request id, so a late one
    /// would be taken as the answer to the next request.
    ///
    /// `timeout` is rounded up to whole milliseconds. Zero is refused with a
    /// [`ErrorCode::Other`] error before anything is sent.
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
            return Err(Error::msg(ErrorCode::Other, "ipc send failed"));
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
            return Err(Error::msg(
                ErrorCode::Io,
                "ipc::Connection: the connection is closed (a send timed out, or the \
                 server went away)",
            ));
        }
        Ok(self.handle)
    }

    /// Fire-and-forget send (no response).
    pub fn send_async(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<()> {
        let msg: Value = msg.try_into().map_err(Into::into)?;
        let handle = self.live_handle()?;
        // SAFETY: `msg` is live on the runtime's thread (a `Value`'s
        // invariant), and the send borrows it; `handle` is this client's open
        // connection in the open loop (`live_handle`).
        let e = unsafe { sys::ray_ipc_send_async(handle, msg.as_ptr()) };
        Error::check_code(e, || "ipc send_async".into())
    }

    /// Close the connection (also done on drop).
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
                Connection::connect(rt, "127.0.0.1", port, &ConnectOptions::default()).unwrap();
            assert!(stale
                .execute_timeout("1", Duration::from_millis(50))
                .is_err());

            let live =
                Connection::connect(rt, "127.0.0.1", port, &ConnectOptions::default()).unwrap();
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
            let mut stale = Connection::connect(
                rt,
                "127.0.0.1",
                handshake_peer(drop),
                &ConnectOptions::default(),
            )?;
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

            let live =
                Connection::connect(rt, "127.0.0.1", silent_peer(), &ConnectOptions::default())?;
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
