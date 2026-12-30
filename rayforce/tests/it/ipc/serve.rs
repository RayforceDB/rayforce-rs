//! `poll.ipc().serve`: Rayforce's own IPC served from an embedding, each request
//! stopped when it runs past the budget or its client leaves, and each one's
//! end handed back whole.
//!
//! The server runs on the test thread; clients are raw sockets on helper
//! threads, for the reason `support::ipc` gives.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use crate::support;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rayforce::env::UnaryFn;
use rayforce::ipc::{By, Ended, RequestEnd};
use rayforce::{ErrorCode, Poll, Runtime, Value};
use support::ipc::{self, Reply};
use support::serve::{
    assert_nested_cancelled, request_in_a_sync_send, request_nesting,
    until_the_nested_request_waits, Sleep, ASKED,
};
use support::wire::{char_vec, frame, long_atom, read_frame, RESPONSE, SYNC};
use support::{
    free_port, install_recording_sync_hook, pump_until, with_client, CREATE_SEEN, IPC_SERVE_PORTS,
};

const BUDGET: Duration = Duration::from_secs(10);

/// Five columns of 20 M rows. Copying them forty times takes about 1.5 s on a
/// laptop, which is the stand-in for a query that runs too long. Slower
/// machines only make it longer.
const TABLE: &str = "(set t (table [a b c d e] (list (til 20000000) (til 20000000) \
                     (til 20000000) (til 20000000) (til 20000000))))";

/// Forty selects, each dropping one row so that each one copies the table.
fn slow() -> String {
    let mut q = "t".to_owned();
    for i in 0..40 {
        q = format!("(select {{from: {q} where: (!= a {i})}})");
    }
    format!("(count {q})")
}

/// `slow`'s stand-in for an expression payload: thirty sorts and a distinct
/// over 20 M rows, every one of them deferred. Its value from `ray_eval` is a
/// lazy chain, so all of the work is in forcing it. A single sort already
/// outlasts a watcher tick; the rest is margin for a faster host.
fn lazy() -> String {
    let mut q = "v".to_owned();
    for i in 0..30 {
        q = format!("({} {q})", if i % 2 == 0 { "asc" } else { "desc" });
    }
    format!("(count (distinct {q}))")
}

/// How long a test lets a slow request get going before it acts on it.
const SETTLE: Duration = Duration::from_millis(200);

/// A budget every request stopped by one here runs far past: the watcher
/// finds it spent at its first or second tick, 10 ms apart, however fast the
/// host.
const SPENT: Duration = Duration::from_millis(1);

/// Room for every end a test here makes.
const LOG: usize = 64;

/// The default options with the request log on.
fn logged() -> rayforce::ipc::ServeOptions {
    rayforce::ipc::ServeOptions::default().request_log(LOG)
}

fn ended(ends: &[RequestEnd]) -> Vec<Ended> {
    ends.iter().map(|e| e.ended).collect()
}

/// Serve IPC on `poll` with the [`SPENT`] budget.
fn serve_spent(poll: &Poll) -> rayforce::Result<rayforce::ipc::Server> {
    poll.ipc().serve("127.0.0.1:0", &logged().budget(SPENT))
}

/// The request `send` puts on the wire, served on `poll` with a budget, is
/// answered `cancel` and ends cancelled by that budget.
#[track_caller]
fn assert_cancelled_by_budget(
    poll: &Poll,
    send: impl FnOnce(&mut TcpStream) + Send + 'static,
) -> rayforce::Result<()> {
    let opts = logged().budget(SPENT);
    assert_cancelled_by_budget_with(poll, &opts, send)
}

/// [`assert_cancelled_by_budget`], served with `opts`, whose budget is
/// [`SPENT`].
#[track_caller]
fn assert_cancelled_by_budget_with(
    poll: &Poll,
    opts: &rayforce::ipc::ServeOptions,
    send: impl FnOnce(&mut TcpStream) + Send + 'static,
) -> rayforce::Result<()> {
    let ipc = poll.ipc().serve("127.0.0.1:0", opts)?;
    let port = ipc.local_addr().port();
    let reply = with_client(poll, move || {
        let mut sock = ipc::connect(port);
        send(&mut sock);
        ipc::reply(&mut sock)
    });
    assert_eq!(reply, Reply::Error("cancel".into()));

    let ends = ipc.drain();
    assert_eq!(ended(&ends), [Ended::Cancelled(By::Budget)]);
    assert!(
        ends[0].duration >= SPENT,
        "measured from the request's start: {:?}",
        ends[0].duration
    );
    Ok(())
}

/// An embedder builds the end its own code reads, for a test of that code:
/// no server, no runtime. A failed end reads its message back as the error.
#[test]
fn an_embedder_builds_a_request_end() {
    let answered = RequestEnd::new("(+ 1 2)", Duration::from_millis(3), Ended::Answered);
    assert_eq!(answered.text, "(+ 1 2)");
    assert_eq!(answered.duration, Duration::from_millis(3));
    assert_eq!(answered.ended, Ended::Answered);
    assert!(answered.error().is_none());

    let failed = RequestEnd::new("(+ 1 x)", Duration::ZERO, Ended::Failed(ErrorCode::Name))
        .with_message("x");
    let err = failed.error().unwrap();
    assert_eq!(err.code(), ErrorCode::Name);
    assert_eq!(err.to_string(), "name: x");
}

