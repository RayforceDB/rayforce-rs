//! Rayforce's own IPC, served from an embedding with every request guarded:
//! the wire `rayforce -p` serves and `.ipc.open` and [`crate::ipc::Connection`]
//! speak, as opposed to the Q wire [`Poll::q`] serves.
//!
//! # Why a guard
//!
//! The server evaluates one request at a time, on the loop's thread. A
//! request that runs for minutes holds every other client for minutes, and
//! in an RDB that includes the writer pushing on the Q wire. By default the
//! core stops a request only when its own client sends a cancel; nothing stops
//! one that runs too long, or whose client has gone. This module does both
//! from the outside, with no change to the core:
//!
//! - It installs `.ipc.on.sync` and `.ipc.on.async`, which the core calls with
//!   each request's payload in place of evaluating it. The core takes a hook
//!   only when it is a Rayfall lambda, so the hook is a one-line lambda handing
//!   the payload to a native function.
//! - A watcher thread cancels the running request when it passes its budget,
//!   or when its client has closed the connection, with the request cancel a
//!   client's own cancel byte raises. Only a SYNC request's client is checked:
//!   an ASYNC one, a write sent with no answer awaited, runs to its end after
//!   its client hangs up.
//! - The Q wire never reads these hooks, so what a writer pushes there is never
//!   budgeted and never cancelled. Nor is a hook the embedding calls itself, from
//!   its own eval, a timer or a handler on the Q wire: that is no client's
//!   request, so it runs unbudgeted and has no [`RequestEnd`].
//!
//! The watcher is a stopgap: a time limit and a stop on a hang-up belong in
//! the core. It has both now, `ray_query_time_set_limit` and
//! `ray_ipc_hangup_cancel_set` (RayforceDB/rayforce#2505), and the watcher
//! goes once the guard uses them (RayforceDB/rayforce-rs#152).
//!
//! A writer still waits. When the running request ends, the core takes what is
//! ready on either wire in an order of its own, so a push can wait for the
//! request being evaluated and for others queued ahead of it, each at most a
//! budget. Bounding it to one is up to whoever sends the requests: one at a
//! time.
//!
//! The hooks are globals a client can redefine. A server that has to hold its
//! budget against its own clients serves them read-only, with
//! [`ServeOptions::read_only`], and a client's `set` or `del` of a hook is
//! refused with `access`. [`ServeOptions::read_only`] says what a read-only
//! client can still reach, and which other connections the setting restricts.

use std::collections::VecDeque;
use std::ffi::CString;
use std::net::{SocketAddr, ToSocketAddrs};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rayforce_sys as sys;

use crate::env::{bind_unary, unbind, UnaryFn};
use crate::error::{code_of, message_of, Error, ErrorCode, Result};
use crate::poll::{Access, Listening, Poll};
use crate::raw;
use crate::runtime::{debug_assert_on_runtime_thread, eval, on_runtime_thread, Runtime};
use crate::text::{Text, TextBuf};
use crate::value::Value;

/// The native function the hooks hand each payload to, and the hooks' own
/// parameter. Both are globals of the runtime, so the names are ones no query
/// is likely to reach for: a query that read `servePayload` would see the
/// request instead of its own global.
const GUARD: &str = ".serve.guard";
const PAYLOAD: &str = "servePayload";

/// How often the watcher looks at the running request. A cancel lands at most
/// this late, plus however long the core takes to reach its next check.
const TICK: Duration = Duration::from_millis(10);

/// The guard serving IPC in this process, if any. One, because the core's hooks
/// are globals and the native function they call cannot carry state of its own.
/// Here rather than in [`Server`], so the runtime's teardown can stop a
/// guard whose `Server` was forgotten.
static INSTALLED: Mutex<Option<Installed>> = Mutex::new(None);

/// What [`INSTALLED`] holds: the guard, and its watcher.
struct Installed {
    shared: Arc<Shared>,
    watcher: JoinHandle<()>,
}

impl Installed {
    /// Stop the watcher and wait for it to end.
    fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = self.watcher.join();
    }
}

/// Stop the process's guard, if one is installed. The runtime's teardown
/// calls it, so a forgotten [`Server`] neither blocks the next runtime's
/// `serve` nor leaves a watcher that could interrupt its requests.
pub(crate) fn stop_installed() {
    // Taken out first: the join must not hold the lock.
    let installed = lock(&INSTALLED).take();
    if let Some(installed) = installed {
        installed.stop();
    }
}

/// A lock that a panic elsewhere does not poison: everything behind these is
/// replaced whole, so there is no half-written state to protect.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The time a request's evaluation is measured in. Injected so that a unit
/// test can move it, rather than wait out a budget. Crate-private: it goes
/// with the watcher, with no public change.
pub(crate) trait Clock: Send + Sync + 'static {
    fn now(&self) -> Instant;
}

/// The monotonic clock, which a server uses unless a test gives it another.
struct Monotonic;

