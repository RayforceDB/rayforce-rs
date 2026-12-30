//! Every handle belongs to the runtime of the scope it was made in.
//!
//! The `Send` bounds on `Runtime::scope` stop a handle leaving by return or
//! capture, but not one kept in a `thread_local!`, the usual "compile it once"
//! cache. The core unmaps the heap at teardown whatever the refcounts say, and
//! the next runtime's heap lands at the same addresses, so such a handle read,
//! freed or closed the next runtime's objects. These tests are what an
//! embedder relies on instead: a cache works within its scope and starts empty
//! in the next one, teardown can run the embedder's code, and the process
//! stays up.
//!
//! The cases that crashed the process run in a child (`support::in_child!`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use crate::support;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use rayforce::env::UnaryFn;
use rayforce::expr::col;
use rayforce::q::Subscription;
use rayforce::text::string;
use rayforce::types::{Lambda, Vector, I64};
use rayforce::{q, ErrorCode, Poll, Runtime, Value};
use support::ipc::{self, silent_peer, Reply};
use support::wire::silent_q_peer;
use support::{
    free_port, in_child, in_child_with_env, panic_message, set_close_hook, with_client,
    LIFECYCLE_PORTS,
};

/// Calls of [`OnClose`].
static CLOSES: AtomicUsize = AtomicUsize::new(0);
/// The sum [`Kept`]'s destructor read back from the values it held, -1 until
/// it runs.
static KEPT_SUM: AtomicI64 = AtomicI64::new(-1);
/// Whether [`Kept`]'s destructor ran on the runtime's thread.
static KEPT_ON_RUNTIME_THREAD: AtomicBool = AtomicBool::new(false);

/// What the close hook was handed. Its destructor reads every value back.
struct Kept(Vec<Value>);

impl Drop for Kept {
    fn drop(&mut self) {
        let sum = self
            .0
            .iter()
            .map(|v| {
                let v = v.downcast_ref::<Vector<I64>>().unwrap();
                v.iter().filter_map(I64::get).sum::<i64>()
            })
            .sum();
        KEPT_SUM.store(sum, Ordering::SeqCst);
        KEPT_ON_RUNTIME_THREAD.store(support::runtime_on_this_thread(), Ordering::SeqCst);
    }
}

thread_local! {
    /// First touched by the close hook, so while the runtime is being torn
    /// down. Thread-locals are dropped newest first (the `runtime` module
    /// docs say where), so a destructor registered that late runs before
    /// every earlier one, the runtime's included.
    static KEPT: RefCell<Kept> = const { RefCell::new(Kept(Vec::new())) };
}

/// The native side of the `.ipc.on.close` hook [`hooked_client`] installs: it
/// keeps its argument in [`KEPT`], as a hook logging closed connections would.
struct OnClose;

impl UnaryFn for OnClose {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        CLOSES.fetch_add(1, Ordering::SeqCst);
        KEPT.with(|k| k.borrow_mut().0.push(arg));
        Ok(Value::null())
    }
}

/// `(til 1000)`, the value the close hook hands [`OnClose`], summed.
const HOOK_ARG_SUM: i64 = 499_500;

/// A client of `port` whose connection runs a close hook when it goes away.
fn hooked_client(rt: &Runtime, port: u16) -> rayforce::Result<rayforce::ipc::Connection> {
    set_close_hook::<OnClose>(rt, "onclose", "(til 1000)")?;
    rayforce::ipc::Connection::connect(
        rt,
        &format!("127.0.0.1:{port}"),
        &rayforce::ipc::ConnectOptions::default(),
    )
}

thread_local! {
    static SQUARE: RefCell<Option<Value<Lambda>>> = const { RefCell::new(None) };
}

/// `x` squared by a **Lambda** compiled at the scope's first call and cached
/// in [`SQUARE`]. It is also applied, so the cache drops at teardown holding
/// a generated **Global**, and its drop runs the unbind with the runtime
/// still alive.
fn square(rt: &Runtime, x: i64) -> rayforce::Result<i64> {
    SQUARE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let f = match &mut *slot {
            Some(f) => f,
            empty => empty.insert(rt.eval("(fn [x] (* x x))")?.try_into()?),
        };
        let _ = f.apply([col("x")])?;
        i64::try_from(&f.call((x,))?)
    })
}

#[test]
fn a_lambda_cached_in_a_thread_local_is_built_again_in_the_next_scope() {
    in_child!(
        "a_lambda_cached_in_a_thread_local_is_built_again_in_the_next_scope",
        || {
            assert_eq!(Runtime::scope(|rt| square(rt, 3)).unwrap(), 9);
            assert_eq!(Runtime::scope(|rt| square(rt, 4)).unwrap(), 16);
        },
    );
}