/// The request log is off unless asked for: a served request leaves no end,
/// and none is counted as dropped.
#[test]
fn the_request_log_is_off_by_default() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll
            .ipc()
            .serve("127.0.0.1:0", &rayforce::ipc::ServeOptions::default())?;
        let port = ipc.local_addr().port();
        let reply = with_client(&poll, move || ipc::ask(port, "(+ 1 2)"));
        assert_eq!(reply, Reply::Long(3));
        assert!(ipc.drain().is_empty(), "no end is kept with the log off");
        assert_eq!(ipc.dropped(), 0);
        Ok(())
    })
    .unwrap();
}

/// A log of `cap` keeps the last `cap` ends; each one pushed out is counted,
/// and the count runs on across drains.
#[test]
fn the_request_log_keeps_the_last_ends_and_counts_the_dropped() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let opts = rayforce::ipc::ServeOptions::default().request_log(2);
        let ipc = poll.ipc().serve("127.0.0.1:0", &opts)?;
        let port = ipc.local_addr().port();
        let ask_three = |from: i64| {
            with_client(&poll, move || {
                for n in from..from + 3 {
                    assert_eq!(ipc::ask(port, &format!("(+ {n} 0)")), Reply::Long(n));
                }
            });
        };
        let texts = |ends: Vec<RequestEnd>| ends.into_iter().map(|e| e.text).collect::<Vec<_>>();
        ask_three(1);
        assert_eq!(texts(ipc.drain()), ["(+ 2 0)", "(+ 3 0)"]);
        assert_eq!(ipc.dropped(), 1);
        ask_three(4);
        assert_eq!(texts(ipc.drain()), ["(+ 5 0)", "(+ 6 0)"]);
        assert_eq!(ipc.dropped(), 2, "counted since the server started");
        Ok(())
    })
    .unwrap();
}

/// A failed end carries the error the request ended with, its code and its
/// message; any other end carries none.
#[test]
fn a_failed_end_carries_its_error() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let port = ipc.local_addr().port();
        with_client(&poll, move || {
            assert_eq!(
                ipc::ask(port, "(no_such_name 1)"),
                Reply::Error("name".into())
            );
            assert_eq!(ipc::ask(port, "(+ 1 2)"), Reply::Long(3));
        });
        let ends = ipc.drain();
        assert_eq!(
            ended(&ends),
            [Ended::Failed(ErrorCode::Name), Ended::Answered]
        );
        let err = ends[0].error().expect("a failed end's error");
        assert_eq!(err.code(), ErrorCode::Name);
        assert!(err.to_string().contains("no_such_name"), "{err}");
        assert!(ends[1].error().is_none());
        Ok(())
    })
    .unwrap();
}

/// An ASYNC request's client gets no answer, so its end is the only record
/// of how it failed beside the core's query log, which keeps the code.
#[test]
fn an_async_requests_end_carries_its_error() {
    Runtime::scope(|rt| {
        rt.eval("(.sys.querylog.enable 1)")?;
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let port = ipc.local_addr().port();
        with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send_async(&mut sock, "(no_such_name 1)");
            thread::sleep(Duration::from_millis(100));
        });
        let ends = pump_until(&poll, || Some(ipc.drain()).filter(|ends| !ends.is_empty()));
        let ends = ends.unwrap_or_default();
        assert_eq!(ended(&ends), [Ended::Failed(ErrorCode::Name)]);
        let err = ends[0].error().expect("a failed end's error");
        assert!(err.to_string().contains("no_such_name"), "{err}");
        let logged = rt.eval("(at (.sys.querylog) 'status)")?;
        assert_eq!(logged.to_string(), "[name]");
        Ok(())
    })
    .unwrap();
}

/// The text handed back is the bytes the client sent, UTF-8 or not, where a
/// `String` would have replaced a byte that is not with U+FFFD.
#[test]
fn a_request_is_handed_back_with_its_exact_bytes() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let sent: &[u8] = b"(+ 1 2) ;; \xff";
        assert_eq!(
            with_client(&poll, move || ipc::ask_bytes(port, sent)),
            Reply::Long(3)
        );
        let ends = ipc.drain();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].text.as_bytes(), sent);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_request_is_answered_and_handed_back_whole() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        // Longer than the 256 bytes the core's query log keeps.
        let text = format!(";; {}\n(+ 1 2)", "x".repeat(300));
        let sent = text.clone();
        assert_eq!(
            with_client(&poll, move || ipc::ask(port, &sent)),
            Reply::Long(3)
        );

        let ends = ipc.drain();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].text, text.as_str());
        assert_eq!(ends[0].ended, Ended::Answered);
        assert!(ipc.drain().is_empty(), "an end is handed back once");
        Ok(())
    })
    .unwrap();
}

