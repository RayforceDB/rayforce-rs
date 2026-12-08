//! Shared between the integration tests that drive a server. Every file under `tests/` is its
//! own crate, so anything two of them need lives here and is pulled in with
//! `mod support;`. Each test crate uses a different subset, hence the allow.
#![allow(dead_code)]

pub mod ipc;
pub mod wire;

use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rayforce::{q, Poll, Runtime};

use wire::{frame, RESPONSE};

/// Where each test file's listener ports start, one range per file, all below
/// every ephemeral range. Each file is its own process with its own counter,
/// so the ranges keep two files that run at once off each other's ports.
pub const Q_SERVE_PORTS: u16 = 21000;
pub const IPC_SERVE_PORTS: u16 = 23000;
pub const Q_SUBSCRIBE_PORTS: u16 = 24000;
pub const LIFECYCLE_PORTS: u16 = 25000;

/// Names the test a re-run of this test binary is the child for.
const CHILD: &str = "RAYFORCE_TEST_CHILD";

/// Run `body` in a child process: this test binary again, with only `test`
/// selected and [`CHILD`] naming it. For a case that can segfault or abort,
/// so a failure fails its own test, not the whole binary.
///
/// In the parent, asserts the child exited 0 and returns what it printed. In
/// the child, runs `body` and returns `None`, so the test returns at once.
pub fn in_child(test: &str, body: impl FnOnce()) -> Option<String> {
    if std::env::var(CHILD).is_ok_and(|child| child == test) {
        body();
        return None;
    }
    let exe = std::env::current_exe().expect("the test binary's path");
    let out = Command::new(exe)
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, test)
        .output()
        .expect("the test binary runs again");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "the child running `{test}` ended with {}\n--- stdout\n{stdout}\n--- stderr\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
    );
    // A name that selects nothing runs no test and exits 0 as well.
    assert!(
        stdout.contains("running 1 test"),
        "`{test}` selected no test:\n{stdout}"
    );
    Some(stdout)
}

/// A port for a listener, counted up from `base`, one of the ranges above.
/// `serve_q` refuses 0, so the number is chosen here: no two calls in this
/// process share one, and the bind skips a port another process on the box
/// already holds.
pub fn free_port(base: u16) -> u16 {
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
pub const RECORDING_HOOK: &str = "(fn [r] (insert 'seen (list (first r) (count r))))";

/// The statement that creates `seen`, the table `RECORDING_HOOK` inserts
/// into, with one placeholder row.
pub const CREATE_SEEN: &str = "(set seen (table [head n] (list ['none] [0])))";

/// Install `RECORDING_HOOK` as the `.q.on` sync hook, answering 42 once it
/// has recorded the request, so a test can tell the hook's reply from any
/// other.
pub fn install_recording_sync_hook(rt: &Runtime) -> rayforce::Result<()> {
    rt.eval(&format!(
        "(.q.on 'sync (fn [r] (do ({RECORDING_HOOK} r) 42)))"
    ))
    .map(drop)
}

/// Pump the loop until `f` yields or the budget runs out.
pub fn pump_until<T>(poll: &Poll, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..100 {
        if let Some(v) = f() {
            return Some(v);
        }
        poll.run_for(20).unwrap();
    }
    f()
}

/// How long [`with_client`] waits for its client. Past any budget a test sets,
/// so only a client whose server never answers runs into it.
const CLIENT_WAIT: Duration = Duration::from_secs(60);

/// Run `client` on a helper thread and the loop on this one until it is done.
/// Panics after [`CLIENT_WAIT`], so a server that never answers fails its test
/// in place of hanging the run.
pub fn with_client<T: Send + 'static>(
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
        poll.run_for(20).unwrap();
    }
    handle.join().unwrap()
}

/// The error a q peer read in `reply`, or a panic naming the value it read.
pub fn refusal(reply: Option<(u8, Vec<u8>)>) -> String {
    let (msgtype, body) = reply.expect("the request should be answered");
    assert_eq!(msgtype, RESPONSE);
    q::decode_response(&frame(RESPONSE, &body))
        .expect_err("an error, not a value")
        .to_string()
}