impl Clock for Monotonic {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// How a request ended.
///
/// A later release may add an outcome, so a `match` from outside the crate
/// needs a wildcard arm. Without one it does not compile:
///
/// ```compile_fail
/// use rayforce::ipc::Ended;
/// fn outcome(end: Ended) -> &'static str {
///     match end {
///         Ended::Answered => "answered",
///         Ended::Failed(_) => "failed",
///         Ended::Cancelled(_) => "cancelled",
///     }
/// }
/// ```
/// Control, with the wildcard arm:
/// ```
/// use rayforce::ipc::Ended;
/// fn outcome(end: Ended) -> &'static str {
///     match end {
///         Ended::Answered => "answered",
///         Ended::Failed(_) => "failed",
///         Ended::Cancelled(_) => "cancelled",
///         _ => "other",
///     }
/// }
/// ```
///
/// It and [`By`] implement `Hash`, so outcomes count in a map:
///
/// ```
/// use std::collections::HashMap;
/// use rayforce::ipc::{By, Ended};
/// let mut counts: HashMap<Ended, usize> = HashMap::new();
/// for end in [Ended::Answered, Ended::Cancelled(By::Budget), Ended::Answered] {
///     *counts.entry(end).or_default() += 1;
/// }
/// assert_eq!(counts[&Ended::Answered], 2);
/// assert_eq!(counts[&Ended::Cancelled(By::Budget)], 1);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Ended {
    /// Evaluated, and its value handed to the core to send. The core can
    /// still send an error instead, which is not seen here, such as `limit`
    /// when its own time limit or an `.ipc.defer` ran out, or `domain` for a
    /// value it cannot serialize.
    Answered,
    /// Evaluated to an error, which was sent back. A cancel is not one of these.
    Failed(ErrorCode),
    /// Stopped before it finished, and `cancel` sent back if anyone was there.
    Cancelled(By),
}

/// Who stopped a request. A later release may add a cause, so a `match` from
/// outside the crate needs a wildcard arm, as on [`Ended`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum By {
    /// It ran past the server's budget.
    Budget,
    /// Its client closed the connection while it ran. A SYNC request only:
    /// an ASYNC one runs on.
    Hangup,
    /// Its client asked, with the core's out-of-band cancel.
    Client,
}

/// One request the server evaluated, from when it started to when it ended,
/// which [`Server::drain`] hands back when the server keeps a
/// [request log](ServeOptions::request_log).
///
/// A request its client cancelled while it was still queued never starts, so
/// it has no end here. The core's query log records it. Nor has a request
/// the loop runs nested in another, pushed back during a sync send or
/// served by a [`Poll::run_for`] called inside a handler: it is part of the
/// request that runs, so its error is not recorded.
///
/// The fields are public to read. A later release may add one, so code
/// outside the crate builds a `RequestEnd` with [`RequestEnd::new`], as a
/// test of the code that reads the ends does.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestEnd {
    /// The request as the client sent it: its exact bytes when it was a
    /// string, UTF-8 or not, and otherwise its display form, whole where
    /// `{}` cuts a long value. `end.text.to_string_lossy()` gives it for a
    /// log.
    pub text: TextBuf,
    /// How long it was evaluated for, on the monotonic clock. The time it
    /// waited behind other requests is not in it.
    pub duration: Duration,
    /// How it ended: answered, failed with an error code, or cancelled, and
    /// by whom.
    pub ended: Ended,
    /// The message of the error a failed request ended with.
    message: Option<TextBuf>,
}

impl RequestEnd {
    /// The end of a request sent as `text`, evaluated for `duration`, that
    /// ended as `ended`, with no error message: what the server hands back,
    /// built by hand for a test of the code that reads it.
    /// [`with_message`](Self::with_message) adds the message of a failed
    /// one.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::ipc::{Ended, RequestEnd};
    /// use rayforce::ErrorCode;
    ///
    /// let end = RequestEnd::new("(+ 1 x)", Duration::from_millis(3), Ended::Failed(ErrorCode::Name))
    ///     .with_message("x");
    /// assert_eq!(end.error().map(|e| e.to_string()).as_deref(), Some("name: x"));
    /// ```
    #[must_use]
    pub fn new(text: impl Into<TextBuf>, duration: Duration, ended: Ended) -> Self {
        Self {
            text: text.into(),
            duration,
            ended,
            message: None,
        }
    }

    /// This end with `message` as its error's message, which
    /// [`error`](Self::error) reads back when it [`Failed`](Ended::Failed);
    /// any other end keeps it unread. The example on [`new`](Self::new)
    /// sets one.
    #[must_use]
    pub fn with_message(mut self, message: impl Into<TextBuf>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// The error a [`Failed`](Ended::Failed) request ended with: its code,
    /// and the message the core gave it, bytes that are not UTF-8 replaced
    /// with U+FFFD. `None` for any other end; a cancelled one keeps its
    /// [`By`].
    ///
    /// For an ASYNC request this is the only record of the message: its
    /// client gets no answer, the core frees the error, and its own query
    /// log, when on, keeps the code alone.
    ///
    /// It is the core's copy of the error, not the one a handler returned:
    /// [`ErrorCode::Other`] and [`ErrorCode::Busy`], which have no code in
    /// the core, read back as [`ErrorCode::Domain`], as the
    /// [`env`](crate::env) docs say; the message is the core's, at most 255
    /// bytes; and a cause the handler's error carried is gone.
    ///
    /// ```
    /// # use rayforce::ipc::{Ended, RequestEnd};
    /// fn log(end: &RequestEnd) {
    ///     match end.error() {
    ///         Some(err) => eprintln!("{} failed: {err}", end.text.to_string_lossy()),
    ///         None => eprintln!("{} ended {:?}", end.text.to_string_lossy(), end.ended),
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn error(&self) -> Option<Error> {
        let Ended::Failed(code) = self.ended else {
            return None;
        };
        Some(Error::from_core(code, self.message.clone()))
    }
}

// Options are built before a scope and moved in; ends leave it.
assert_send_sync!(ServeOptions, RequestEnd, Ended, By);

impl Poll {
    /// Rayforce's own IPC on this loop, to [`serve`](Wire::serve):
    /// `poll.ipc().serve(addr, &opts)`. [`Poll::q`] is the q wire's twin.
    #[must_use]
    pub fn ipc(&self) -> Wire<'_> {
        Wire { poll: self }
    }
}

/// Rayforce's own IPC on a [`Poll`], which [`Poll::ipc`] returns.
#[derive(Debug, Clone, Copy)]
pub struct Wire<'a> {
    poll: &'a Poll,
}