// A value request's text is its display form uncut: `{}` would cut a
// 200-element vector after 30 elements.
#[test]
fn a_value_request_is_handed_back_whole() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let serialized = rt.eval("(til 200)")?.serialize()?;
        // The reply is the vector itself; only the end is checked here.
        let _reply = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send_serialized(&mut sock, &serialized);
            ipc::reply(&mut sock)
        });

        let ends = ipc.drain();
        assert_eq!(ends.len(), 1);
        let whole = (0..200).map(|i| i.to_string()).collect::<Vec<_>>();
        let whole = format!("[{}]", whole.join(" "));
        assert!(whole.len() > 256, "longer than the core's query log keeps");
        assert_eq!(ends[0].text.to_string_lossy(), whole);
        Ok(())
    })
    .unwrap();
}

// `request_log(4096)` is documented as "as many ends as the core's own
// .sys.querylog keeps"; this ties that number to the core's capacity.
#[test]
fn the_core_query_log_keeps_4096_rows() {
    Runtime::scope(|rt| {
        let capacity = i64::try_from(&rt.eval("(at (.sys.querylog.stats) 'capacity)")?)?;
        assert_eq!(
            capacity, 4096,
            "the core's querylog capacity moved: update `request_log(4096)` and its \
             \"as many ends as .sys.querylog keeps\" in rayforce/src/ipc/serve.rs (the \
             Server, request_log and drain docs), \
             docs/docs/content/documentation/ipc.md and CHANGELOG.md"
        );
        Ok(())
    })
    .unwrap();
}

// The source is the client's bytes: a string literal holding 0xff counts
// three bytes, where decoding it lossily made it five (U+FFFD is three).
#[test]
fn a_request_is_evaluated_from_its_bytes() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let reply = with_client(&poll, move || ipc::ask_bytes(port, b"(count \"a\xffb\")"));
        assert_eq!(reply, Reply::Long(3));
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_error_is_answered_and_handed_back_as_failed() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let reply = with_client(&poll, move || ipc::ask(port, "(no_such_name 1)"));
        assert_eq!(reply, Reply::Error("name".into()));
        assert_eq!(ended(&ipc.drain()), [Ended::Failed(ErrorCode::Name)]);
        Ok(())
    })
    .unwrap();
}

/// A request ends when the guard hands its value over. What the core sends
/// after that is not in the log: here an error for a deferred answer nobody
/// gave, and for a value with no wire form, a handler under a builtin's name.
#[test]
fn an_answer_the_core_replaces_is_still_handed_back_as_answered() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Sleep>("upper")?;
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
        for (request, sent) in [("(.ipc.defer 50)", "limit"), ("upper", "domain")] {
            let port = ipc.local_addr().port();
            let reply = with_client(&poll, move || ipc::ask(port, request));
            assert_eq!(reply, Reply::Error(sent.into()), "{request}");
            assert_eq!(ended(&ipc.drain()), [Ended::Answered], "{request}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_request_past_its_budget_is_cancelled() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = rt.poll()?;
        assert_cancelled_by_budget(&poll, |sock| ipc::send(sock, &slow()))
    })
    .unwrap();
}

/// A payload sent as an expression, not as source text, is evaluated with
/// `ray_eval`, which hands back a lazy chain unforced. The chain is the work:
/// forcing it is what has to run inside the budget, as `ray_eval_str` forces
/// it for source text.
#[test]
fn an_expression_whose_value_is_lazy_is_cancelled_past_its_budget() {
    Runtime::scope(|rt| {
        rt.eval("(set v (rand 20000000 1000000000))")?;
        let expression = rt.eval(&format!("(parse \"{}\")", lazy()))?;
        let serialized = expression.serialize()?;
        let poll = rt.poll()?;
        assert_cancelled_by_budget(&poll, move |sock| ipc::send_serialized(sock, &serialized))
    })
    .unwrap();
}

/// A [`request_in_a_sync_send`] runs past its budget while it waits for the
/// answer, and is cancelled by that budget.
fn ask_past_the_budget() {
    Runtime::scope(|rt| {
        let request = request_in_a_sync_send(rt, ipc::late_peer())?;
        let poll = rt.poll()?;
        assert_cancelled_by_budget(&poll, move |sock| ipc::send(sock, &request))
    })
    .unwrap();
}

/// A sync send the request waits in forwards the budget's cancel to its
/// server. A server that answers anyway must not leave the request running
/// past its budget with no cancel pending.
#[test]
fn a_request_past_its_budget_is_cancelled_once_its_sync_send_returns() {
    ask_past_the_budget();
}

/// The cancel reaches the server of a sync send as one urgent byte. On Linux
/// a second one turns the first into stream data, which breaks the next frame
/// on that connection, so the budget's cancel must not be sent again.
#[test]
fn a_sync_send_forwards_the_budgets_cancel_once() {
    ASKED.store(-1, Ordering::SeqCst);
    ask_past_the_budget();
    assert_eq!(
        ASKED.load(Ordering::SeqCst),
        1,
        "urgent bytes the server got"
    );
}

