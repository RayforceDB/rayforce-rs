//! Shared between the test binaries: `it` declares it as a module, each binary beside it
//! pulls it in with `mod support;`, and the library's unit tests include it. Each uses a
//! different subset, hence the allow.
#![allow(dead_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

pub(crate) mod ipc;
pub(crate) mod serve;
pub(crate) mod wire;

use std::any::Any;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rayforce::env::UnaryFn;
use rayforce::ipc::Keepalive;
use rayforce::{q, Poll, Runtime, Value};

use wire::{frame, RESPONSE};

/// Where each test file's listener ports start, one range per file, all below
/// every ephemeral range. Each test binary is its own process with its own
/// counter, so the ranges keep two binaries that run at once, such as `it`
/// and the library's unit tests, off each other's ports.
pub(crate) const Q_SERVE_PORTS: u16 = 21000;
pub(crate) const IPC_PORTS: u16 = 22000;
pub(crate) const IPC_SERVE_PORTS: u16 = 23000;
pub(crate) const Q_SUBSCRIBE_PORTS: u16 = 24000;
pub(crate) const LIFECYCLE_PORTS: u16 = 25000;
pub(crate) const Q_PORTS: u16 = 27000;
pub(crate) const PASSWORD_WIPE_PORTS: u16 = 28000;
/// The library's unit tests, which include this module.
pub(crate) const SERVE_UNIT_PORTS: u16 = 26000;

/// Names the test a re-run of this test binary is the child for.
const CHILD: &str = "RAYFORCE_TEST_CHILD";

/// How long [`in_child!`] waits for its child. Far past any child's run, so
/// only one that hangs runs into it.
const CHILD_WAIT: Duration = Duration::from_secs(60);

/// The name the test harness runs `test` under, where `module` is the
/// `module_path!()` of the module that defines it: the module's path inside
/// its test binary, then the test's own name.
fn test_name(module: &str, test: &str) -> String {
    match module.split_once("::") {
        Some((_crate, path)) => format!("{path}::{test}"),
        None => test.to_owned(),
    }
}

/// Run this test binary again with only `test`, defined in `module` (its
/// `module_path!()`), selected and `env` added. For a case that can segfault,
/// abort or hang, so a failure fails its own test, not the whole binary. The child runs `test` even when it is `#[ignore]`d,
/// since the parent running it means it was asked for.
///
/// What the child printed if it ran `test` and exited 0, else the failure:
/// how it ended (killed if it was still running after `wait`) and its output.
/// A name that selects no test runs nothing and exits 0 as well, so that is a
/// failure too.
///
/// The child does not inherit `RUST_MIN_STACK`, which sizes every scope's
/// stack, so a value the runner exports cannot change what a stack test
/// measures. A test that needs it passes it in `env`.
pub(crate) fn run_child(
    module: &str,
    test: &str,
    env: &[(&str, &str)],
    wait: Duration,
) -> Result<String, String> {
    let test = &test_name(module, test);
    let exe = std::env::current_exe().expect("the test binary's path");
    let mut child = Command::new(exe)
        .args([
            test,
            "--exact",
            "--include-ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_remove("RUST_MIN_STACK")
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the test binary runs again");
    // Read on threads, so a child that prints more than a pipe holds does not
    // block on it while this one waits.
    let stdout = drain(child.stdout.take().expect("piped"));
    let stderr = drain(child.stderr.take().expect("piped"));
    let deadline = Instant::now() + wait;
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child can be waited on") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(2));
    };
    let stdout = stdout.join().expect("the reader thread");
    let ended = match status {
        Some(status) if status.success() && stdout.contains("running 1 test") => {
            return Ok(stdout);
        }
        Some(status) if status.success() => format!("`{test}` selected no test"),
        Some(status) => format!("the child running `{test}` ended with {status}"),
        None => format!("the child running `{test}` was killed after {wait:?}"),
    };
    let stderr = stderr.join().expect("the reader thread");
    Err(format!(
        "{ended}\n--- stdout\n{stdout}\n--- stderr\n{stderr}"
    ))
}

/// Read `pipe` to its end on a thread of its own.
fn drain(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut out = Vec::new();
        let _ = pipe.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    })
}

/// `in_child!(test, body)`: run `body` in a child process, [`run_child`] with
/// [`CHILD`] naming `test`, a test in the calling module, so the child runs
/// `body`.
///
/// In the parent, asserts the child ran `test` and exited 0, and returns what
/// it printed. In the child, runs `body` and returns `None`, so the test
/// returns at once. A macro, so it passes the caller's `module_path!()`.
#[allow(
    unused_macros,
    reason = "not every binary that includes support runs a child"
)]
macro_rules! in_child {
    ($test:expr, $body:expr $(,)?) => {
        $crate::support::in_child_of(module_path!(), $test, &[], $body)
    };
}

/// `in_child_with_env!(test, env, body)`: [`in_child!`], with `env` added to
/// the child's environment, for a variable that must be set before the child
/// starts.
#[allow(
    unused_macros,
    reason = "not every binary that includes support runs a child"
)]
macro_rules! in_child_with_env {
    ($test:expr, $env:expr, $body:expr $(,)?) => {
        $crate::support::in_child_of(module_path!(), $test, $env, $body)
    };
}