/// What [`Wire::serve`] takes beyond the address. The default is no
/// password, clients that may write, no budget and no request log; set what
/// you need by chaining:
///
/// ```
/// use std::time::Duration;
/// use rayforce::{ipc, Runtime};
/// Runtime::scope(|rt| {
///     let opts = ipc::ServeOptions::default()
///         .password("secret")
///         .read_only(true)
///         .budget(Duration::from_secs(10))
///         .request_log(4096); // as many ends as the core's own .sys.querylog keeps
///     let server = rt.poll()?.ipc().serve("127.0.0.1:0", &opts)?;
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// [`q::ServeOptions`](crate::q::ServeOptions) is its twin for the q wire,
/// with the same methods where the wires share a setting; it has no budget
/// and no request log.
///
/// `{:?}` shows `<redacted>` for a password. The fields are private, so a
/// later option is not a breaking change, and a builder method's result is
/// `#[must_use]`.
#[derive(Clone, Default)]
pub struct ServeOptions {
    access: Access,
    budget: Option<Duration>,
    request_log: usize,
}

impl std::fmt::Debug for ServeOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Every field is named, so a new one does not compile until it is
        // shown or redacted here.
        let Self {
            access,
            budget,
            request_log,
        } = self;
        let mut s = f.debug_struct("ServeOptions");
        access.debug_fields(&mut s);
        s.field("budget", budget)
            .field("request_log", request_log)
            .finish()
    }
}

impl ServeOptions {
    /// Require `password` of every client. A client that sends another, or
    /// none, is refused at login. The user it sends is not checked.
    ///
    /// It is this server's own: a [`q::Wire::serve`](crate::q::Wire::serve)
    /// on the same runtime may ask for another, or for none. A listener that
    /// Rayfall opens with `.sys.listen` has none of its own, and
    /// [`Wire::serve`] says which it takes.
    ///
    /// `serve` checks it as the core would, before anything listens: a NUL
    /// byte, which would end it early, and an empty password, which the core
    /// reads as none, are refused with [`Domain`](ErrorCode::Domain); one
    /// past the 253 bytes a client can send is refused with
    /// [`Range`](ErrorCode::Range). No refusal quotes it.
    ///
    /// `{:?}` prints `<redacted>` in place of it. The crate's copies of it
    /// are overwritten with zeros before they are freed: the options' own, a
    /// clone's, one a second `password` call replaces, and the copies
    /// `serve` makes for the core. A `String` you pass in is moved in and
    /// wiped with them; a `&str` is copied, and stays yours. The core clears
    /// its own: each login once it is checked, a native server's copy once
    /// its listener is closed and no login on it is pending, and the
    /// runtime's copy when the loop closes
    /// ([RayforceDB/rayforce#2589](https://github.com/RayforceDB/rayforce/issues/2589)).
    ///
    /// ```
    /// use rayforce::ipc::ServeOptions;
    /// let opts = ServeOptions::default().password("secret");
    /// let shown = format!("{opts:?}");
    /// assert!(shown.contains("<redacted>") && !shown.contains("secret"), "{shown}");
    /// ```
    #[must_use]
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.access.set_password(password.into());
        self
    }

    /// Serve clients read-only, or not: the core's restricted mode, which
    /// `rayforce -U` turns on. A read-only client still reads and queries.
    /// What it may not do depends on the wire it came in on:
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
    /// An IPC server that holds its budget against its own clients serves
    /// them read-only: the guard's hooks are globals, and a read-only
    /// client's `set` or `del` of one is refused with `access`. An
    /// unrestricted IPC connection answers a client that set handshake
    /// capability `0x20` (`RAY_IPC_CAP_ETRACE`), as the core's clients do,
    /// with every frame of a failed request, file paths and lines of the
    /// server's code included.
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
    /// For the clients this server accepts, the setting is its own, whatever
    /// a q server on the same runtime asks for. While there is no q server
    /// it also reaches the connections made out of the runtime and a
    /// listener opened with `.sys.listen`, as [`Wire::serve`] says.
    ///
    /// The core's `storage/ipc.md` has the IPC rule, in "-U (password +
    /// restricted mode)" and "Errors with the server's frames". rayforce-q's
    /// README has the q one, in "Restricted connections".
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.access.set_read_only(read_only);
        self
    }

    /// The longest a request may evaluate before it is cancelled. Without
    /// one, a request runs until it ends, its client leaves, or its client
    /// cancels it.
    ///
    /// The watcher looks every 10 ms, so a cancel lands up to that late, plus
    /// however long the core takes to reach its next check. A request ended
    /// this way is answered `cancel` and reported as
    /// [`Ended::Cancelled`]`(`[`By::Budget`]`)`. The time a request waits
    /// behind others does not count. [`serve`](Wire::serve) refuses a zero
    /// budget, which would cancel every request:
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ipc, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     // Refused before anything listens.
    ///     let opts = ipc::ServeOptions::default().budget(Duration::ZERO);
    ///     let err = rt.poll()?.ipc().serve("127.0.0.1:0", &opts).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Range);
    ///     assert!(err.to_string().contains("zero budget"), "{err}");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn budget(mut self, budget: Duration) -> Self {
        self.budget = Some(budget);
        self
    }

    /// Keep the ends of the last `cap` requests, a [`RequestEnd`] each,
    /// for [`Server::drain`]. Off by default, and 0 turns it off: the server
    /// then keeps no end, formats no request's text and copies no error's
    /// message, and [`Server::drain`] answers nothing.
    ///
    /// The log is a ring: once it holds `cap` ends, a new one pushes out the
    /// oldest, and [`Server::dropped`] counts each one pushed out. Drain it
    /// at least as often as `cap` requests end to see them all. An end holds
    /// its request's text in full, so `cap` bounds the memory the log takes
    /// by the requests' sizes, not by a byte count. A request sent as a
    /// value, not as text, is kept at its formatted size, about 9 bytes an
    /// element for `(til 100000000)`, and the loop's thread formats it once
    /// the request has ended, outside its [`budget`](Self::budget). The
    /// core's own query log, `.sys.querylog`, cuts each request's text to
    /// its first 256 bytes; an end keeps it whole.
    ///
    /// The q wire has no request log.
    ///
    /// ```
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     // As many ends as the core's own .sys.querylog keeps.
    ///     let opts = ipc::ServeOptions::default().request_log(4096);
    ///     let server = rt.poll()?.ipc().serve("127.0.0.1:0", &opts)?;
    ///     assert!(server.drain().is_empty());
    ///     assert_eq!(server.dropped(), 0);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn request_log(mut self, cap: usize) -> Self {
        self.request_log = cap;
        self
    }
}