/// A hang-up cancels the request as the budget does, so it outlasts a sync
/// send the request waits in: the send forwards it to its server, and a
/// server that answers anyway must not leave the request running for a client
/// that is gone.
#[test]
fn a_request_whose_client_hangs_up_during_a_sync_send_is_cancelled() {
    Runtime::scope(|rt| {
        let request = request_in_a_sync_send(rt, ipc::late_peer())?;
        // Well inside the peer's 300 ms, so the request is in the send.
        hang_up_during_a_sync_send(rt, request, || thread::sleep(Duration::from_millis(100)))
    })
    .unwrap();
}

/// As the server module's unit test of a budget's cancel and a nested request
/// (it injects a clock, which `ipc::Wire` keeps crate-private), for the
/// cancel a hang-up raises.
#[test]
fn a_hang_ups_cancel_outlasts_a_request_nested_in_the_sync_send() {
    Runtime::scope(|rt| {
        let request = request_nesting(rt)?;
        hang_up_during_a_sync_send(rt, request, until_the_nested_request_waits)?;
        assert_nested_cancelled(rt);
        Ok(())
    })
    .unwrap();
}

/// The client of a [`request_in_a_sync_send`] hangs up once `hang_up_after`
/// returns, while the request waits in the send, and the request ends
/// cancelled by the hang-up. Runs in the caller's scope.
fn hang_up_during_a_sync_send(
    rt: &Runtime,
    request: String,
    hang_up_after: fn(),
) -> rayforce::Result<()> {
    let poll = rt.poll()?;
    let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
    let port = ipc.local_addr().port();
    with_client(&poll, move || {
        let mut sock = ipc::connect(port);
        ipc::send(&mut sock, &request);
        hang_up_after();
    });
    let ends = pump_until(&poll, || Some(ipc.drain()).filter(|ends| !ends.is_empty()));
    assert_eq!(
        ended(&ends.unwrap_or_default()),
        [Ended::Cancelled(By::Hangup)]
    );
    Ok(())
}

#[test]
fn a_request_whose_client_hangs_up_is_cancelled() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let probe = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send(&mut sock, &slow());
            thread::sleep(SETTLE);
            drop(sock);
            ipc::ask(port, "(+ 1 2)")
        });
        assert_eq!(probe, Reply::Long(3));
        assert_eq!(
            ended(&ipc.drain()),
            [Ended::Cancelled(By::Hangup), Ended::Answered]
        );
        Ok(())
    })
    .unwrap();
}

/// Four 200 ms sleeps on the loop's thread, then 5: 800 ms in all, with a
/// check for a cancel between any two. Needs `test_sleep` bound.
const SLEEPS: &str = "(do (test_sleep 200) (test_sleep 200) (test_sleep 200) (test_sleep 200) 5)";

/// The ends of the [`SLEEPS`] request `client` sends and then leaves, once
/// the first of them is handed back.
fn ends_of_a_request_left_by(
    rt: &Runtime,
    client: impl FnOnce(TcpStream) + Send + 'static,
) -> rayforce::Result<Vec<Ended>> {
    rt.bind_unary::<Sleep>("test_sleep")?;
    let poll = rt.poll()?;
    let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
    let port = ipc.local_addr().port();
    with_client(&poll, move || {
        let mut sock = ipc::connect(port);
        ipc::send(&mut sock, SLEEPS);
        client(sock);
    });
    let ends = pump_until(&poll, || Some(ipc.drain()).filter(|ends| !ends.is_empty()));
    Ok(ended(&ends.unwrap_or_default()))
}

/// A client that aborts resets the connection rather than closing it, which
/// reads as an error, not as the end of the stream. It is gone all the same.
#[test]
fn a_request_whose_client_resets_the_connection_is_cancelled() {
    Runtime::scope(|rt| {
        let ends = ends_of_a_request_left_by(rt, |sock| {
            thread::sleep(Duration::from_millis(100));
            ipc::reset(sock);
        })?;
        assert_eq!(ends.first(), Some(&Ended::Cancelled(By::Hangup)));
        Ok(())
    })
    .unwrap();
}

/// A client may send its next request before the running one is answered,
/// and then hang up. The request it sent waits unread ahead of the hang-up,
/// and must not hide it.
#[test]
fn a_request_whose_client_sends_another_and_hangs_up_is_cancelled() {
    Runtime::scope(|rt| {
        let ends = ends_of_a_request_left_by(rt, |mut sock| {
            ipc::send(&mut sock, "(+ 1 2)");
            thread::sleep(Duration::from_millis(100));
        })?;
        assert_eq!(ends.first(), Some(&Ended::Cancelled(By::Hangup)));
        Ok(())
    })
    .unwrap();
}

/// An ASYNC request has no answer, so a client may send a write that way and
/// hang up at once. The write is its last word, not a request left running
/// for nobody: a hang-up must not cancel it.
#[test]
fn an_async_write_lands_after_its_client_hangs_up() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Sleep>("test_sleep")?;
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let port = ipc.local_addr().port();
        with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send_async(&mut sock, "(do (test_sleep 200) (set written 1))");
            // Inside the write's 200 ms, so the hang-up comes while it runs.
            thread::sleep(Duration::from_millis(50));
        });
        let ends = pump_until(&poll, || Some(ipc.drain()).filter(|ends| !ends.is_empty()));
        assert_eq!(ended(&ends.unwrap_or_default()), [Ended::Answered]);
        assert_eq!(i64::try_from(&rt.eval("written")?)?, 1);
        Ok(())
    })
    .unwrap();
}