#[allow(
    unused_imports,
    reason = "not every binary that includes support runs a child"
)]
pub(crate) use {in_child, in_child_with_env};

/// What [`in_child!`] and [`in_child_with_env!`] expand to, with the
/// `module_path!()` of the module that defines `test`.
pub(crate) fn in_child_of(
    module: &str,
    test: &str,
    env: &[(&str, &str)],
    body: impl FnOnce(),
) -> Option<String> {
    let name = test_name(module, test);
    if std::env::var(CHILD).is_ok_and(|child| child == name) {
        body();
        return None;
    }
    let env: Vec<_> = [(CHILD, name.as_str())]
        .into_iter()
        .chain(env.iter().copied())
        .collect();
    Some(run_child(module, test, &env, CHILD_WAIT).unwrap_or_else(|failure| panic!("{failure}")))
}

/// Swallow what the peer sends until it hangs up, then close.
pub(crate) fn linger(mut sock: TcpStream) {
    let _ = std::io::copy(&mut sock, &mut std::io::sink());
}

/// Bind a listener and serve each client on a thread of its own: `handshake`
/// answers the client's handshake as a server does and says whether it
/// completed, and only a client whose handshake completed goes on to `then`.
/// Returns the port.
pub(crate) fn peer(
    handshake: fn(&mut TcpStream) -> bool,
    then: impl Fn(TcpStream) + Send + Sync + 'static,
) -> u16 {
    peer_at("127.0.0.1:0", handshake, then)
}

/// A [`peer`] on the address `bind` names, such as `[::1]:0`.
pub(crate) fn peer_at(
    bind: &str,
    handshake: fn(&mut TcpStream) -> bool,
    then: impl Fn(TcpStream) + Send + Sync + 'static,
) -> u16 {
    let listener = TcpListener::bind(bind).unwrap();
    let port = listener.local_addr().unwrap().port();
    let then = Arc::new(then);
    thread::spawn(move || {
        while let Ok((mut sock, _)) = listener.accept() {
            let then = Arc::clone(&then);
            thread::spawn(move || {
                if handshake(&mut sock) {
                    then(sock);
                }
            });
        }
    });
    port
}

/// A [`peer`] whose `then` serves the first client whose handshake completes.
/// A later one is dropped once its handshake completes.
pub(crate) fn one_client_peer(
    handshake: fn(&mut TcpStream) -> bool,
    then: impl FnOnce(TcpStream) + Send + 'static,
) -> u16 {
    let then = Mutex::new(Some(then));
    peer(handshake, move |sock| {
        let first = then.lock().unwrap().take();
        if let Some(then) = first {
            then(sock);
        }
    })
}

/// The text a panic carried, empty when it carried neither a `String` nor a
/// `&str`.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("")
}