/// What a scope sets through `.ipc.txlimit` and `.ipc.transport` ends with
/// its runtime: the next scope starts with the core's defaults
/// (RayforceDB/rayforce#2341).
#[test]
fn ipc_settings_made_in_one_scope_are_the_defaults_in_the_next() {
    fn read(rt: &Runtime) -> rayforce::Result<(String, String)> {
        Ok((
            rt.eval("(.ipc.txlimit)")?.to_string(),
            rt.eval("(.ipc.transport)")?.to_string(),
        ))
    }
    let defaults = Runtime::scope(|rt| {
        let defaults = read(rt)?;
        rt.eval("(.ipc.txlimit 8388608 64)")?;
        rt.eval("(.ipc.transport 'tcp)")?;
        let set = read(rt)?;
        assert!(
            set.0 != defaults.0 && set.1 != defaults.1,
            "the settings did not take: {set:?} against {defaults:?}"
        );
        Ok(defaults)
    })
    .unwrap();
    assert_eq!(Runtime::scope(read).unwrap(), defaults);
}

thread_local! {
    static CACHED: RefCell<Option<Value<Vector<I64>>>> = const { RefCell::new(None) };
}

#[test]
fn a_value_cached_in_a_thread_local_reads_back_until_its_scope_ends() {
    in_child!(
        "a_value_cached_in_a_thread_local_reads_back_until_its_scope_ends",
        || {
            thread::spawn(|| {
                Runtime::scope(|_| {
                    CACHED.with(|c| {
                        *c.borrow_mut() =
                            Some(Value::<Vector<I64>>::try_from([1i64, 2, 3]).unwrap());
                    });
                    let others: Vec<_> = (0..64i64)
                        .map(|i| Value::<Vector<I64>>::try_from([i; 3]).unwrap())
                        .collect();
                    CACHED.with(|c| {
                        let c = c.borrow();
                        assert_eq!(
                            c.as_ref().unwrap().iter().map(I64::get).collect::<Vec<_>>(),
                            [Some(1), Some(2), Some(3)]
                        );
                    });
                    drop(others);
                    Ok(())
                })
                .unwrap();
                // The cache is dropped when this thread exits.
            })
            .join()
            .unwrap();
            let next = Runtime::scope(|_| {
                let mine = Value::<Vector<I64>>::try_from([7i64, 8, 9])?;
                Ok((
                    mine.ref_count(),
                    mine.iter().filter_map(I64::get).collect::<Vec<_>>(),
                ))
            });
            assert_eq!(next.unwrap(), (1, vec![7, 8, 9]));
        },
    );
}

#[test]
fn a_value_cached_in_one_scope_is_gone_in_the_next() {
    in_child!("a_value_cached_in_one_scope_is_gone_in_the_next", || {
        Runtime::scope(|_| {
            CACHED.with(|c| {
                *c.borrow_mut() = Some(Value::<Vector<I64>>::try_from([1i64, 2, 3]).unwrap());
            });
            Ok(())
        })
        .unwrap();
        Runtime::scope(|_| {
            let mine = Value::<Vector<I64>>::try_from([7i64, 8, 9])?;
            let stale = CACHED.with(|c| c.borrow_mut().take());
            assert!(
                stale.is_none(),
                "the cache still holds a value of the previous runtime"
            );
            drop(stale);
            assert_eq!(mine.ref_count(), 1);
            assert_eq!(
                mine.iter().map(I64::get).collect::<Vec<_>>(),
                [Some(7), Some(8), Some(9)]
            );
            Ok(())
        })
        .unwrap();
    });
}

#[test]
fn a_close_hook_can_keep_its_argument_in_a_thread_local() {
    in_child!(
        "a_close_hook_can_keep_its_argument_in_a_thread_local",
        || {
            let peer = silent_peer();
            thread::spawn(move || {
                Runtime::scope(|rt| {
                    // Still open when the closure returns, so teardown closes it.
                    std::mem::forget(hooked_client(rt, peer)?);
                    Ok(())
                })
                .unwrap();
            })
            .join()
            .unwrap();
            assert_eq!(CLOSES.load(Ordering::SeqCst), 1, "the close hook ran once");
            assert_eq!(KEPT_SUM.load(Ordering::SeqCst), HOOK_ARG_SUM);
            assert!(KEPT_ON_RUNTIME_THREAD.load(Ordering::SeqCst));
            assert_eq!(
                Runtime::scope(|rt| i64::try_from(&rt.eval("(+ 1 1)")?)).unwrap(),
                2
            );
        },
    );
}

/// What the close hook's sends in
/// [`a_close_hook_that_sends_on_its_own_connection_returns`] answered, as
/// text, one per connection closed.
static HOOK_ANSWERS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Records its argument in [`HOOK_ANSWERS`].
struct Answered;