/// A client's hang-up does not stop an ASYNC write, but its budget does.
#[test]
fn an_async_write_past_its_budget_is_cancelled() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Sleep>("test_sleep")?;
        let poll = rt.poll()?;
        let ipc = serve_spent(&poll)?;
        let port = ipc.local_addr().port();
        with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            let write = "(do (test_sleep 100) (test_sleep 100) (test_sleep 100) (set written 1))";
            ipc::send_async(&mut sock, write);
            // Past the write's 300 ms, so no hang-up comes while it runs.
            thread::sleep(Duration::from_millis(500));
        });
        let ends = pump_until(&poll, || Some(ipc.drain()).filter(|ends| !ends.is_empty()));
        assert_eq!(
            ended(&ends.unwrap_or_default()),
            [Ended::Cancelled(By::Budget)]
        );
        assert!(rt.eval("written").is_err(), "the write was stopped");
        Ok(())
    })
    .unwrap();
}

/// The hooks are globals, so an embedding may call one itself, from its own
/// eval, a timer or a handler on the Q wire. That is no client's request:
/// nothing budgets it, and nothing reports its end.
#[test]
fn a_hook_called_outside_a_request_runs_unbudgeted() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Sleep>("test_sleep")?;
        let poll = rt.poll()?;
        let ipc = serve_spent(&poll)?;
        let value = rt.eval("(.ipc.on.sync \"(do (test_sleep 100) (test_sleep 100) 5)\")")?;
        assert_eq!(i64::try_from(&value)?, 5);
        assert!(ipc.drain().is_empty(), "no request ended");
        Ok(())
    })
    .unwrap();
}

/// `(test_socket h)`: the socket number of the connection behind IPC handle
/// `h`.
struct SocketOf;

impl UnaryFn for SocketOf {
    fn call(_rt: &Runtime, handle: Value) -> rayforce::Result<Value> {
        // SAFETY: called by the engine on the runtime's thread, with the
        // runtime live; answers the poll it borrows.
        let poll = unsafe { rayforce_sys::ray_runtime_get_poll() };
        // SAFETY: the runtime's own poll, live while the request runs; the
        // core bounds-checks `id` and answers NULL for one it does not hold.
        let selector = unsafe {
            rayforce_sys::unstable::ray_poll_get(poll.cast(), i64::try_from(&handle).unwrap())
        };
        assert!(!selector.is_null(), "the handle has a selector");
        // SAFETY: the poll's selector for a connection that stays open while
        // the request runs, so not freed under this read.
        let fd = unsafe { (*selector).fd };
        Value::try_from(fd)
    }
}

/// A blocking socket with nothing to read, opened before the request so that
/// it holds none of the numbers the request frees.
static SPARE: Mutex<Option<TcpStream>> = Mutex::new(None);

/// [`SPARE`], on the number `test_take` put it on.
static TAKEN: Mutex<Option<OwnedFd>> = Mutex::new(None);

/// `(test_take fd)`: put [`SPARE`] on number `fd`, which must be free, as if
/// it were the next socket the process opened. The kernel hands out the
/// lowest free number, so a socket opened then takes `fd` only when nothing
/// lower is free; `dup2` makes it certain.
struct TakeNumber;

impl UnaryFn for TakeNumber {
    fn call(_rt: &Runtime, fd: Value) -> rayforce::Result<Value> {
        let fd = RawFd::try_from(i64::try_from(&fd).unwrap()).unwrap();
        let spare = SPARE.lock().unwrap().as_ref().unwrap().as_raw_fd();
        // SAFETY: F_GETFD only reads the descriptor's flags.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_eq!(flags, -1, "{fd} is free");
        // SAFETY: `spare` is open, and `fd` is free, so dup2 closes nothing.
        assert_eq!(unsafe { libc::dup2(spare, fd) }, fd);
        // SAFETY: dup2 opened `fd` for this call, and nothing else owns it.
        *TAKEN.lock().unwrap() = Some(unsafe { OwnedFd::from_raw_fd(fd) });
        Ok(Value::null())
    }
}