/// An address of this host other than loopback, `None` when it has no route
/// off the box. A UDP socket's connect sends nothing; it only picks the
/// interface that would carry the packet.
pub(crate) fn other_local_address() -> Option<std::net::IpAddr> {
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    probe.connect("192.0.2.1:9").ok()?;
    Some(probe.local_addr().ok()?.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// The `std::io::ErrorKind` of the OS or socket error `e` carries as its
/// cause, if it carries one.
pub(crate) fn io_kind(e: &rayforce::Error) -> Option<std::io::ErrorKind> {
    e.get_ref()?
        .downcast_ref::<std::io::Error>()
        .map(std::io::Error::kind)
}

/// Each choice of keepalive reaches the socket of the connection `connect`
/// makes with it to `peer`: the first probe waits half the budget, and `Auto`
/// is the core's 60 s.
pub(crate) fn assert_keepalive_reaches_the_socket<C>(
    peer: fn() -> u16,
    connect: impl Fn(&str, Keepalive) -> rayforce::Result<C>,
) -> rayforce::Result<()> {
    for (keepalive, first_probe) in [
        (Keepalive::Auto, Some(30)),
        (Keepalive::Off, None),
        (Keepalive::Budget(Duration::from_secs(20)), Some(10)),
    ] {
        let port = peer();
        let _conn = connect(&format!("127.0.0.1:{port}"), keepalive)?;
        assert_eq!(first_probe_secs(port), first_probe, "{keepalive:?}");
    }
    Ok(())
}

/// What `a` and `b` answer, `a` run first or `b`.
pub(crate) fn in_either_order<A, B>(
    a_first: bool,
    a: impl FnOnce() -> rayforce::Result<A>,
    b: impl FnOnce() -> rayforce::Result<B>,
) -> rayforce::Result<(A, B)> {
    if a_first {
        let a = a()?;
        Ok((a, b()?))
    } else {
        let b = b()?;
        Ok((a()?, b))
    }
}

/// How long the kernel waits before the first keepalive probe on this
/// process's connection to `port`, in seconds, or `None` when keepalive is
/// off there.
pub(crate) fn first_probe_secs(port: u16) -> Option<i32> {
    #[cfg(target_os = "macos")]
    const IDLE: i32 = libc::TCP_KEEPALIVE;
    #[cfg(not(target_os = "macos"))]
    const IDLE: i32 = libc::TCP_KEEPIDLE;
    let get = |fd, level, name| {
        let mut value = 0i32;
        let mut len = libc::socklen_t::try_from(size_of::<i32>()).unwrap();
        // SAFETY: `value` and `len` are live and `len` is `value`'s size.
        let rc =
            unsafe { libc::getsockopt(fd, level, name, (&raw mut value).cast(), &raw mut len) };
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        value
    };
    let peer_port = |fd| {
        // SAFETY: `sockaddr_in` is plain integers, for which zero is valid.
        let mut peer: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        let mut len = libc::socklen_t::try_from(size_of_val(&peer)).unwrap();
        // SAFETY: `peer` and `len` are a live place for an address of `len`
        // bytes; a descriptor that is no connected socket is an error.
        let rc = unsafe { libc::getpeername(fd, (&raw mut peer).cast(), &raw mut len) };
        (rc == 0 && i32::from(peer.sin_family) == libc::AF_INET)
            .then(|| u16::from_be(peer.sin_port))
    };
    let fd = (0..1024)
        .find(|&fd| peer_port(fd) == Some(port))
        .expect("a connection to the port is open");
    (get(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE) != 0).then(|| get(fd, libc::IPPROTO_TCP, IDLE))
}

/// A port for a listener, counted up from `base`, one of the ranges above.
/// The q listener refuses 0, so the number is chosen here: no two calls in this
/// process share one, and the bind skips a port another process on the box
/// already holds.
pub(crate) fn free_port(base: u16) -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::Relaxed);
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// A hook that takes every request it is handed as data and inserts it, which
/// a restricted request may not do on its own.
pub(crate) const RECORDING_HOOK: &str = "(fn [r] (insert 'seen (list (first r) (count r))))";

/// The statement that creates `seen`, the table `RECORDING_HOOK` inserts
/// into, with one placeholder row.
pub(crate) const CREATE_SEEN: &str = "(set seen (table [head n] (list ['none] [0])))";

/// Install `RECORDING_HOOK` as the `.q.on` sync hook, answering 42 once it
/// has recorded the request, so a test can tell the hook's reply from any
/// other.
pub(crate) fn install_recording_sync_hook(rt: &Runtime) -> rayforce::Result<()> {
    rt.eval(&format!(
        "(.q.on 'sync (fn [r] (do ({RECORDING_HOOK} r) 42)))"
    ))
    .map(drop)
}

/// Does this thread own a live runtime? Read through the public API alone: a
/// value constructor panics on any other thread, so this builds one and
/// reports whether it got it back.
pub(crate) fn runtime_on_this_thread() -> bool {
    std::panic::catch_unwind(|| drop(Value::from(false))).is_ok()
}

/// Bind `H` as the native function `name`, and set `.ipc.on.close` to a hook
/// that calls it with `arg`, Rayfall in which `h` is the closing handle.
pub(crate) fn set_close_hook<H: UnaryFn>(
    rt: &Runtime,
    name: &str,
    arg: &str,
) -> rayforce::Result<()> {
    rt.bind_unary::<H>(name)?;
    rt.eval(&format!("(set .ipc.on.close (fn [h] ({name} {arg})))"))
        .map(drop)
}

/// Pump the loop until `f` yields or the budget runs out.
pub(crate) fn pump_until<T>(poll: &Poll, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..100 {
        if let Some(v) = f() {
            return Some(v);
        }
        poll.run_for(Duration::from_millis(20)).unwrap();
    }
    f()
}

/// Pump the loop until `f` holds or the budget runs out; whether it held.
pub(crate) fn pump_until_holds(poll: &Poll, mut f: impl FnMut() -> bool) -> bool {
    pump_until(poll, || f().then_some(())).is_some()
}

/// How long [`with_client`] waits for its client. Past any budget a test sets,
/// so only a client whose server never answers runs into it.
const CLIENT_WAIT: Duration = Duration::from_secs(60);

/// Run `client` on a helper thread and the loop on this one until it is done.
/// Panics after [`CLIENT_WAIT`], so a server that never answers fails its test
/// in place of hanging the run.
pub(crate) fn with_client<T: Send + 'static>(
    poll: &Poll,
    client: impl FnOnce() -> T + Send + 'static,
) -> T {
    let handle = thread::spawn(client);
    let deadline = Instant::now() + CLIENT_WAIT;
    while !handle.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the client is still waiting after {CLIENT_WAIT:?}"
        );
        poll.run_for(Duration::from_millis(20)).unwrap();
    }
    handle.join().unwrap()
}

/// The error a q peer read in `reply`, or a panic naming the value it read.
pub(crate) fn refusal(rt: &Runtime, reply: Option<(u8, Vec<u8>)>) -> String {
    let (msgtype, body) = reply.expect("the request should be answered");
    assert_eq!(msgtype, RESPONSE);
    q::decode_response(rt, &frame(RESPONSE, &body))
        .expect_err("an error, not a value")
        .to_string()
}