impl UnaryFn for Answered {
    fn call(_rt: &Runtime, answer: Value) -> rayforce::Result<Value> {
        HOOK_ANSWERS.lock().unwrap().push(answer.to_string());
        Ok(Value::null())
    }
}

/// A Rayfall close hook that sends synchronously on its own closing
/// connection, with no time limit, returns with an `io` error. It crashed
/// the process once (RayforceDB/rayforce#2365), and a silent peer then held
/// up a close this side began: here the peer hangs up, `.ipc.close` closes
/// the connection to a silent one, and teardown closes another.
#[test]
fn a_close_hook_that_sends_on_its_own_connection_returns() {
    in_child!(
        "a_close_hook_that_sends_on_its_own_connection_returns",
        || {
            let hangs_up = ipc::handshake_peer(drop);
            let silent = silent_peer();
            Runtime::scope(|rt| {
                let poll = rt.poll()?;
                set_close_hook::<Answered>(
                    rt,
                    "answered",
                    "(try (.ipc.send h \"(+ 1 1)\") (fn [e] (at e 'msg)))",
                )?;
                rt.eval(&format!("(set hung (.ipc.open \"127.0.0.1:{hangs_up}\"))"))?;
                assert!(
                    support::pump_until_holds(&poll, || {
                        !HOOK_ANSWERS.lock().unwrap().is_empty()
                    }),
                    "the peer hung up, and the hook did not run"
                );
                rt.eval(&format!("(.ipc.close (.ipc.open \"127.0.0.1:{silent}\"))"))?;
                // Still open when the closure returns, so teardown closes it.
                rt.eval(&format!("(set kept (.ipc.open \"127.0.0.1:{silent}\"))"))?;
                Ok(())
            })
            .unwrap();
            assert_eq!(
                *HOOK_ANSWERS.lock().unwrap(),
                [
                    r#""connection closed""#,
                    r#""connection closing""#,
                    r#""connection closing""#,
                ]
            );
            assert_eq!(
                Runtime::scope(|rt| i64::try_from(&rt.eval("(+ 1 1)")?)).unwrap(),
                2
            );
        },
    );
}

#[test]
fn a_panic_in_the_closure_closes_its_connections_and_propagates() {
    in_child!(
        "a_panic_in_the_closure_closes_its_connections_and_propagates",
        || {
            let peer = silent_peer();
            let caught = thread::spawn(move || {
                std::panic::catch_unwind(|| {
                    Runtime::scope(|rt| -> rayforce::Result<()> {
                        std::mem::forget(hooked_client(rt, peer)?);
                        panic!("deliberate");
                    })
                })
                .map(drop)
            })
            .join()
            .unwrap();
            let payload = caught.expect_err("the panic propagates");
            assert_eq!(panic_message(&*payload), "deliberate");
            assert_eq!(CLOSES.load(Ordering::SeqCst), 1, "the close hook ran once");
            assert_eq!(KEPT_SUM.load(Ordering::SeqCst), HOOK_ARG_SUM);
            assert_eq!(
                Runtime::scope(|rt| i64::try_from(&rt.eval("(+ 2 2)")?)).unwrap(),
                4
            );
        },
    );
}

#[test]
fn the_next_scope_starts_on_another_thread_as_soon_as_one_returns() {
    for i in 0..200 {
        let here = Runtime::scope(|rt| i64::try_from(&rt.eval("(+ 1 1)")?));
        assert_eq!(here.unwrap(), 2, "round {i}, this thread");
        let there = thread::spawn(|| Runtime::scope(|rt| i64::try_from(&rt.eval("(+ 2 2)")?)))
            .join()
            .unwrap();
        assert_eq!(there.unwrap(), 4, "round {i}, another thread");
    }
}