/// A request may `.ipc.close` its own connection, and the core closes the
/// socket at once. Its number is then free for the next socket the process
/// opens, a blocking one with nothing to read. While the request runs, the
/// watcher's hang-up check reads for the request's client, and must not read
/// that other socket: a blocking read there would hold the loop until data
/// arrived on it.
#[test]
fn a_request_that_closes_its_own_connection_ends_when_it_is_done() {
    /// Far past the request's 100 ms. A loop still stuck at this point is
    /// woken by one byte on the socket that took the request's number.
    const DEADLINE: Duration = Duration::from_secs(3);
    Runtime::scope(|rt| {
        rt.bind_unary::<Sleep>("test_sleep")?;
        rt.bind_unary::<SocketOf>("test_socket")?;
        rt.bind_unary::<TakeNumber>("test_take")?;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        *SPARE.lock().unwrap() = Some(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (mut peer, _) = listener.accept().unwrap();
        let (done, wait) = mpsc::channel::<()>();
        let watchdog = thread::spawn(move || {
            let stuck = wait.recv_timeout(DEADLINE).is_err();
            if stuck {
                peer.write_all(b"x").unwrap();
            }
            stuck
        });

        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let port = ipc.local_addr().port();
        with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send(
                &mut sock,
                "(do (set fd (test_socket (.ipc.handle))) (.ipc.close (.ipc.handle)) \
                 (test_take fd) (test_sleep 100) 1)",
            );
            sock.set_read_timeout(Some(DEADLINE * 2)).unwrap();
            let _ = sock.read_to_end(&mut Vec::new());
        });
        let _ = done.send(());
        let stuck = watchdog.join().unwrap();
        TAKEN.lock().unwrap().take();
        SPARE.lock().unwrap().take();
        assert!(
            !stuck,
            "the loop was still in the request after {DEADLINE:?}"
        );
        assert_eq!(ended(&ipc.drain()), [Ended::Answered]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_cancel_from_the_client_is_reported_as_the_clients() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged().budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let reply = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send(&mut sock, &slow());
            thread::sleep(SETTLE);
            ipc::cancel(&sock);
            ipc::reply(&mut sock)
        });
        assert_eq!(reply, Reply::Error("cancel".into()));
        assert_eq!(ended(&ipc.drain()), [Ended::Cancelled(By::Client)]);
        Ok(())
    })
    .unwrap();
}

/// The writer's side. A push on the Q wire never passes through the guard, so
/// nothing cancels it. It still waits for the query being evaluated, and maybe
/// for one queued behind it too: when the running query ends, the core takes
/// what is ready on either wire in an order of its own, which took the queued
/// query first in about one run in four. So the bound is the queries ahead of
/// the push, each at most a budget, not the running one alone.
#[test]
fn a_push_is_answered_once_the_queries_ahead_of_it_end() {
    // Room for the push's own round trip after the queued query's answer.
    const SLACK: Duration = Duration::from_millis(250);
    // Each time is taken by the thread that read the answer, so two answers
    // the server wrote microseconds apart can be timed in either order: one
    // run in a dozen or so timed the push 0.3 ms before the query ahead of
    // it. A push that did not wait would be answered seconds early.
    const WAKEUP: Duration = Duration::from_millis(20);
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = rt.poll()?;
        let ipc = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let listener = poll.q().serve(
            ("127.0.0.1", free_port(IPC_SERVE_PORTS)),
            &rayforce::q::ServeOptions::default(),
        )?;
        let (ipc_port, q_port) = (ipc.local_addr().port(), listener.local_addr().port());
        let (first, second, push, reply) = with_client(&poll, move || {
            let start = Instant::now();
            let query = move || {
                ipc::ask(ipc_port, &slow());
                start.elapsed()
            };
            let first = thread::spawn(query);
            thread::sleep(SETTLE);
            let second = thread::spawn(query);
            thread::sleep(SETTLE);
            let mut writer = TcpStream::connect(("127.0.0.1", q_port)).unwrap();
            writer.write_all(&[3, 0]).unwrap();
            std::io::Read::read_exact(&mut writer, &mut [0u8; 1]).unwrap();
            writer
                .write_all(&frame(SYNC, &char_vec("(+ 1 1)")))
                .unwrap();
            let reply = read_frame(&mut writer).expect("the push is answered");
            let push = start.elapsed();
            (first.join().unwrap(), second.join().unwrap(), push, reply)
        });
        assert_eq!(reply, (RESPONSE, long_atom(2)), "answered, not cancelled");
        assert!(
            push + WAKEUP >= first,
            "the push waits for the query being evaluated: {push:?} against {first:?}"
        );
        assert!(
            push <= second + SLACK,
            "and at most for the one queued ahead of it: {push:?} against {second:?}"
        );
        assert_eq!(ended(&ipc.drain()), [Ended::Answered, Ended::Answered]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_zero_budget_is_refused() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let opts = logged().budget(Duration::ZERO);
        let err = poll.ipc().serve("127.0.0.1:0", &opts).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        Ok(())
    })
    .unwrap();
}

/// A server that fails to start leaves nothing behind: neither the hooks
/// nor the native function they call, `.serve.guard`.
#[test]
fn a_failed_start_removes_the_guard_and_its_hooks() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let held = TcpListener::bind("127.0.0.1:0").unwrap();
        let err = poll
            .ipc()
            .serve(held.local_addr().unwrap(), &logged())
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert_eq!(
            support::io_kind(&err),
            Some(std::io::ErrorKind::AddrInUse),
            "{err}"
        );
        for name in [".serve.guard", ".ipc.on.sync", ".ipc.on.async"] {
            assert_eq!(
                rt.get_global(name).unwrap_err().code(),
                ErrorCode::Name,
                "{name} is left bound"
            );
        }
        let server = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let port = server.local_addr().port();
        let answer = with_client(&poll, move || ipc::ask(port, "(+ 1 2)"));
        assert_eq!(answer, Reply::Long(3), "a later start binds it again");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_second_server_in_one_process_is_refused() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let _first = poll.ipc().serve("127.0.0.1:0", &logged())?;
        assert!(
            poll.ipc().serve("127.0.0.1:0", &logged()).is_err(),
            "the core's hooks are one per process"
        );
        Ok(())
    })
    .unwrap();
}

