//! Native functions and requests the IPC-serving tests share: a request
//! that waits in a sync send, and one that nests a request pushed back to it.
//! `tests/it/ipc/serve.rs` uses them, and so does the server module's unit test
//! that injects a clock, which `ipc::Wire` keeps crate-private.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rayforce::env::UnaryFn;
use rayforce::{ipc, Runtime, Value};

/// What the last `(test_ask port)` was answered, -1 before one is.
pub(crate) static ASKED: AtomicI64 = AtomicI64::new(-1);

/// `(test_ask port)`: send `1` to the peer on `port` through an `ipc::Connection`,
/// and answer what it answers.
pub(crate) struct Ask;

impl UnaryFn for Ask {
    fn call(rt: &Runtime, port: Value) -> rayforce::Result<Value> {
        let port = u16::try_from(i64::try_from(&port).unwrap()).unwrap();
        let client = rayforce::ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let answer = client.execute("1").unwrap();
        ASKED.store(i64::try_from(&answer).unwrap(), Ordering::SeqCst);
        Ok(answer)
    }
}

/// A request that waits in a sync send: `(test_ask peer)`, to an
/// [`super::ipc::late_peer`], which answers 300 ms later, or an
/// [`super::ipc::pushing_peer`], which answers once the cancel comes; then 100 ms
/// more of the loop's time, then 5. Binds the two functions it calls.
pub(crate) fn request_in_a_sync_send(rt: &Runtime, peer: u16) -> rayforce::Result<String> {
    rt.bind_unary::<Ask>("test_ask")?;
    rt.bind_unary::<Sleep>("test_sleep")?;
    Ok(format!("(do (test_ask {peer}) (test_sleep 100) 5)"))
}

/// What an [`super::ipc::pushing_peer`] pushes in the nesting tests: it marks its
/// start and its end, and between them waits for its cancel. Needs
/// `test_await_cancel` bound.
pub(crate) const NESTED: &str =
    "(do (set nestedBegan 1) (test_await_cancel 10000) (set nestedEnded 1))";

/// Whether a `(test_await_cancel ms)` waits, so the nested request has
/// begun. Each nesting test clears it first.
pub(crate) static NESTED_WAITS: AtomicBool = AtomicBool::new(false);

/// `(test_await_cancel ms)`: raise [`NESTED_WAITS`], then hold the loop's
/// thread until the request being evaluated is cancelled, or for `ms`
/// milliseconds. Its end is then the cancel's, not a timer's.
pub(crate) struct AwaitCancel;

impl UnaryFn for AwaitCancel {
    fn call(_rt: &Runtime, ms: Value) -> rayforce::Result<Value> {
        NESTED_WAITS.store(true, Ordering::SeqCst);
        let deadline = Instant::now()
            + Duration::from_millis(u64::try_from(i64::try_from(&ms).unwrap()).unwrap());
        // SAFETY: reads the core's cancel word, on the runtime's thread.
        while !unsafe { rayforce_sys::ray_interrupted() } && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        Ok(Value::null())
    }
}

/// Block until the nested request waits for its cancel, for at most
/// [`super::ipc::CANCEL_WAIT`].
pub(crate) fn until_the_nested_request_waits() {
    let deadline = Instant::now() + super::ipc::CANCEL_WAIT;
    while !NESTED_WAITS.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
}

/// [`request_in_a_sync_send`] to an [`super::ipc::pushing_peer`] of [`NESTED`],
/// with what it calls bound and [`NESTED_WAITS`] cleared.
pub(crate) fn request_nesting(rt: &Runtime) -> rayforce::Result<String> {
    NESTED_WAITS.store(false, Ordering::SeqCst);
    rt.bind_unary::<AwaitCancel>("test_await_cancel")?;
    request_in_a_sync_send(rt, super::ipc::pushing_peer(NESTED))
}

/// The [`NESTED`] request began, and was cancelled before its end.
#[track_caller]
pub(crate) fn assert_nested_cancelled(rt: &Runtime) {
    let began = rt.eval("nestedBegan").and_then(|v| i64::try_from(&v));
    assert_eq!(began.ok(), Some(1), "the nested request began");
    assert!(
        rt.eval("nestedEnded").is_err(),
        "the nested request was stopped"
    );
}

/// `(test_sleep ms)`: hold the loop's thread for `ms` milliseconds.
pub(crate) struct Sleep;

impl UnaryFn for Sleep {
    fn call(_rt: &Runtime, ms: Value) -> rayforce::Result<Value> {
        thread::sleep(Duration::from_millis(
            u64::try_from(i64::try_from(&ms).unwrap()).unwrap(),
        ));
        Ok(Value::null())
    }
}