/// The public function a refusal of [`Wire::serve`] names.
const API: &str = "ipc::Wire::serve";

impl Wire<'_> {
    /// Serve Rayforce's IPC on `addr`, every request guarded, and return
    /// the [`Server`]. The [module overview](crate::ipc) says what the guard
    /// does and what it cannot reach.
    ///
    /// `addr` is what [`std::net::TcpListener::bind`] takes, such as
    /// `"127.0.0.1:5000"`, `"[::1]:5000"` or `("0.0.0.0", 5000)`, and it is
    /// tried the same way: each address it resolves to in turn, until one
    /// is bound. An IPv6 address serves IPv6 alone, `[::]` too. A host name
    /// is served on the first of its addresses that binds and on no other:
    /// `"localhost:5000"` may bind `::1` alone, and a client that dials
    /// `127.0.0.1` is then refused; serve `"127.0.0.1:5000"` to keep IPv4
    /// clients. Name the interface: `0.0.0.0` serves every one, and anyone
    /// who reaches the port can run code in the runtime. Port 0 binds a port
    /// the kernel picks, which [`Server::local_addr`] reports.
    ///
    /// The listener is the core's own, as `.sys.listen` opens, and the guard is the
    /// core's `.ipc.on.sync` and `.ipc.on.async` hooks, installed as globals,
    /// and a watcher thread. Requests are served while [`Poll::run_for`]
    /// runs.
    ///
    /// # Connections out of the runtime
    ///
    /// A connection made out of the runtime that sets no `read_only` of its
    /// own runs what its peer pushes by the servers the runtime has served by
    /// then, in either order:
    ///
    /// | Native server | q server | The connection is |
    /// |---|---|---|
    /// | none | none | writable |
    /// | writable | none | writable |
    /// | read-only | none | read-only |
    /// | none | writable | writable |
    /// | none | read-only | read-only |
    /// | writable | writable | writable |
    /// | writable | read-only | read-only |
    /// | read-only | writable | writable |
    /// | read-only | read-only | read-only |
    ///
    /// So the q server's setting holds, and the native server's only while
    /// there is no q server: a read-only native server beside a writable q
    /// server leaves the connection writable. That is so for an
    /// [`ipc::Connection`](crate::ipc::Connection), a q connection from
    /// [`q::Connection::attach`](crate::q::Connection::attach), and Rayfall's
    /// `.ipc.open` and `.q.connect`. A connection keeps what it got when it
    /// was made. A server that was closed or dropped still counts, and of two
    /// native servers, the second served after the first was dropped, the
    /// later one does.
    ///
    /// A listener Rayfall opens with `.sys.listen` follows the same rule, for
    /// its password too, and at each client it accepts. So while no q server
    /// has been served, a later server with no password, or a writable one,
    /// opens that port up. Open such a port after the last server.
    ///
    /// The runtime's setting stands in for two that do not exist yet: a q
    /// server's own password and role
    /// ([RayforceDB/rayforce-q#80](https://github.com/RayforceDB/rayforce-q/issues/80),
    /// which [rayforce-q#107](https://github.com/RayforceDB/rayforce-q/pull/107)
    /// fixes), and the core's own for a `.sys.listen` port or a dialled
    /// connection
    /// ([RayforceDB/rayforce#3483](https://github.com/RayforceDB/rayforce/issues/3483)).
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let opts = ipc::ServeOptions::default()
    ///         .budget(Duration::from_secs(10))
    ///         .request_log(4096); // as many ends as the core's own .sys.querylog keeps
    ///     let server = poll.ipc().serve("127.0.0.1:0", &opts)?;
    ///     println!("serving on {}", server.local_addr());
    ///     // A server runs the loop for as long as it serves; three slices here.
    ///     for _ in 0..3 {
    ///         poll.run_for(Duration::from_millis(10))?; // requests are served in here
    ///         for end in server.drain() {
    ///             println!("{:?} in {:?}: {}", end.ended, end.duration, end.text.to_string_lossy());
    ///         }
    ///     }
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Nyi`]: the last address `addr` resolves to is IPv6
    ///   with a scope, such as `[fe80::1%1]`, which the core's listener does
    ///   not take.
    /// - [`ErrorCode::Domain`]: the password is empty or holds a NUL byte.
    /// - [`ErrorCode::Range`]: the password is past 253 bytes, or the
    ///   budget is zero, which would cancel every request.
    /// - [`ErrorCode::Io`]: `addr` does not resolve, or the core cannot
    ///   listen on it, such as a port another socket holds on the same
    ///   address, or on `0.0.0.0` against a specific one such as
    ///   `127.0.0.1`, or an address that is not this host's.
    ///   For a refused listen, [`Error::get_ref`] is the [`std::io::Error`],
    ///   such as `AddrInUse`.
    /// - [`ErrorCode::Other`]: this process already serves IPC through
    ///   here, because the core's hooks are one per process; the event loop
    ///   is closed, from step 1 of the runtime's
    ///   [teardown](crate::Runtime::scope) on; the watcher thread did not
    ///   start; or the core listened but its listener did not resolve.
    /// - [`ErrorCode::Oom`]: the core has no memory for the listener's
    ///   password; the listener is closed.
    /// - The core's error when it refuses the hooks.
    ///
    /// A refused server sets no password or read-only setting. After an
    /// error this call's watcher is stopped. When the hooks or the listener failed, the
    /// hooks are deleted too, and so is the native function they call,
    /// `.serve.guard`. When this process already serves IPC, the running
    /// server's guard is left as it is.
    ///
    /// ```
    /// use rayforce::{ipc, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     let opts = ipc::ServeOptions::default().password("");
    ///     let err = rt.poll()?.ipc().serve("127.0.0.1:0", &opts).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Domain);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    pub fn serve(self, addr: impl ToSocketAddrs, opts: &ServeOptions) -> Result<Server> {
        self.serve_on(addr, opts, Arc::new(Monotonic))
    }

    /// [`serve`](Self::serve), measuring the budget and each
    /// [`RequestEnd::duration`] on `clock`.
    fn serve_on(
        self,
        addr: impl ToSocketAddrs,
        opts: &ServeOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<Server> {
        debug_assert_on_runtime_thread(API);
        self.poll.check_current_for(API)?;
        if opts.budget == Some(Duration::ZERO) {
            return Err(Error::fixed(
                ErrorCode::Range,
                &"IPC: a zero budget would cancel every request",
            ));
        }
        self.guard_and_listen(addr, opts, clock)
    }

    /// Check the password, then install the guard and listen on `addr`.
    fn guard_and_listen(
        self,
        addr: impl ToSocketAddrs,
        opts: &ServeOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<Server> {
        // First, so a refused password leaves no watcher, hook or listener.
        let access = opts.access.checked(API)?;
        let shared = Arc::new(Shared {
            budget: opts.budget,
            clock,
            running: Mutex::new(None),
            log: Mutex::new(Log::new(opts.request_log)),
            stop: AtomicBool::new(false),
        });
        let for_watcher = Arc::clone(&shared);
        let watcher = thread::Builder::new()
            .name("rayforce-ipc-guard".into())
            .spawn(move || for_watcher.watch())
            .map_err(|error| Error::caused(ErrorCode::Other, "IPC: no watcher thread", error))?;
        let ours = Installed {
            shared: Arc::clone(&shared),
            watcher,
        };
        {
            let mut installed = lock(&INSTALLED);
            if installed.is_some() {
                drop(installed);
                ours.stop();
                return Err(Error::fixed(
                    ErrorCode::Other,
                    &"IPC: this process already serves IPC through ipc::Wire::serve",
                ));
            }
            *installed = Some(ours);
        }
        // The loop accepts the clients, and it does not run in here, so none
        // meets the listener without its password.
        let listening = install_hooks()
            .and_then(|()| self.poll.listen_on(API, addr, |addr| self.listen(addr)))
            .and_then(|listener| self.poll.guard_listener(API, listener, &access));
        let listening = listening.inspect_err(|_| {
            uninstall_hooks();
            // A failed start leaves nothing behind. A server that started
            // keeps it bound when dropped: a hook a client kept may still
            // call it, and it then evaluates as the core would.
            let _ = unbind(GUARD);
        })?;
        Ok(Server {
            uninstall: Uninstall,
            listening,
            shared,
            poll: self.poll.clone(),
        })
    }

    /// Listen on `addr` with the core's own listener and answer its selector
    /// id: the `bind` [`serve`](Self::serve) hands [`Poll::listen_on`]. An
    /// IPv6 address listens on IPv6 alone, and port 0 is the kernel's pick.
    pub(crate) fn listen(&self, addr: SocketAddr) -> Result<i64> {
        let poll = self.poll.live_ptr(API)?;
        let host =
            CString::new(addr.ip().to_string()).map_err(|e| Error::nul("host contains NUL", e))?;
        // SAFETY: `poll` is the runtime's live poll (`live_ptr` held on this
        // thread), which owns the listener the call registers; `host` is
        // NUL-terminated and outlives the call, which only reads it.
        let id = unsafe { sys::ray_ipc_listen_at(poll, host.as_ptr(), addr.port()) };
        if id < 0 {
            // Read first: the formatting below allocates, which may set it.
            let os = std::io::Error::last_os_error();
            return Err(Error::caused(
                ErrorCode::Io,
                format!("{API}: could not listen on {addr}"),
                os,
            ));
        }
        Ok(id)
    }
}

/// Bind the native guard, then point both hooks at it. The core calls a hook
/// only when it is a Rayfall lambda (`hook_lookup`, src/core/ipc.c), so each is
/// a one-line lambda handing the payload on.
fn install_hooks() -> Result<()> {
    bind_unary::<Guard>(GUARD)?;
    for hook in [".ipc.on.sync", ".ipc.on.async"] {
        eval(&format!(
            "(set {hook} (fn [{PAYLOAD}] ({GUARD} {PAYLOAD})))"
        ))?;
    }
    Ok(())
}

/// Undo what `serve` did. Best effort: a hook that cannot be deleted is still
/// unguarded once nothing is installed, because the guard then evaluates the
/// payload as the core would.
fn uninstall_hooks() {
    if on_runtime_thread() {
        for hook in [".ipc.on.sync", ".ipc.on.async"] {
            let _ = eval(&format!("(del {hook})"));
        }
    }
    stop_installed();
}

/// Rayforce's IPC, served and guarded, which [`Wire::serve`] returns.
///
/// [`close`](Self::close) stops the listening; dropping it does not.
/// Dropping it stops the watcher and removes the hooks, but the port goes on
/// serving, unguarded, until the runtime's teardown closes the loop. Keep it
/// for as long as the loop runs, or close it.
///
/// `!Send`, like every handle on the loop, from the [`Poll`] it keeps a clone
/// of.
#[must_use = "dropping the server removes its guard, and the port goes on serving unguarded; \
              close() it to stop serving"]
pub struct Server {
    /// First, so it runs before the fields after it drop.
    uninstall: Uninstall,
    /// The listener, which [`Server::close`] closes.
    listening: Listening,
    shared: Arc<Shared>,
    /// The loop the port is served on.
    poll: Poll,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("local_addr", &self.listening.addr())
            .field("open", &self.poll.is_current())
            .finish_non_exhaustive()
    }
}