/// Port 0 binds a port the kernel picks, which the server reports, and a
/// client reaches it there.
#[test]
fn port_zero_serves_on_the_port_the_kernel_picks() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let server = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let addr = server.local_addr();
        assert_eq!(addr.ip(), std::net::Ipv4Addr::LOCALHOST);
        assert_ne!(addr.port(), 0);
        let port = addr.port();
        let answer = with_client(&poll, move || ipc::ask(port, "(+ 1 2)"));
        assert_eq!(answer, Reply::Long(3));
        Ok(())
    })
    .unwrap();
}

/// The listener binds the address it is given, not every interface: a client
/// that reaches this host through another address finds nothing there.
#[test]
fn the_server_binds_the_address_it_is_given() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let server = poll.ipc().serve("127.0.0.1:0", &logged())?;
        assert_eq!(server.local_addr().ip(), std::net::Ipv4Addr::LOCALHOST);
        let port = server.local_addr().port();
        if let Some(other) = support::other_local_address() {
            assert!(
                TcpStream::connect_timeout(&(other, port).into(), Duration::from_secs(1)).is_err(),
                "served on {other} too"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// The core listens on IPv6 too, port 0 included (RayforceDB/rayforce#2600),
/// and `local_addr` reports the port the kernel picked.
#[test]
fn ipv6_is_served_on_the_port_the_kernel_picks() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let server = poll.ipc().serve("[::1]:0", &logged())?;
        let at = server.local_addr();
        assert!(at.is_ipv6() && at.port() != 0, "{at}");
        assert!(
            TcpStream::connect_timeout(&at, Duration::from_secs(1)).is_ok(),
            "nothing listens on {at}"
        );
        Ok(())
    })
    .unwrap();
}

/// An IPv6 address with a scope, a link-local `[fe80::1%1]`, is refused with
/// `nyi`: the core's listener takes no scope. The q wire's serve goes through
/// the same refusal, before either wire binds.
#[test]
fn a_scoped_ipv6_address_is_not_served_yet() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let link_local = std::net::Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1);
        let addr = std::net::SocketAddrV6::new(link_local, 0, 0, 1);
        let err = poll.ipc().serve(addr, &logged()).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Nyi, "{err}");
        assert!(err.to_string().contains("scope"), "{err}");
        // A nonzero port: q refuses port 0 on its own, with `nyi` too.
        let addr = std::net::SocketAddrV6::new(link_local, 1, 0, 1);
        let err = poll
            .q()
            .serve(addr, &rayforce::q::ServeOptions::default())
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Nyi, "{err}");
        assert!(err.to_string().contains("scope"), "{err}");
        Ok(())
    })
    .unwrap();
}

/// `close` stops accepting: the port refuses a new connect and is free to
/// serve again, while a client accepted before it is still answered, its
/// requests still under the guard, which keeps native IPC from being served
/// again until the runtime ends.
#[test]
fn close_stops_accepting_and_keeps_serving_accepted_clients() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let server = poll.ipc().serve("127.0.0.1:0", &logged())?;
        let addr = server.local_addr();
        let port = addr.port();
        let (mut accepted, first) = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send(&mut sock, "(+ 1 2)");
            let first = ipc::reply(&mut sock);
            (sock, first)
        });
        assert_eq!(first, Reply::Long(3));

        server.close()?;
        assert!(
            TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err(),
            "{addr} still accepts"
        );
        let second = with_client(&poll, move || {
            ipc::send(&mut accepted, "(+ 2 3)");
            ipc::reply(&mut accepted)
        });
        assert_eq!(second, Reply::Long(5), "the accepted client is answered");
        assert!(
            rt.get_global(".serve.guard").is_ok(),
            "the guard stays for the accepted client"
        );

        let again = poll
            .q()
            .serve(addr, &rayforce::q::ServeOptions::default())?;
        assert_eq!(again.local_addr(), addr, "the port is served again");
        let native = poll.ipc().serve("127.0.0.1:0", &logged()).unwrap_err();
        assert_eq!(
            native.code(),
            ErrorCode::Other,
            "the guard is one per process, and stays until the runtime ends: {native}"
        );
        Ok(())
    })
    .unwrap();
}

// --- Restricted mode ----------------------------------------------------------
//
// The guard's hooks are globals, so a client that could rebind them would
// escape its budget. Serving them read-only is what holds them: the core
// evaluates a restricted connection's request without the builtins registered
// `RAY_FN_RESTRICTED`, `set` and `del` among them, and lets it bind only in a
// frame it opened itself (the core's docs/docs/storage/ipc.md, "-U (password +
// restricted mode)").

/// A table small enough to count, for a request that only reads.
const SMALL: &str = "(set t (table [a] (list (til 3))))";