/// What [`LateLoop`]'s destructor saw, each line a check and whether it held.
static LATE_CALLS: Mutex<Vec<(&'static str, bool)>> = Mutex::new(Vec::new());

/// Whether `result` is the refusal of a closed loop, naming `api`.
fn refused_by<T>(result: &rayforce::Result<T>, api: &str) -> bool {
    result.as_ref().is_err_and(|e| {
        e.code() == ErrorCode::Other
            && e.to_string().starts_with(&format!("error: {api}"))
            && e.to_string().contains("event loop is closed")
    })
}

/// Event-loop handles kept past the closure, in a `thread_local!`.
struct LateLoop {
    poll: Poll,
    client: Option<rayforce::ipc::Connection>,
    server: Option<rayforce::ipc::Server>,
}

impl Drop for LateLoop {
    fn drop(&mut self) {
        let client = self.client.take().unwrap();
        let server = self.server.take().unwrap();
        let seen = vec![
            ("the poll is not current", !self.poll.is_current()),
            (
                "the poll prints closed",
                format!("{:?}", self.poll) == "Poll { open: false, .. }",
            ),
            (
                "run_for fails, naming itself",
                refused_by(
                    &self.poll.run_for(Duration::from_millis(1)),
                    "Poll::run_for",
                ),
            ),
            (
                "q serve fails, naming itself",
                refused_by(
                    &self.poll.q().serve(
                        ("127.0.0.1", free_port(LIFECYCLE_PORTS)),
                        &rayforce::q::ServeOptions::default(),
                    ),
                    "q::Wire::serve",
                ),
            ),
            (
                "ipc serve fails, naming itself",
                refused_by(
                    &self
                        .poll
                        .ipc()
                        .serve("127.0.0.1:0", &rayforce::ipc::ServeOptions::default()),
                    "ipc::Wire::serve",
                ),
            ),
            (
                "a send on the kept client fails, naming it",
                refused_by(
                    &client.execute_timeout("1", Duration::from_secs(1)),
                    "ipc::Connection",
                ),
            ),
            (
                "closing the server fails, naming it",
                refused_by(&server.close(), "ipc::Server::close"),
            ),
            ("values still build", support::runtime_on_this_thread()),
        ];
        drop(client);
        LATE_CALLS.lock().unwrap().extend(seen);
    }
}

thread_local! {
    static LATE_LOOP: RefCell<Option<LateLoop>> = const { RefCell::new(None) };
}

#[test]
fn a_poll_and_a_client_kept_past_their_loop_refuse_to_touch_it() {
    in_child!(
        "a_poll_and_a_client_kept_past_their_loop_refuse_to_touch_it",
        || {
            let peer = silent_peer();
            thread::spawn(move || {
                Runtime::scope(|rt| {
                    let late = LateLoop {
                        poll: rt.poll()?,
                        client: Some(rayforce::ipc::Connection::connect(
                            rt,
                            &format!("127.0.0.1:{peer}"),
                            &rayforce::ipc::ConnectOptions::default(),
                        )?),
                        server: Some(
                            rt.poll()?
                                .ipc()
                                .serve("127.0.0.1:0", &rayforce::ipc::ServeOptions::default())?,
                        ),
                    };
                    LATE_LOOP.with(|l| *l.borrow_mut() = Some(late));
                    Ok(())
                })
                .unwrap();
            })
            .join()
            .unwrap();
            let seen = LATE_CALLS.lock().unwrap();
            assert_eq!(seen.len(), 8, "the kept handles were dropped: {seen:?}");
            let failed: Vec<_> = seen.iter().filter(|(_, held)| !held).collect();
            assert!(failed.is_empty(), "checks that did not hold: {failed:?}");
            assert_eq!(
                Runtime::scope(|rt| i64::try_from(&rt.eval("1")?)).unwrap(),
                1
            );
        },
    );
}

/// The panic `f` raised on a thread with no runtime.
fn refusal_off_the_runtime<T: Send + 'static>(f: fn() -> T) -> String {
    let payload = thread::spawn(f)
        .join()
        .err()
        .expect("refused rather than run");
    panic_message(&*payload).to_owned()
}

#[test]
fn serialize_and_frame_len_need_the_runtimes_thread() {
    assert!(!support::runtime_on_this_thread());
    for (what, refusal) in [
        (
            "serialize",
            refusal_off_the_runtime(|| Value::null().serialize().map(drop).ok()),
        ),
        (
            "frame_len",
            refusal_off_the_runtime(|| Value::null().frame_len().ok()),
        ),
    ] {
        assert!(
            refusal.contains(what) && refusal.contains("requires a live Runtime"),
            "{what}: {refusal}"
        );
    }
}

/// The null singleton is the one value made with no runtime, and printing it
/// asks nothing of the core.
#[test]
fn the_null_singleton_prints_with_no_runtime() {
    assert!(!support::runtime_on_this_thread());
    let printed = thread::spawn(|| (Value::null().to_string(), format!("{:?}", Value::null())))
        .join()
        .expect("printing the null singleton does not panic");
    assert_eq!(
        printed,
        ("null".to_owned(), "Value(null, \"null\")".to_owned())
    );
}

#[test]
fn a_forgotten_ipc_server_does_not_block_serving_in_a_later_scope() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        std::mem::forget(
            poll.ipc()
                .serve("127.0.0.1:0", &rayforce::ipc::ServeOptions::default())?,
        );
        Ok(())
    })
    .unwrap();
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let port = free_port(LIFECYCLE_PORTS);
        let _server = poll
            .ipc()
            .serve(("127.0.0.1", port), &rayforce::ipc::ServeOptions::default())?;
        let answer = with_client(&poll, move || ipc::ask(port, "(+ 1 2)"));
        assert_eq!(answer, Reply::Long(3));
        Ok(())
    })
    .unwrap();
}