impl Server {
    /// The address being served, its port the one the kernel picked when
    /// [`Wire::serve`] was given port 0.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.listening.addr()
    }

    /// Nothing unless the server was served with
    /// [`ServeOptions::request_log`]: the log is off by default.
    ///
    /// With it, the requests that ended since the last call and the
    /// [request log](ServeOptions::request_log) still holds, oldest first,
    /// each handed back once.
    ///
    /// A request its client cancelled while queued, and a hook the
    /// embedding called itself, have no end here.
    ///
    /// Drain on every turn of the loop and write each end out, so the log
    /// holds one turn's requests between two drains. A growing
    /// [`dropped`](Self::dropped) count says a turn ended more requests than
    /// the log keeps:
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     // As many ends as the core's own .sys.querylog keeps.
    ///     let opts = ipc::ServeOptions::default().request_log(4096);
    ///     let server = poll.ipc().serve("127.0.0.1:0", &opts)?;
    ///     let mut dropped = 0;
    ///     // A server loops for as long as it serves; three turns here.
    ///     for _ in 0..3 {
    ///         poll.run_for(Duration::from_millis(10))?; // requests are served in here
    ///         for end in server.drain() {
    ///             let text = end.text.to_string_lossy();
    ///             match end.error() {
    ///                 Some(err) => eprintln!("{text} failed in {:?}: {err}", end.duration),
    ///                 None => eprintln!("{text} {:?} in {:?}", end.ended, end.duration),
    ///             }
    ///         }
    ///         if server.dropped() > dropped {
    ///             eprintln!("{} ends pushed out unread", server.dropped() - dropped);
    ///             dropped = server.dropped();
    ///         }
    ///     }
    ///     assert_eq!(dropped, 0, "no client has sent anything");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn drain(&self) -> Vec<RequestEnd> {
        lock(&self.shared.log).take()
    }

    /// How many ends the [request log](ServeOptions::request_log) has
    /// pushed out unread since the server started, the oldest first, to
    /// make room for newer ones. 0 while the log is off.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        lock(&self.shared.log).dropped
    }

    /// Stop accepting: the listening socket is closed and the port is free
    /// to serve again, through the core's `ray_poll_listener_close`. A
    /// connection already accepted stays open and its requests stay under
    /// the guard, budget and hang-up check included, until the runtime's
    /// teardown, so this runtime cannot serve native IPC again through
    /// [`Wire::serve`] before then. Ends are no longer handed back, as the
    /// server is gone.
    ///
    /// ```
    /// use rayforce::{ipc, Runtime};
    /// Runtime::scope(|rt| {
    ///     let poll = rt.poll()?;
    ///     let server = poll.ipc().serve("127.0.0.1:0", &ipc::ServeOptions::default())?;
    ///     let addr = server.local_addr();
    ///     server.close()?;
    ///     assert!(std::net::TcpStream::connect(addr).is_err(), "nothing listens");
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Other`]: the loop is closed, from step 1 of the
    /// runtime's [teardown](crate::Runtime::scope) on, which closed the
    /// listener already. The server is dropped then, as it would be without
    /// this call.
    pub fn close(self) -> Result<()> {
        debug_assert_on_runtime_thread("ipc::Server::close");
        self.poll
            .close_listener("ipc::Server::close", self.listening)?;
        let Self { uninstall, .. } = self;
        std::mem::forget(uninstall);
        Ok(())
    }
}

/// Stops the guard and removes the hooks when a [`Server`] is dropped;
/// [`Server::close`] forgets it, so the guard stays for the connections
/// already accepted.
struct Uninstall;

impl Drop for Uninstall {
    fn drop(&mut self) {
        uninstall_hooks();
    }
}

/// What the hooks, the watcher and the handle share.
struct Shared {
    budget: Option<Duration>,
    clock: Arc<dyn Clock>,
    /// The request being evaluated. Behind a lock the watcher takes too, so a
    /// cancel can only land while a request is registered. The core clears
    /// the request cancel when the request returns, so it never reaches what
    /// the loop evaluates next. A request nested in this one clears it too:
    /// when it returns, the core puts back the cancel this one had when the
    /// nested one began, which is why `check` raises it again on every tick
    /// until `finish`. One that lands after the answer, before
    /// `finish`, goes unseen: the hook's lambda returns the answer with no
    /// check of its own, and the end is `Answered`, as the client sees it.
    running: Mutex<Option<Running>>,
    log: Mutex<Log>,
    stop: AtomicBool,
}

/// The request log: the last `cap` ends, and how many it pushed out. A
/// `cap` of 0 is the log off, which keeps nothing.
struct Log {
    cap: usize,
    ends: VecDeque<RequestEnd>,
    dropped: u64,
}

impl Log {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            ends: VecDeque::new(),
            dropped: 0,
        }
    }

    /// Whether the log keeps ends at all.
    fn is_on(&self) -> bool {
        self.cap > 0
    }

    /// Keep `end`, pushing out the oldest one when the log is full; nothing
    /// while the log is off.
    fn push(&mut self, end: RequestEnd) {
        if !self.is_on() {
            return;
        }
        if self.ends.len() == self.cap {
            self.ends.pop_front();
            self.dropped += 1;
        }
        self.ends.push_back(end);
    }

    /// Hand back every end kept, oldest first, with the ring's memory.
    fn take(&mut self) -> Vec<RequestEnd> {
        Vec::from(std::mem::take(&mut self.ends))
    }
}

struct Running {
    /// The watcher's own copy of the client's socket, `None` when there is
    /// none to check. Not the core's number: a request may `.ipc.close` its
    /// own connection, and the number is then free for whatever socket the
    /// process opens next. The copy keeps the connection open until the
    /// request ends, and closes with this `Running`, when `finish` takes it.
    client: Option<OwnedFd>,
    time_started: Instant,
    stopped_by: Option<By>,
}

impl Running {
    /// The request beginning, with its [`client_socket`].
    fn new(client: Option<OwnedFd>, time_started: Instant) -> Self {
        Self {
            client,
            time_started,
            stopped_by: None,
        }
    }

    /// Whether the client has closed its end or reset the connection, as the
    /// core judges it. A request it sent ahead of its close, still unread,
    /// does not hide the close. The check never waits, so a client with
    /// nothing sent answers at once.
    fn peer_gone(&self) -> bool {
        let Some(client) = &self.client else {
            return false;
        };
        // SAFETY: a socket this owns, open until `finish` drops it. The core
        // only polls it with no wait and peeks a byte, consuming nothing and
        // keeping no state, so it is safe off the loop's thread.
        unsafe { sys::unstable::ray_sock_peer_closed(client.as_raw_fd()) == 1 }
    }
}

impl Shared {
    /// Register the request about to be evaluated, with its
    /// [`client_socket`]. False when one already is: a query that reaches the
    /// guard again from inside itself is part of the request that is running,
    /// not one of its own, and its socket copy closes here, unused.
    fn begin(&self, client: Option<OwnedFd>) -> bool {
        let mut running = lock(&self.running);
        if running.is_some() {
            return false;
        }
        *running = Some(Running::new(client, self.clock.now()));
        true
    }

    /// Unregister the request, and keep how it ended when the log is on;
    /// with it off, nothing of the request is formatted or copied.
    fn finish(&self, payload: &Value, answer: &Value) {
        let Some(run) = ({ lock(&self.running).take() }) else {
            return;
        };
        if !lock(&self.log).is_on() {
            return;
        }
        let duration = self.clock.now().saturating_duration_since(run.time_started);
        let raw = answer.as_ptr();
        // SAFETY: `answer` is live on the runtime's thread (a `Value`'s
        // invariant); `is_err` takes it, null or not.
        let failed = unsafe { raw::is_err(raw) };
        // SAFETY: `raw` is a live `RAY_ERROR` object here, which `code_of` reads
        // and leaves to `answer`.
        let code = failed.then(|| unsafe { code_of(raw) });
        let ended = match (code, run.stopped_by) {
            (Some(ErrorCode::Cancel), Some(by)) => Ended::Cancelled(by),
            (Some(ErrorCode::Cancel), None) => Ended::Cancelled(By::Client),
            (Some(code), _) => Ended::Failed(code),
            (None, _) => Ended::Answered,
        };
        let message = match ended {
            // SAFETY: as for `code_of`: a live error, read and left to `answer`.
            Ended::Failed(_) => unsafe { message_of(raw) },
            _ => None,
        };
        let end = RequestEnd {
            text: text_of(payload),
            duration,
            ended,
            message,
        };
        lock(&self.log).push(end);
    }

    fn watch(&self) {
        while !self.stop.load(Ordering::SeqCst) {
            self.check();
            thread::sleep(TICK);
        }
    }

    /// Stop the running request if it is past its budget or its client is
    /// gone. The first cause is the one reported.
    ///
    /// Either way it raises the request cancel, as the client's own cancel
    /// byte does, and raises it again on every tick until the request ends. A
    /// sync send the request waits in forwards that cancel to its server once
    /// and leaves it set, so the request stops at its first check after the
    /// answer, and the server gets one cancel byte per sync send: a native
    /// function that sends again in a stopped request forwards it again. A
    /// request the send's peer pushes back meanwhile runs nested in this one,
    /// and its end puts back the cancel this one had when the nested one
    /// began, so a raise can be lost; the next tick's raise makes up for it.
    /// A nested request that runs once this one is stopped is cancelled too.
    fn check(&self) {
        let mut running = lock(&self.running);
        let Some(run) = running.as_mut() else {
            return;
        };
        if run.stopped_by.is_none() {
            let elapsed = self.clock.now().saturating_duration_since(run.time_started);
            let by = if self.budget.is_some_and(|budget| elapsed >= budget) {
                By::Budget
            } else if run.peer_gone() {
                By::Hangup
            } else {
                return;
            };
            run.stopped_by = Some(by);
        }
        // SAFETY: async-signal-safe (src/ops/ops.h); it only stores to the
        // core's atomics, and acts on the request being evaluated.
        unsafe { sys::unstable::ray_cancel_request() };
    }
}

/// The native function the hooks call with each request's payload.
struct Guard;

impl UnaryFn for Guard {
    fn call(_rt: &Runtime, payload: Value) -> Result<Value> {
        let installed = lock(&INSTALLED).as_ref().map(|i| Arc::clone(&i.shared));
        let Some(shared) = installed else {
            return Ok(evaluate(&payload));
        };
        // SAFETY: reads the core's state of the request being evaluated, on
        // the loop's thread.
        let kind = unsafe { sys::unstable::ray_ipc_request_kind() };
        // Outside an IPC request, a hook called by the embedding itself, no
        // client owns the request cancel, so there is nothing to budget. An
        // ASYNC request has no answer for its client to wait for, so its
        // client's hang-up is no reason to stop it.
        let sync = i64::from(kind) == i64::from(sys::unstable::RAY_IPC_MSG_SYNC);
        let registered = kind >= 0 && shared.begin(sync.then(client_socket).flatten());
        let answer = evaluate(&payload);
        if registered {
            shared.finish(&payload, &answer);
        }
        // An error is the core's own object, answered as a value, so the
        // client gets it as the core made it.
        Ok(answer)
    }
}

/// Whether `payload` is a string atom, which the core evaluates as source.
fn is_source(payload: &Value) -> bool {
    let raw = payload.as_ptr();
    // SAFETY: a live object the core handed the hook.
    !raw.is_null() && i64::from(unsafe { raw::type_code(raw) }) == -i64::from(sys::RAY_STR)
}

/// Evaluate a payload as the core does without a hook: a string as source, up
/// to its first NUL as the core's copy ends there, anything else as an
/// expression. An error comes back as the core's own object, for the client.
fn evaluate(payload: &Value) -> Value {
    let raw = if is_source(payload) {
        // The bytes as the client sent them, UTF-8 or not.
        let text = payload
            .text()
            .ok()
            .flatten()
            .map_or(&[][..], Text::as_bytes);
        let text = text.split(|&b| b == 0).next().unwrap_or_default();
        let source = CString::new(text).unwrap_or_default();
        // SAFETY: a NUL-terminated string, on the runtime's thread.
        unsafe { sys::ray_eval_str(source.as_ptr()) }
    } else {
        // SAFETY: a live object, on the runtime's thread.
        let value = unsafe { sys::unstable::ray_eval(payload.as_ptr()) };
        // `ray_eval` hands back a lazy chain unforced, where `ray_eval_str`
        // forces it. Forcing is the work, so it runs here, with the request
        // registered: the core forces what the hook returns too, but only
        // after `finish`, out of reach of the budget and the hangup check.
        // SAFETY: consumes an owned reference; null, an error or a value that
        // is not lazy comes back as it went in.
        unsafe { sys::unstable::ray_lazy_materialize(value) }
    };
    if raw.is_null() {
        Value::null()
    } else {
        // SAFETY: each branch hands back an owned reference: ray_eval_str's,
        // or ray_lazy_materialize's.
        unsafe { Value::from_owned(raw) }
    }
}

/// The request as its client sent it: the source's exact bytes when it was
/// a string, the value's display form, uncut, otherwise.
fn text_of(payload: &Value) -> TextBuf {
    if is_source(payload) {
        payload
            .text()
            .ok()
            .flatten()
            .map_or_else(|| TextBuf::from(Text::new(b"")), TextBuf::from)
    } else {
        TextBuf::from(payload.to_uncut_string())
    }
}

/// The watcher's own copy of the socket of the connection whose request this
/// is, made on the loop's thread: `.ipc.handle` names the connection while a
/// hook runs, and the loop resolves it to its selector. `None` when it cannot
/// be found or copied, which only costs the hang-up check.
fn client_socket() -> Option<OwnedFd> {
    let handle = eval("(.ipc.handle)").and_then(|v| i64::try_from(&v)).ok()?;
    // The loop serving this request is the runtime's poll, so this finds it
    // and installs none.
    let fd = Poll::install_for(GUARD).ok()?.selector_fd(handle)?;
    // SAFETY: the live selector's socket, which the core holds open while the
    // loop is inside this request, borrowed for the copy alone.
    let core = unsafe { BorrowedFd::borrow_raw(fd) };
    core.try_clone_to_owned().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ipc::{self, Reply};
    use crate::test_support::serve::{
        assert_nested_cancelled, request_nesting, ASKED, NESTED_WAITS,
    };
    use crate::test_support::with_client;

    const BUDGET: Duration = Duration::from_secs(10);

    /// A drain hands the ends back with the ring's memory, so the log does
    /// not keep the size of its largest burst for the server's life.
    #[test]
    fn taking_the_ends_releases_the_ring() {
        let mut log = Log::new(4);
        for _ in 0..3 {
            log.push(RequestEnd {
                text: TextBuf::from("q"),
                duration: Duration::ZERO,
                ended: Ended::Answered,
                message: None,
            });
        }
        assert_eq!(log.take().len(), 3);
        assert_eq!(log.ends.capacity(), 0);
    }

    /// A clock that stands still until the nested request waits, then reads
    /// one [`BUDGET`] on. The budget's cancel lands in the nested request
    /// however late the host runs either of them.
    struct UntilNested(Instant);

    impl Clock for UntilNested {
        fn now(&self) -> Instant {
            self.0
                + if NESTED_WAITS.load(Ordering::SeqCst) {
                    BUDGET
                } else {
                    Duration::ZERO
                }
        }
    }

    /// The peer of a sync send may push a request back while it holds the
    /// answer, and the core evaluates it nested in the request that waits.
    /// The nested request starts with no cancel of its own and, when it ends,
    /// puts back the one the waiting request had when it began. A budget's
    /// cancel that lands meanwhile must not end with it, and stops the nested
    /// request too.
    #[test]
    fn a_budgets_cancel_outlasts_a_request_nested_in_the_sync_send() {
        ASKED.store(-1, Ordering::SeqCst);
        Runtime::scope(|rt| {
            let request = request_nesting(rt)?;
            let poll = rt.poll()?;
            let opts = ServeOptions::default().budget(BUDGET).request_log(1);
            let server =
                poll.ipc()
                    .serve_on("127.0.0.1:0", &opts, Arc::new(UntilNested(Instant::now())))?;
            let port = server.local_addr().port();
            let reply = with_client(&poll, move || {
                let mut sock = ipc::connect(port);
                ipc::send(&mut sock, &request);
                ipc::reply(&mut sock)
            });
            assert_eq!(reply, Reply::Error("cancel".into()));
            let ends: Vec<Ended> = server.drain().iter().map(|end| end.ended).collect();
            assert_eq!(ends, [Ended::Cancelled(By::Budget)]);
            assert_nested_cancelled(rt);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            ASKED.load(Ordering::SeqCst),
            1,
            "urgent bytes the server got"
        );
    }
}
