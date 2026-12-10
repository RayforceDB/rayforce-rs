//! Q IPC client — connect to a Q server, send a query, get the response decoded
//! into a rayforce [`Value`].
//!
//! Wraps the `rayforce-q` client (`q.c`/`q.h`), built by `rayforce-sys` from
//! the copy it vendors, or from a checkout `RAYFORCE_Q_SRC` names. Requires a
//! live [`crate::Runtime`].
//!
//! [`Connection`] is sync request/reply. To *receive* — a tickerplant or a
//! dict-form publisher pushing at you — attach it to the event loop with
//! [`Connection::attach`] and drive a [`Subscription`]; see that type for why
//! the plain client cannot do it. To *be* the server — accept q peers, answer
//! their queries, take their pushes — see [`Poll::serve_q`].
//!
//! ```no_run
//! use rayforce::{Runtime, q::Connection};
//! Runtime::scope(|_rt| {
//!     let conn = Connection::connect("localhost", 5010).unwrap();
//!     let fills = conn.execute("select from fixmsgs where i > 0").unwrap();
//!     Ok(())
//! })
//! # .unwrap();
//! ```

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::marker::PhantomData;
use std::os::raw::{c_char, c_int};
use std::time::Duration;

use rayforce_sys as sys;

use crate::error::{check, owned, Error, ErrorCode, Result};
use crate::kinds::{Kind, List, Table};
use crate::poll::Poll;
use crate::runtime::{assert_on_runtime_thread, debug_assert_on_runtime_thread, Runtime};
use crate::value::Value;

/// How a [`Connection`] notices a peer that vanished without closing, such as
/// a suspended host or a VPN tunnel reaped with no FIN. Without keepalive
/// nothing arrives and nothing fails, and a [`Subscription`] that only receives
/// stays alive forever.
///
/// The same three choices as the core's own client (`ray_ipc_connect_opts`).
/// The kernel does the probing, so a peer that is alive but slow to push is
/// never affected: probes only go out while nothing is in flight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    Budget(Duration),
}

/// What [`Connection::connect_opts`] takes beyond the address. The default is
/// no credentials, no timeout and [`Keepalive::Auto`]:
///
/// ```no_run
/// use std::time::Duration;
/// use rayforce::{q::{ConnectOpts, Keepalive, Connection}, Runtime};
/// Runtime::scope(|_rt| {
///     let opts = ConnectOpts {
///         keepalive: Keepalive::Budget(Duration::from_secs(25)),
///         ..ConnectOpts::default()
///     };
///     let conn = Connection::connect_opts("localhost", 5010, &opts)?;
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectOpts<'a> {
    /// Empty `user` and `password` degrade to the no-auth handshake.
    pub user: &'a str,
    pub password: &'a str,
    /// Bounds the connect, each request on the plain client, and each
    /// [`Subscription::send`] once attached. `None` blocks.
    pub timeout: Option<Duration>,
    pub keepalive: Keepalive,
}

/// `keepalive` as the `keepalive_ms` `q_connect_opts` takes.
fn keepalive_ms(keepalive: Keepalive) -> Result<c_int> {
    match keepalive {
        Keepalive::Auto => Ok(sys::Q_KEEPALIVE_AUTO),
        Keepalive::Off => Ok(sys::Q_KEEPALIVE_OFF),
        Keepalive::Budget(budget) => positive_ms("keepalive budget", budget),
    }
}

/// `duration` in the whole milliseconds the C side takes, rounded up. Zero is
/// refused, because the C side reads 0 as something else: no timeout at all, or
/// the default keepalive. Truncated, a sub-millisecond value would become that
/// 0, hence the rounding.
fn positive_ms(what: &str, duration: Duration) -> Result<c_int> {
    if duration.is_zero() {
        return Err(Error::msg(
            ErrorCode::Other,
            format!("Q: a {what} must be greater than zero"),
        ));
    }
    let ms = duration.as_nanos().div_ceil(1_000_000);
    c_int::try_from(ms).map_err(|_| {
        Error::msg(
            ErrorCode::Range,
            format!(
                "Q: a {what} of {duration:?} is past the {} ms the C side takes",
                c_int::MAX
            ),
        )
    })
}