/// The threads this process runs. Only Linux and macOS say, so the test that
/// counts them is built there alone.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn thread_count() -> usize {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task")
            .expect("procfs lists this process's threads")
            .count()
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: plain data, for which all zeroes is a valid value.
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_taskinfo>()).unwrap();
        let pid = libc::c_int::try_from(std::process::id()).unwrap();
        // SAFETY: a pointer to a live `proc_taskinfo` and its size.
        let n = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size)
        };
        assert_eq!(n, size, "proc_pidinfo describes this process");
        usize::try_from(info.pti_threadnum).unwrap()
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn a_forgotten_ipc_servers_watcher_ends_with_its_scope() {
    in_child!(
        "a_forgotten_ipc_servers_watcher_ends_with_its_scope",
        || {
            let before = thread_count();
            Runtime::scope(|rt| {
                let poll = rt.poll()?;
                std::mem::forget(
                    poll.ipc()
                        .serve("127.0.0.1:0", &rayforce::ipc::ServeOptions::default())?,
                );
                Ok(())
            })
            .unwrap();
            // The scope's own thread has been joined, but the OS may count it a
            // moment longer.
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while thread_count() > before && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(thread_count(), before, "a thread outlived the scope");
        },
    );
}

/// What each sending call on [`LateSub`]'s subscription gave, once its
/// destructor ran, beside the name its refusal should carry.
static LATE_SUB_SENDS: Mutex<Vec<(&'static str, rayforce::Result<()>)>> = Mutex::new(Vec::new());

/// A subscription kept past the closure, that sends from its destructor.
struct LateSub(Subscription);

impl Drop for LateSub {
    fn drop(&mut self) {
        let execute = self.0.execute("1+1").map(drop);
        let send = self.0.send(string("1+1")).map(drop);
        *LATE_SUB_SENDS.lock().unwrap() = vec![
            ("Subscription::execute", execute),
            ("Subscription::send", send),
        ];
    }
}

thread_local! {
    static SUBSCRIPTION: RefCell<Option<LateSub>> = const { RefCell::new(None) };
}

#[test]
fn a_subscription_kept_in_a_thread_local_does_not_abort_at_thread_exit() {
    in_child!(
        "a_subscription_kept_in_a_thread_local_does_not_abort_at_thread_exit",
        || {
            let peer = silent_q_peer();
            thread::spawn(move || {
                Runtime::scope(|rt| {
                    // Touched before the attach, so its destructor runs after
                    // those of anything the attach touches first.
                    SUBSCRIPTION.with(|s| assert!(s.borrow().is_none()));
                    let sub = q::Connection::connect(
                        rt,
                        &format!("127.0.0.1:{peer}"),
                        &q::ConnectOptions::default(),
                    )?
                    .attach(&rt.poll()?)?;
                    assert!(sub.is_alive());
                    SUBSCRIPTION.with(|s| *s.borrow_mut() = Some(LateSub(sub)));
                    Ok(())
                })
                .unwrap();
            })
            .join()
            .unwrap();
            let sent = std::mem::take(&mut *LATE_SUB_SENDS.lock().unwrap());
            assert!(!sent.is_empty(), "the kept subscription was dropped");
            // The loop closed before the thread-locals dropped, and `is_alive`
            // asks it too, so it reads false there: only asking the loop first
            // gives this refusal rather than a gone connection's.
            for (api, result) in sent {
                assert!(refused_by(&result, api), "{api}: {result:?}");
            }
            assert_eq!(
                Runtime::scope(|rt| i64::try_from(&rt.eval("1")?)).unwrap(),
                1
            );
        },
    );
}

#[test]
fn process_exit_inside_a_scope_exits_without_teardown() {
    let Some(out) = in_child!("process_exit_inside_a_scope_exits_without_teardown", || {
        let peer = silent_peer();
        let _ = Runtime::scope(|rt| -> rayforce::Result<()> {
            CACHED.with(|c| {
                *c.borrow_mut() = Some(Value::<Vector<I64>>::try_from([1i64, 2, 3]).unwrap());
            });
            std::mem::forget(hooked_client(rt, peer)?);
            println!("exiting from inside the scope");
            std::process::exit(0);
        });
    }) else {
        return;
    };
    assert!(out.contains("exiting from inside the scope"), "{out}");
    assert!(
        !out.contains("test result"),
        "the test ran to its end:\n{out}"
    );
}

/// A close hook that ends the process, as a fatal-error handler might.
struct ExitOnClose;

impl UnaryFn for ExitOnClose {
    fn call(_rt: &Runtime, _: Value) -> rayforce::Result<Value> {
        // SAFETY: registers a plain `extern "C" fn` that takes nothing.
        unsafe { libc::atexit(report_runtime_at_exit) };
        println!("exiting from a close hook");
        std::process::exit(0);
    }
}

/// Runs inside `exit`, after the exiting thread's thread-locals are dropped,
/// so it sees whether dropping the runtime tore it down. Written with
/// `write(2)`, as `exit` is already under way.
extern "C" fn report_runtime_at_exit() {
    let line = format!(
        "runtime still live at exit: {}\n",
        support::runtime_on_this_thread()
    );
    // SAFETY: a valid buffer and its length.
    unsafe { libc::write(1, line.as_ptr().cast(), line.len()) };
}

#[test]
fn process_exit_from_a_close_hook_exits_without_teardown() {
    let Some(out) = in_child!(
        "process_exit_from_a_close_hook_exits_without_teardown",
        || {
            let peer = silent_peer();
            let _ = Runtime::scope(|rt| {
                CACHED.with(|c| {
                    *c.borrow_mut() = Some(Value::<Vector<I64>>::try_from([1i64, 2, 3]).unwrap());
                });
                set_close_hook::<ExitOnClose>(rt, "exitonclose", "h")?;
                // Closed by teardown, so the hook runs while the loop is
                // being destroyed.
                std::mem::forget(rayforce::ipc::Connection::connect(
                    rt,
                    &format!("127.0.0.1:{peer}"),
                    &rayforce::ipc::ConnectOptions::default(),
                )?);
                Ok(())
            });
        },
    ) else {
        return;
    };
    assert!(out.contains("exiting from a close hook"), "{out}");
    assert!(
        !out.contains("test result"),
        "the test ran to its end:\n{out}"
    );
    // The hook ran inside the loop's destroy, so the runtime must not be
    // torn down under it.
    assert!(
        out.contains("runtime still live at exit: true"),
        "the runtime was torn down inside exit:\n{out}"
    );
}

/// The process stack limit, the one that sizes the main thread, unless it is
/// unlimited.
fn stack_limit() -> Option<usize> {
    let limit = stack_rlimit();
    if limit.rlim_cur == libc::RLIM_INFINITY {
        return None;
    }
    usize::try_from(limit.rlim_cur).ok()
}

fn stack_rlimit() -> libc::rlimit {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: a valid resource and a pointer to a live `rlimit`.
    let rc = unsafe { libc::getrlimit(libc::RLIMIT_STACK, &raw mut limit) };
    assert_eq!(rc, 0);
    limit
}

/// Set the soft stack limit, within the hard one, for the scopes this
/// process starts from here on. macOS caps the hard limit at 64 MiB, so there
/// a soft limit past that, unlimited included, fails.
fn set_stack_limit(soft: libc::rlim_t) -> std::io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: soft,
        ..stack_rlimit()
    };
    // SAFETY: a valid resource and a pointer to a live `rlimit`.
    if unsafe { libc::setrlimit(libc::RLIMIT_STACK, &raw const limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Raise the soft stack limit, within the hard one, for the scopes this
/// process starts from here on, and say whether it did. A refused raise fails
/// the test on Linux under GitHub Actions. Elsewhere it prints "skipped" and
/// the test passes. Both callers are ignored on macOS, whose hard limit of
/// 64 MiB refuses the raises they ask for.
fn raise_stack_limit(soft: libc::rlim_t) -> bool {
    let Err(why) = set_stack_limit(soft) else {
        return true;
    };
    let hard = match stack_rlimit().rlim_max {
        libc::RLIM_INFINITY => String::new(),
        max => format!(", its hard limit is {max} bytes"),
    };
    assert!(
        !(cfg!(target_os = "linux") && std::env::var_os("GITHUB_ACTIONS").is_some()),
        "the runner's hard stack limit must be unlimited for this test to run{hard}: {why}"
    );
    println!("skipped: the stack limit cannot be raised{hard}: {why}");
    false
}

const FRAME: usize = 16 * 1024;
const MIB: usize = 1024 * 1024;

/// The most stack a scope's thread takes from the stack limit: the value of
/// `runtime::MAX_SCOPE_STACK`, which is private. A test recursing as deep as
/// the scope's stack allows stays under it, or it overflows and aborts.
const MAX_SCOPE_STACK: usize = 1024 * MIB;

/// Recurse `depth` frames of at least [`FRAME`] bytes each.
#[inline(never)]
fn recurse(depth: usize) -> usize {
    let mut frame = [0u8; FRAME];
    std::hint::black_box(&mut frame);
    if depth == 0 {
        return usize::from(frame[0]);
    }
    recurse(depth - 1) + 1 + usize::from(frame[depth % FRAME])
}

/// Recurse `depth` frames on a scope's thread, and assert it got to the end.
fn assert_scope_recurses(depth: usize) {
    assert_eq!(Runtime::scope(|_| Ok(recurse(depth))).unwrap(), depth);
}

/// The stack limit a test recurses past, with `RUST_MIN_STACK` at twice it.
/// Unlimited, 8 MiB stands in for it, since `RUST_MIN_STACK` sizes the
/// scope's thread there too. `None`, and the test skipped, past 64 MiB.
fn stack_limit_to_recurse_past() -> Option<usize> {
    let limit = stack_limit().unwrap_or(8 * MIB);
    if limit > 64 * MIB {
        println!("skipped: a stack limit of {limit} bytes is too deep to recurse past");
        return None;
    }
    Some(limit)
}

#[test]
fn a_scope_recurses_as_deep_as_the_main_thread() {
    // Unlimited, the scope's thread gets Rust's default stack, so there is no
    // main-thread depth to compare with.
    let Some(limit) = stack_limit() else {
        return;
    };
    in_child!("a_scope_recurses_as_deep_as_the_main_thread", || {
        assert_scope_recurses(limit.min(MAX_SCOPE_STACK) / 2 / FRAME);
    });
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS caps the hard stack limit at 64 MiB, so the soft one cannot be lifted"
)]
fn a_scope_runs_under_an_unlimited_stack_limit() {
    in_child!("a_scope_runs_under_an_unlimited_stack_limit", || {
        if !raise_stack_limit(libc::RLIM_INFINITY) {
            return;
        }
        // Inside Rust's default 2 MiB thread stack.
        assert_scope_recurses(MIB / FRAME);
    });
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS caps the hard stack limit at 64 MiB, so the soft one cannot be lifted"
)]
fn a_scope_runs_under_a_stack_limit_past_the_address_space() {
    in_child!(
        "a_scope_runs_under_a_stack_limit_past_the_address_space",
        || {
            // 256 TiB, more than a 64-bit process can map, so a thread asking
            // for that stack would not start.
            if !raise_stack_limit(1 << 48) {
                return;
            }
            assert_scope_recurses(MIB / FRAME);
        },
    );
}