#[test]
fn on_a_restricted_poll_a_read_is_answered_and_a_write_refused() {
    Runtime::scope(|rt| {
        rt.eval(SMALL)?;
        let poll = rt.poll()?;
        let ipc = poll
            .ipc()
            .serve("127.0.0.1:0", &logged().read_only(true).budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let (read, write) = with_client(&poll, move || {
            (ipc::ask(port, "(count t)"), ipc::ask(port, "(set x 1)"))
        });
        assert_eq!(read, Reply::Long(3));
        assert_eq!(write, Reply::Error("access".into()));
        assert!(rt.eval("x").is_err(), "the refused set bound nothing");
        Ok(())
    })
    .unwrap();
}

/// The core refuses `update` only on a named target (the core's
/// docs/docs/storage/ipc.md, "update, delete, insert and upsert"), so a
/// restricted reader can still compute a column. The value spelling answers a
/// new table and leaves `t` as it was.
#[test]
fn on_a_restricted_poll_update_runs_on_a_table_value_and_not_on_a_name() {
    Runtime::scope(|rt| {
        rt.eval(SMALL)?;
        let poll = rt.poll()?;
        let ipc = poll
            .ipc()
            .serve("127.0.0.1:0", &logged().read_only(true).budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let (value, named) = with_client(&poll, move || {
            (
                ipc::ask(port, "(count (key (update {b: (+ a 1) from: t})))"),
                ipc::ask(port, "(update {b: 0 from: 't})"),
            )
        });
        assert_eq!(value, Reply::Long(2), "the new table has a and b");
        assert_eq!(named, Reply::Error("access".into()));
        assert_eq!(
            i64::try_from(&rt.eval("(count (key t))")?)?,
            1,
            "t is unchanged"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_restricted_client_cannot_replace_the_guards_hooks() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll
            .ipc()
            .serve("127.0.0.1:0", &logged().read_only(true).budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let replies = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ["(set .ipc.on.sync 0)", "(del .ipc.on.sync)", "(+ 1 2)"].map(|text| {
                ipc::send(&mut sock, text);
                ipc::reply(&mut sock)
            })
        });
        assert_eq!(
            replies,
            [
                Reply::Error("access".into()),
                Reply::Error("access".into()),
                Reply::Long(3)
            ]
        );
        // Each of the three reached the guard, the last one after both
        // attempts on its hook, so the hook still hands requests to it.
        assert_eq!(
            ended(&ipc.drain()),
            [
                Ended::Failed(ErrorCode::Access),
                Ended::Failed(ErrorCode::Access),
                Ended::Answered
            ]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_request_past_its_budget_is_cancelled_on_a_restricted_poll() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = rt.poll()?;
        let opts = logged().read_only(true).budget(SPENT);
        assert_cancelled_by_budget_with(&poll, &opts, |sock| ipc::send(sock, &slow()))
    })
    .unwrap();
}

/// rayforce-q registers each `.q.*` verb that connects, sends, posts, lists
/// connections or installs a hook `RAY_FN_RESTRICTED` (its
/// `embed/rayforce_q.c`, `q_env_register`), so restricting the poll keeps a
/// client from replacing an embedder's `.q.on` hooks.
#[test]
fn a_restricted_client_cannot_install_a_q_hook() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ipc = poll
            .ipc()
            .serve("127.0.0.1:0", &logged().read_only(true).budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let reply = with_client(&poll, move || ipc::ask(port, "(.q.on 'async 0)"));
        assert_eq!(reply, Reply::Error("access".into()));
        Ok(())
    })
    .unwrap();
}

/// rayforce-q registers `.q.dispatch_sync` unrestricted, and it runs the q
/// sync hook trusted (its `q_server.c`, `q_hook_apply`). So a restricted client
/// hands the embedder's hook a call list of its own choosing, and the hook's
/// insert lands where the client's own insert is refused. Checking the head is
/// the hook's job (rayforce-q's README, "Restricted connections").
#[test]
fn a_restricted_client_reaches_a_q_sync_hook_through_dispatch_sync() {
    Runtime::scope(|rt| {
        rt.eval(CREATE_SEEN)?;
        install_recording_sync_hook(rt)?;
        let poll = rt.poll()?;
        let ipc = poll
            .ipc()
            .serve("127.0.0.1:0", &logged().read_only(true).budget(BUDGET))?;
        let port = ipc.local_addr().port();
        let (direct, dispatched, source) = with_client(&poll, move || {
            (
                ipc::ask(port, "(insert 'seen (list 'direct 1))"),
                ipc::ask(port, "(.q.dispatch_sync (list 'eod 7))"),
                ipc::ask(port, "(.q.dispatch_sync \"(+ 1 2)\")"),
            )
        });
        assert_eq!(direct, Reply::Error("access".into()));
        assert_eq!(dispatched, Reply::Long(42), "the hook answered");
        assert_eq!(source, Reply::Error("access".into()), "string refused");
        assert_eq!(i64::try_from(&rt.eval("(count seen)")?)?, 2);
        assert_eq!(
            String::try_from(&rt.eval("(last (at seen 'head))")?)?,
            "eod"
        );
        Ok(())
    })
    .unwrap();
}