/// An open connection to a Q server. Closed on drop.
///
/// Confined to its [`crate::Runtime::scope`], like a [`Value`]: `q_close` runs
/// on drop and reaches into the runtime, so the heap has to still be mapped
/// then. Being `!Send` is what keeps it inside — the bounds on `Runtime::scope`
/// are spelled in terms of `Send`.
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
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("fd", &self.fd)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Open a TCP connection and perform the Q login handshake (no auth).
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn connect(host: &str, port: u16) -> Result<Self> {
        Self::connect_with(host, port, "", "", 0)
    }

    /// Open a TCP connection with optional credentials and a connect/op timeout
    /// (`timeout_ms <= 0` blocks). Empty `user`/`password` degrade to the
    /// no-auth handshake. Keepalive is [`Keepalive::Auto`]; see
    /// [`Connection::connect_opts`] to choose it.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn connect_with(
        host: &str,
        port: u16,
        user: &str,
        password: &str,
        timeout_ms: i32,
    ) -> Result<Self> {
        let timeout = u64::try_from(timeout_ms)
            .ok()
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis);
        Self::connect_opts(
            host,
            port,
            &ConnectOpts {
                user,
                password,
                timeout,
                keepalive: Keepalive::Auto,
            },
        )
    }

    /// Open a TCP connection with everything [`ConnectOpts`] holds: credentials,
    /// a connect/op timeout and the [`Keepalive`].
    ///
    /// A zero `timeout` or keepalive budget is refused, and so is either past
    /// `i32::MAX` milliseconds, the most the C side takes. Both are checked
    /// before anything connects.
    ///
    /// A failed connect gives [`ErrorCode::Io`] when the socket failed or
    /// the connect timed out, and [`ErrorCode::Access`] when the handshake
    /// failed: rayforce-q has one code for a rejected login and a peer that
    /// hung up during the handshake.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn connect_opts(host: &str, port: u16, opts: &ConnectOpts<'_>) -> Result<Self> {
        assert_on_runtime_thread("q::Connection::connect");
        let timeout_ms = opts
            .timeout
            .map_or(Ok(0), |timeout| positive_ms("timeout", timeout))?;
        let keepalive_ms = keepalive_ms(opts.keepalive)?;
        let host_c = CString::new(host).map_err(|e| Error::nul("Q host contains NUL", e))?;
        let user_c = CString::new(opts.user).map_err(|e| Error::nul("Q user contains NUL", e))?;
        let pass_c =
            CString::new(opts.password).map_err(|e| Error::nul("Q password contains NUL", e))?;
        // SAFETY: the three strings are NUL-terminated and outlive the call,
        // which only reads them; the fd it answers is ours to close.
        let fd = unsafe {
            sys::q_connect_opts(
                host_c.as_ptr(),
                i32::from(port),
                user_c.as_ptr(),
                pass_c.as_ptr(),
                timeout_ms,
                keepalive_ms,
            )
        };
        if fd < 0 {
            let (code, reason) = match fd {
                sys::Q_ERR_SOCKET => (ErrorCode::Io, "connection failed"),
                sys::Q_ERR_TIMEOUT => (ErrorCode::Io, "timed out"),
                sys::Q_ERR_HANDSHAKE => (ErrorCode::Access, "handshake/auth failed"),
                _ => (ErrorCode::Other, "connection failed"),
            };
            return Err(Error::msg(
                code,
                format!("Q: connect to {host}:{port} {reason}"),
            ));
        }
        Ok(Self {
            fd,
            _not_send: PhantomData,
        })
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
    /// `timeout` the connection was opened with having run out, and also a
    /// reply that is not a well-formed response frame, such as an async
    /// message the server pushed or a body of 2 GiB or more. Such a frame
    /// comes from the server, so it may come back on a new connection.
    ///
    /// A reply that arrives whole but cannot be decoded fails with
    /// [`ErrorCode::Domain`], as a q lambda or a
    /// truncated body does, or with [`ErrorCode::Other`]
    /// for a body that does not decompress or has bytes left over. The
    /// connection stays open.
    pub fn execute(&self, query: &str) -> Result<Value> {
        let req = encode(&Value::string_bytes(query.as_bytes()))?;
        self.exchange(&req)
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
            return Err(Error::msg(ErrorCode::Io, "Q: empty reply"));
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

thread_local! {
    /// The attach that currently owns each selector id.
    ///
    /// Selector ids are slot indices that `ray_poll_register` reuses the moment
    /// a connection goes away, and the rx state the slot points at is malloc'd,
    /// so it can come back at the same address too — the pair is not an
    /// identity on its own. A counter bumped on every attach is, for every
    /// connection this crate opened.
    static ATTACHED: RefCell<HashMap<i64, u64>> = RefCell::new(HashMap::new());
    static NEXT_TOKEN: Cell<u64> = const { Cell::new(1) };
}

fn claim_selector(id: i64) -> u64 {
    let token = NEXT_TOKEN.with(|n| {
        let t = n.get();
        n.set(t + 1);
        t
    });
    ATTACHED.with(|a| a.borrow_mut().insert(id, token));
    token
}

/// False once [`ATTACHED`] is destroyed at thread exit, which happens before a
/// `Subscription` kept in a thread-local touched earlier is dropped. By then
/// the loop that held the selector is gone too.
fn selector_is_claimed_by(id: i64, token: u64) -> bool {
    ATTACHED
        .try_with(|a| a.borrow().get(&id) == Some(&token))
        .unwrap_or(false)
}

/// Give up this handle's claim, so the map does not grow with each reconnect.
/// Only clears the entry if it is still ours — a successor may already own it.
/// Nothing to release once [`ATTACHED`] is destroyed at thread exit.
fn release_selector(id: i64, token: u64) {
    let _ = ATTACHED.try_with(|a| {
        let mut a = a.borrow_mut();
        if a.get(&id) == Some(&token) {
            a.remove(&id);
        }
    });
}

impl Connection {
    /// Hand this connection to the event loop and return a [`Subscription`].
    ///
    /// Consumes the `Connection`: from here the poll owns the fd and closing
    /// it directly is illegal, so there is no way to hold both handles at once.
    pub fn attach(self, poll: &Poll) -> Result<Subscription<'_>> {
        debug_assert_on_runtime_thread("q::Connection::attach");
        // Before the fd is handed over: refused here, `self` still closes it.
        let poll_ptr = poll.live_ptr("q::Connection::attach")?;
        let fd = self.fd;
        // The poll takes the fd on success; suppress our `q_close`.
        std::mem::forget(self);
        // Nothing else is owed here. A handle carries no heap bookkeeping to
        // hand back — what keeps engine objects inside their scope is that the
        // types are `!Send`, so `Runtime::scope`'s bound refuses to let one
        // leave. The `Subscription` reaches the engine only through `Poll`,
        // which checks that its loop is open before every call.
        // SAFETY: `poll_ptr` is the runtime's live poll (`live_ptr` held on this
        // thread), and `fd` a connected, handshaken `q_connect` fd that `self`
        // owned and now hands over.
        let id = unsafe { sys::q_conn_attach(poll_ptr, fd) };
        if id < 0 {
            // Attach failed, so the fd is still ours to close.
            // SAFETY: a failed attach registers nothing and leaves `fd` open
            // and ours (q_server.c); it is closed once and not used after.
            unsafe { sys::q_close(fd) };
            return Err(Error::msg(
                ErrorCode::Other,
                "Q: could not attach to the event loop",
            ));
        }
        // The selector's `data` is the per-connection state q_conn_attach just
        // allocated. Hold on to it: ids are slot indices and get reused, so it
        // is the only way to tell our connection from its successor.
        let Some(data) = poll.selector_data(id) else {
            // SAFETY: `id` is the connection just attached to the live poll;
            // closing it releases the state the attach made, once.
            unsafe { sys::q_conn_close(poll_ptr, id) };
            return Err(Error::msg(
                ErrorCode::Other,
                "Q: attached selector did not resolve",
            ));
        };
        let token = claim_selector(id);
        Ok(Subscription {
            poll,
            id,
            data,
            token,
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
    /// Serve the Q wire on `port`: accept peers, evaluate what they send
    /// synchronously and answer it, dispatch what they push asynchronously to
    /// the function they name. This is the `rayforce -q` listener, available
    /// to an embedding: a runtime that defines `upd` in Rayfall and serves a
    /// port is an RDB a q publisher can write into.
    ///
    /// The port has to be a real one: `q_serve` refuses 0, and a port another
    /// process holds is refused the same way. Frames arrive only while the loop
    /// runs, so the caller keeps calling [`Poll::run_for`].
    ///
    /// ```no_run
    /// # use rayforce::{Poll, Runtime};
    /// Runtime::scope(|rt| {
    ///     rt.eval("(set upd (fn [p] (set last p)))")?;
    ///     let poll = rt.poll()?;
    ///     let _listener = poll.serve_q(5010)?;
    ///     loop {
    ///         poll.run_for(200)?;   // peers are accepted and served in here
    ///     }
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    pub fn serve_q(&self, port: u16) -> Result<Listener<'_>> {
        debug_assert_on_runtime_thread("Poll::serve_q");
        let poll = self.live_ptr("Poll::serve_q")?;
        // SAFETY: `poll` is the runtime's live poll (`live_ptr` held on this
        // thread), which owns the listener the call registers.
        let id = unsafe { sys::q_serve(poll, i32::from(port)) };
        if id < 0 {
            return Err(Error::msg(
                ErrorCode::Other,
                format!("Q: could not listen on port {port}"),
            ));
        }
        Ok(Listener {
            id,
            port,
            _poll: PhantomData,
            _not_send: PhantomData,
        })
    }
}

/// A Q listener registered on the [`Poll`] by [`Poll::serve_q`].
///
/// A handle, not an owner: the listening socket belongs to the poll, which
/// belongs to the runtime, and it is closed when the runtime is torn down.
/// Dropping this does not stop serving, because the core exposes no way to
/// deregister a selector through the public header, so there is nothing sound
/// for a `Drop` to call. Borrowing the `Poll` is what keeps the handle from
/// outliving the loop it names.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so: the id names a selector on a loop that
/// belongs to one thread, and `!Send` is also what confines the handle to its
/// [`crate::Runtime::scope`].
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::q::Listener<'static>>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::q::Listener<'static>>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::q::Listener<'static>>();
/// ```
pub struct Listener<'p> {
    /// The poll selector the listening socket was registered under.
    id: i64,
    port: u16,
    /// The borrow is the point: it ties the handle to the loop it names, and a
    /// raw-pointer marker is what makes the type `!Send`/`!Sync`.
    _poll: PhantomData<&'p Poll>,
    _not_send: PhantomData<*mut ()>,
}

impl std::fmt::Debug for Listener<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Listener<'_> {
    /// The port being served.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The poll selector id, for anyone reaching into `sys` with it.
    pub fn selector_id(&self) -> i64 {
        self.id
    }
}