#[test]
fn rust_min_stack_sizes_a_scope_past_the_stack_limit() {
    // The child inherits this limit.
    let Some(limit) = stack_limit_to_recurse_past() else {
        return;
    };
    let min_stack = (2 * limit).to_string();
    in_child_with_env!(
        "rust_min_stack_sizes_a_scope_past_the_stack_limit",
        &[("RUST_MIN_STACK", &min_stack)],
        || assert_scope_recurses(limit / 2 * 3 / FRAME),
    );
}

/// The stack size the calling thread was started with.
fn thread_stack_size() -> usize {
    #[cfg(target_os = "macos")]
    // SAFETY: takes nothing; answers the calling thread's own handle.
    let me = unsafe { libc::pthread_self() };
    #[cfg(target_os = "macos")]
    // SAFETY: `me` is the calling thread, alive for the call.
    let size = unsafe { libc::pthread_get_stacksize_np(me) };
    #[cfg(target_os = "linux")]
    let size = {
        let mut attr = std::mem::MaybeUninit::uninit();
        let mut size = 0;
        // SAFETY: takes nothing; answers the calling thread's own handle.
        let me = unsafe { libc::pthread_self() };
        // SAFETY: `me` is the calling thread, and `attr` a place the call
        // initialises.
        let rc = unsafe { libc::pthread_getattr_np(me, attr.as_mut_ptr()) };
        assert_eq!(rc, 0);
        // SAFETY: `attr` was initialised by the call above, which succeeded.
        let rc = unsafe { libc::pthread_attr_getstacksize(attr.as_ptr(), &raw mut size) };
        assert_eq!(rc, 0);
        // SAFETY: initialised above, and destroyed once, after its last read.
        unsafe { libc::pthread_attr_destroy(attr.as_mut_ptr()) };
        size
    };
    size
}