/// A Q connection running on the [`Poll`], able to receive pushed frames.
///
/// # Why this exists
///
/// [`Connection::execute`] is blocking request/response over a raw socket, so
/// a frame the peer pushes unsolicited would be read as the answer to the next
/// call. That makes a subscription impossible with the client alone — you send
/// `.u.sub` and then every batch that arrives corrupts the next round-trip.
///
/// Attaching the fd to the event loop moves the reads into the loop, which
/// routes each frame by message type: a RESPONSE wakes a parked [`send`], and
/// anything else is dispatched to the function the publisher named. Bind that
/// name with [`Runtime::bind_vary`](crate::Runtime::bind_vary) and pushed data
/// lands in your code.
///
/// ```no_run
/// # use rayforce::{env, q::Connection, Poll, Runtime, Value};
/// struct OnUpd;
/// impl env::VaryFn for OnUpd {
///     fn call(_rt: &Runtime, args: &[Value]) -> Value {
///         println!("batch: {} arg(s)", args.len());
///         Value::null()
///     }
/// }
///
/// Runtime::scope(|rt| {
///     let poll = rt.poll()?;
///     rt.bind_vary::<OnUpd>("upd")?;
///
///     let sub = Connection::connect("localhost", 5010)?.attach(&poll)?;
///     sub.execute(".u.sub[`trade;`]")?;
///     while sub.is_alive() {
///         poll.run_for(200)?;   // on_upd fires from in here
///     }
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// [`send`]: Subscription::send
/// Borrows the [`Poll`] it runs on, so it cannot outlive the event loop that
/// owns its socket — the teardown order that C callers have to remember is a
/// compile error here.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so, for two reasons at once: it decodes
/// frames into engine objects, which belong to the thread that owns the
/// runtime, and `!Send` is what keeps a `Subscription` inside its
/// [`crate::Runtime::scope`] — make it `Send` and one could be returned out of
/// the closure, to be used against a torn-down loop. The explicit `'static`
/// matters — written bare, `Subscription` fails to build for a missing lifetime
/// rather than for the bound, and `compile_fail` cannot tell those apart.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::q::Subscription<'static>>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::q::Subscription<'static>>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::q::Subscription<'static>>();
/// ```
pub struct Subscription<'p> {
    poll: &'p Poll,
    /// The poll selector this connection was registered under.
    id: i64,
    /// The rx machine's per-connection state. Part of this connection's
    /// identity: a selector that resolves but points at different state is a
    /// different connection.
    data: *mut c_void,
    /// The other part. `data` alone is not enough — it is a freed-and-reused
    /// allocation, so a successor can land on the same address.
    token: u64,
}