#[test]
fn rust_min_stack_sizes_a_scope_below_the_stack_limit() {
    const LIMIT: usize = 8 * MIB;
    // glibc gives a smaller request a larger stack, 230080 bytes for 64 KiB
    // on aarch64, so the size stays above that floor.
    const MIN_STACK: usize = MIB;
    in_child_with_env!(
        "rust_min_stack_sizes_a_scope_below_the_stack_limit",
        &[("RUST_MIN_STACK", &MIN_STACK.to_string())],
        || {
            // A limit of at least LIMIT, so the stack it gives is far from
            // RUST_MIN_STACK's. An unlimited or smaller one is set to LIMIT; a
            // larger one stays, as macOS refuses to lower it. Every scope
            // reads the limit afresh.
            let limit = match stack_limit() {
                Some(limit) if limit >= LIMIT => limit,
                _ => {
                    if let Err(why) = set_stack_limit(LIMIT.try_into().unwrap()) {
                        panic!("cannot set the stack limit to {LIMIT} bytes: {why}");
                    }
                    LIMIT
                }
            };
            let size = Runtime::scope(|_| Ok(thread_stack_size())).unwrap();
            // glibc gives the size asked for, macOS 12 to 14 KiB more.
            assert!(
                (MIN_STACK..MIN_STACK + 64 * 1024).contains(&size),
                "the scope's stack is {size} bytes, not RUST_MIN_STACK's \
                 {MIN_STACK}; the stack limit is {limit}"
            );
        },
    );
}

#[test]
fn a_rust_min_stack_that_is_not_a_number_leaves_the_scope_the_stack_limit() {
    let Some(limit) = stack_limit() else {
        return;
    };
    in_child_with_env!(
        "a_rust_min_stack_that_is_not_a_number_leaves_the_scope_the_stack_limit",
        &[("RUST_MIN_STACK", "8M")],
        || assert_scope_recurses(limit.min(MAX_SCOPE_STACK) / 2 / FRAME),
    );
}

#[test]
fn rust_min_stack_set_after_a_thread_has_started_sizes_the_scope() {
    let Some(limit) = stack_limit_to_recurse_past() else {
        return;
    };
    in_child!(
        "rust_min_stack_set_after_a_thread_has_started_sizes_the_scope",
        || {
            // std reads RUST_MIN_STACK at its first default-size spawn and
            // keeps that value for the life of the process.
            thread::spawn(|| {}).join().unwrap();
            std::env::set_var("RUST_MIN_STACK", (2 * limit).to_string());
            assert_scope_recurses(limit / 2 * 3 / FRAME);
        },
    );
}

thread_local! {
    /// The client [`SendOnClose`] sends on, its own connection's.
    static HOOK_CLIENT: RefCell<Option<rayforce::ipc::Connection>> = const { RefCell::new(None) };
}

/// What the send from [`SendOnClose`] returned, once it ran.
static HOOK_SEND: Mutex<Option<Result<(), String>>> = Mutex::new(None);

/// What the connects from [`SendOnClose`] returned: one to a valid address,
/// then one to a host holding a NUL.
static HOOK_CONNECT: Mutex<Vec<rayforce::Result<()>>> = Mutex::new(Vec::new());

/// A close hook that sends on the kept client whose connection is closing,
/// as a hook saying goodbye to the server might, then tries to connect again.
struct SendOnClose;

impl UnaryFn for SendOnClose {
    fn call(rt: &Runtime, _: Value) -> rayforce::Result<Value> {
        let sent = HOOK_CLIENT.with(|c| {
            let c = c.borrow();
            let client = c.as_ref().expect("the client is kept");
            client.execute_timeout("1", Duration::from_millis(50))
        });
        *HOOK_SEND.lock().unwrap() = Some(sent.map(drop).map_err(|e| e.to_string()));
        let connects = ["127.0.0.1:1", "127.0.0.1\0:1"].map(|addr| {
            rayforce::ipc::Connection::connect(rt, addr, &rayforce::ipc::ConnectOptions::default())
                .map(drop)
        });
        HOOK_CONNECT.lock().unwrap().extend(connects);
        Ok(Value::null())
    }
}

#[test]
fn a_close_hook_cannot_send_on_a_kept_client_while_the_loop_closes() {
    in_child!(
        "a_close_hook_cannot_send_on_a_kept_client_while_the_loop_closes",
        || {
            let peer = silent_peer();
            Runtime::scope(|rt| {
                set_close_hook::<SendOnClose>(rt, "sendonclose", "h")?;
                let client = rayforce::ipc::Connection::connect(
                    rt,
                    &format!("127.0.0.1:{peer}"),
                    &rayforce::ipc::ConnectOptions::default(),
                )?;
                HOOK_CLIENT.with(|c| *c.borrow_mut() = Some(client));
                Ok(())
            })
            .unwrap();
            let sent = HOOK_SEND
                .lock()
                .unwrap()
                .take()
                .expect("the close hook ran");
            let refusal = sent.expect_err("the send was refused");
            assert!(refusal.contains("event loop is closed"), "{refusal}");
            let connects = HOOK_CONNECT.lock().unwrap();
            assert!(
                refused_by(&connects[0], "ipc::Connection::connect"),
                "a connect is refused, naming itself: {connects:?}"
            );
            assert!(
                connects[1]
                    .as_ref()
                    .is_err_and(|e| e.code() == ErrorCode::Domain && e.to_string().contains("NUL")),
                "a connect checks its arguments first: {connects:?}"
            );
            assert_eq!(
                Runtime::scope(|rt| i64::try_from(&rt.eval("1")?)).unwrap(),
                1
            );
        },
    );
}