impl std::fmt::Debug for Subscription<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Subscription<'_> {
    /// Sync round-trip on the attached connection.
    ///
    /// Unlike a bare socket exchange this *pumps* the connection while it
    /// waits, dispatching rather than swallowing any frame that arrives before
    /// the response — so a handler bound with
    /// [`Runtime::bind_vary`](crate::Runtime::bind_vary) can fire before this
    /// call returns. A subscribe whose first batch overtakes
    /// its own acknowledgement is normal, not a race.
    ///
    /// Do not call this from inside a handler: the C layer refuses a nested
    /// sync send on a busy handle, and you will get an error rather than a
    /// deadlock.
    ///
    /// A connection that is gone, its peer having hung up or this send having
    /// timed out, fails with [`ErrorCode::Io`], the code
    /// the core gives a send on a closed connection. A closed event loop fails
    /// with [`ErrorCode::Other`], naming this
    /// function.
    pub fn send(&self, msg: impl TryInto<Value, Error: Into<Error>>) -> Result<Value> {
        self.send_as(&msg.try_into().map_err(Into::into)?, "Subscription::send")
    }

    /// Send `expr` as a char vector for the peer to evaluate, and return its
    /// answer.
    ///
    /// The peer evaluates the string itself — q on a q process, Rayfall on a
    /// `rayforce -q` server — which is also how you tell the two apart.
    ///
    /// Fails as [`send`](Self::send) does, naming this function when the event
    /// loop is closed.
    pub fn execute(&self, expr: &str) -> Result<Value> {
        self.send_as(
            &Value::string_bytes(expr.as_bytes()),
            "Subscription::execute",
        )
    }

    /// [`send`](Self::send), a closed loop's refusal naming `api`, the public
    /// function the caller called.
    fn send_as<K: Kind>(&self, msg: &Value<K>, api: &str) -> Result<Value> {
        let poll = self.live_poll(api)?;
        // SAFETY: `poll` is the runtime's live poll and `self.id` still this
        // subscription's connection (`live_poll`); `msg` is live on this thread
        // (a `Value`'s invariant), and the send borrows it. The answer is owned.
        let res = unsafe { sys::q_conn_send(poll, self.id, msg.as_ptr()) };
        if res.is_null() {
            return Err(Error::msg(
                ErrorCode::Other,
                "Q: send on the attached connection failed",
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
    /// `api`) or the connection is gone (`io`). `ipc::Connection::live_handle` in
    /// ipc.rs keeps the same order; change both together.
    ///
    /// The loop is asked first: off a closed loop `is_alive` reads false too,
    /// as `Poll::holds` asks the loop itself, so a closed loop would read as a
    /// gone connection.
    fn live_poll(&self, api: &str) -> Result<*mut sys::ray_poll_t> {
        let poll = self.poll.live_ptr(api)?;
        if !self.is_alive() {
            return Err(Error::msg(ErrorCode::Io, "Q: subscription is closed"));
        }
        Ok(poll)
    }

    /// Is the connection still up?
    ///
    /// A peer disconnect is not an error and does not interrupt
    /// [`Poll::run_for`]: the rx machine simply deregisters the selector, and
    /// this turns false. Poll it between slices — that is the only notice you
    /// get, and without it a process behind a VPN whose tunnel was reaped sits
    /// there looking healthy while receiving nothing.
    pub fn is_alive(&self) -> bool {
        selector_is_claimed_by(self.id, self.token) && self.poll.holds(self.id, self.data)
    }

    /// Close the connection now rather than at the end of the scope.
    pub fn close(self) {
        // Consuming `self` runs `Drop`, which is where the close lives.
    }
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        // `live_poll` checks the selector's identity, not just its slot, so
        // this cannot deregister a connection that inherited our id after the
        // peer went away — nor touch a poll whose runtime is already gone.
        if let Ok(poll) = self.live_poll("Subscription::drop") {
            // SAFETY: `poll` is the runtime's live poll and `self.id` still this
            // subscription's connection (`live_poll` checked its identity);
            // dropped once, so closed once.
            unsafe { sys::q_conn_close(poll, self.id) };
        }
        release_selector(self.id, self.token);
    }
}

/// Encode `msg` as a complete Q wire message — the 8-byte header followed by
/// the serialized body — ready to hand to any transport.
///
/// The mirror of [`decode_response`], and the half a *publisher* needs: build a
/// value, encode it, write the bytes on a socket you own.
///
/// # The message-type byte
///
/// The header is stamped `SYNC`, because that is what the underlying encoder
/// emits and it has no way to know your intent. A publisher pushing
/// unsolicited must retype byte 1 in place before writing:
///
/// ```no_run
/// # use rayforce::{q, Runtime, Value};
/// Runtime::scope(|_rt| {
///     const ASYNC: u8 = 0;
///     let mut frame = q::encode(&Value::try_from(42)?)?;
///     frame[1] = ASYNC;          // 0 async, 1 sync, 2 response
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// Touches the symbol table, so it must run on the thread that owns the
/// [`crate::Runtime`].
///
/// # Dictionaries
///
/// The encoder has no native dictionary branch: it expects a dict as a
/// 2-element list carrying the dict attribute, and that marker does not survive
/// the wire. A peer expecting a true q dict (type 99) will not see one. Encode
/// the keys and values separately and splice the `0x63` marker between their
/// bodies if you need to emit that shape.
pub fn encode<K: Kind>(msg: &Value<K>) -> Result<Vec<u8>> {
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
        return Err(Error::msg(ErrorCode::Other, format!("Q: {reason}")));
    }
    // The buffer is malloc'd by C; copy it out and hand it straight back.
    // SAFETY: on success `buf` is the request `q_encode` malloc'd and filled,
    // `len` bytes of it (at most 4 GiB, q.c refuses more), live until the free.
    let out = unsafe { std::slice::from_raw_parts(buf, crate::raw::to_usize(len)) }.to_vec();
    // SAFETY: `buf` came from C's malloc; `out` is a copy, and nothing reads
    // `buf` after.
    unsafe { libc_free(buf.cast()) };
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

/// Decode a complete Q response message (8-byte wire header + body) that was
/// received by an **external transport** — e.g. a worker thread that owns a
/// plain `std::net::TcpStream` with read timeouts — into a [`Value`].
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
/// Control — read there, decode on the scope's own thread:
/// ```no_run
/// # use rayforce::{q, Runtime};
/// # fn frame() -> Vec<u8> { unimplemented!() }
/// Runtime::scope(|rt| {
///     let msg = std::thread::scope(|s| s.spawn(frame).join().unwrap());
///     q::decode_response(rt, &msg).map(drop)
/// })
/// # .unwrap();
/// ```
///
/// A Q server-side error surfaces as `Err`. To keep only some columns of a
/// wide table, use [`decode_response_cols`].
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
/// ```no_run
/// # use rayforce::{q, Runtime, Table, Value};
/// # fn frame() -> Vec<u8> { unimplemented!() }
/// Runtime::scope(|rt| {
///     let msg: Vec<u8> = frame(); // a response your own transport read
///     let fills = q::decode_response_cols(rt, &msg, &["date", "Symbol", "LastPx"])?;
///     let t: Value<Table> = fills.try_into()?;
///     assert_eq!(t.shape().1, 3);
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
///   vector (`RAY_STR`), as [`decode_response`] returns it. rayforce-q 2.7.0
///   leaves it a list of string atoms here, and this converts it. One shape
///   that rayforce-q 2.7.0 cannot project: a text column whose every cell is
///   one character, which q sends as a single char vector, is an `Err`
///   (`` domain: table add_col: column must be list/vector-like ``), though
///   [`decode_response`] decodes it.
///
/// Needs `rayforce-q` 2.5.0 or later. Like [`decode_response`], it takes the
/// runtime token.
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
        .map_err(|_| Error::msg(ErrorCode::Range, "Q: too many column names"))?;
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
/// own; that list narrows here, and `Value<List>` refuses it.
#[derive(Debug)]
pub struct KeyedTable(());

/// rayforce-q's keyed-table attribute bit (`RAY_ATTR_DICT` in its q.c), which
/// the core's header does not export. The keyed-table tests in tests/q.rs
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

impl crate::kinds::sealed::Sealed for KeyedTable {
    const NAME: &'static str = "keyed table";
    fn write_handle(f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Value<q::KeyedTable>")
    }
    fn holds(v: &Value) -> bool {
        is_keyed_table(v)
    }
}
impl Kind for KeyedTable {}
impl crate::kinds::Typed for KeyedTable {}

impl Value<KeyedTable> {
    /// The key table, a new reference to it.
    pub fn keys(&self) -> Value<Table> {
        self.side(0)
    }

    /// The value table, a new reference to it.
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
/// a `RAY_LIST` of string atoms. This applies the same rule as `q_decode`: a
/// non-empty list whose every element is a string atom becomes a string vector
/// of those bytes. The projected table is a keyed table's value side, the
/// second of the two tables it decodes to, or the whole message. A table that
/// holds no such column comes back untouched; one that went through `q_decode`
/// holds none, so this is a no-op once rayforce-q converts the projected
/// columns itself.
fn projected_str_columns(v: Value) -> Result<Value> {
    if let Some(t) = v.downcast_ref::<Table>() {
        return Ok(str_columns(t.as_any())?.unwrap_or(v));
    }
    if let Some(keyed) = v.downcast_ref::<KeyedTable>() {
        if let Some(val) = str_columns(keyed.values().as_any())? {
            return Ok(keyed_pair(keyed.keys().into_any(), val));
        }
    }
    Ok(v)
}

/// A keyed table of `key` and `val`, as the q bridge builds one
/// (`q_make_dict`): a two-item list carrying its attribute.
fn keyed_pair(key: Value, val: Value) -> Value {
    let pair = Value::list(&[key, val]).into_any();
    // SAFETY: `pair` is a live list on the runtime's thread.
    let attrs = unsafe { crate::raw::attrs(pair.as_ptr()) };
    // SAFETY: `pair` is a live list just made, whose only reference this
    // holds, so no other handle sees its attribute byte change.
    unsafe { crate::raw::set_attrs(pair.as_ptr(), attrs | ATTR_KEYED) };
    pair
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
        return Err(Error::msg(
            ErrorCode::Other,
            "Q: message shorter than wire header",
        ));
    }
    if msg[0] != 1 {
        return Err(Error::msg(
            ErrorCode::Other,
            "Q: only little-endian response messages are supported",
        ));
    }
    if msg[1] != 2 {
        return Err(Error::msg(
            ErrorCode::Other,
            format!("Q: expected response message type 2, got {}", msg[1]),
        ));
    }
    let size = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]) as usize;
    if size != msg.len() {
        return Err(Error::msg(
            ErrorCode::Other,
            "Q: message length does not match wire header",
        ));
    }
    let compressed = c_int::from(msg[2] != 0);
    let body = &msg[HEADER_LEN..];
    if body.is_empty() {
        return Err(Error::msg(ErrorCode::Other, "Q: empty response body"));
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
        return Err(Error::msg(ErrorCode::Other, format!("Q: {msg}")));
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
