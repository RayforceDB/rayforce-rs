//! `Poll::serve_ipc`: Rayforce's own IPC served from an embedding, each request
//! stopped when it runs past the budget or its client leaves, and each one's
//! end handed back whole. telmio3 TPR-161 and TPR-149.
//!
//! The server runs on the test thread; clients are raw sockets on helper
//! threads, for the reason `support::ipc` gives.

mod support;

use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rayforce::{By, Clock, Ended, ErrorCode, Poll, Runtime};
use support::ipc::{self, Reply};
use support::wire::{char_vec, frame, long_atom, read_frame, RESPONSE, SYNC};
use support::{free_port, install_recording_sync_hook, with_client, CREATE_SEEN, IPC_SERVE_PORTS};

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
/// over 20 M rows, about 1 s on a laptop, every one of them deferred. Its
/// value from `ray_eval` is a lazy chain, so all of the work is in forcing it.
fn lazy() -> String {
    let mut q = "v".to_owned();
    for i in 0..30 {
        q = format!("({} {q})", if i % 2 == 0 { "asc" } else { "desc" });
    }
    format!("(count (distinct {q}))")
}

/// How long a test lets a slow request get going before it acts on it.
const SETTLE: Duration = Duration::from_millis(200);

/// A clock the test moves by hand.
#[derive(Clone)]
struct Hand {
    base: Instant,
    ms: Arc<AtomicU64>,
}

impl Hand {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            ms: Arc::new(AtomicU64::new(0)),
        }
    }

    fn advance(&self, by: Duration) {
        self.ms.fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for Hand {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.ms.load(Ordering::SeqCst))
    }
}

fn ended(ends: &[rayforce::RequestEnd]) -> Vec<Ended> {
    ends.iter().map(|e| e.ended).collect()
}

#[test]
fn a_request_is_answered_and_handed_back_whole() {
    Runtime::scope(|_rt| {
        let poll = Poll::install()?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
        // Longer than the 256 characters the core's query log keeps.
        let text = format!(";; {}\n(+ 1 2)", "x".repeat(300));
        let sent = text.clone();
        assert_eq!(
            with_client(&poll, move || ipc::ask(port, &sent)),
            Reply::Long(3)
        );

        let ends = ipc.drain();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].text, text);
        assert_eq!(ends[0].ended, Ended::Answered);
        assert!(ipc.drain().is_empty(), "an end is handed back once");
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_error_is_answered_and_handed_back_as_failed() {
    Runtime::scope(|_rt| {
        let poll = Poll::install()?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
        let reply = with_client(&poll, move || ipc::ask(port, "(no_such_name 1)"));
        assert_eq!(reply, Reply::Error("name".into()));
        assert_eq!(ended(&ipc.drain()), [Ended::Failed(ErrorCode::Name)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_request_past_its_budget_is_cancelled() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = Poll::install()?;
        let hand = Hand::new();
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .clock(hand.clone())
            .start()?;
        let port = ipc.port();
        let reply = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send(&mut sock, &slow());
            thread::sleep(SETTLE);
            hand.advance(BUDGET);
            ipc::reply(&mut sock)
        });
        assert_eq!(reply, Reply::Error("cancel".into()));

        let ends = ipc.drain();
        assert_eq!(ended(&ends), [Ended::Cancelled(By::Budget)]);
        assert!(ends[0].duration >= BUDGET, "measured on the server's clock");
        Ok(())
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
        let payload = expression.serialize()?[16..].to_vec();
        let poll = Poll::install()?;
        let hand = Hand::new();
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .clock(hand.clone())
            .start()?;
        let port = ipc.port();
        let reply = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send_payload(&mut sock, &payload);
            thread::sleep(SETTLE);
            hand.advance(BUDGET);
            ipc::reply(&mut sock)
        });
        assert_eq!(reply, Reply::Error("cancel".into()));
        assert_eq!(ended(&ipc.drain()), [Ended::Cancelled(By::Budget)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_request_whose_client_hangs_up_is_cancelled() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = Poll::install()?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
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

#[test]
fn a_cancel_from_the_client_is_reported_as_the_clients() {
    Runtime::scope(|rt| {
        rt.eval(TABLE)?;
        let poll = Poll::install()?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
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
        let poll = Poll::install()?;
        let ipc = poll.serve_ipc(free_port(IPC_SERVE_PORTS)).start()?;
        let listener = poll.serve_q(free_port(IPC_SERVE_PORTS))?;
        let (ipc_port, q_port) = (ipc.port(), listener.port());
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
    Runtime::scope(|_rt| {
        let poll = Poll::install()?;
        assert!(poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(Duration::ZERO)
            .start()
            .is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_second_server_in_one_process_is_refused() {
    Runtime::scope(|_rt| {
        let poll = Poll::install()?;
        let _first = poll.serve_ipc(free_port(IPC_SERVE_PORTS)).start()?;
        assert!(
            poll.serve_ipc(free_port(IPC_SERVE_PORTS)).start().is_err(),
            "the core's hooks are one per process"
        );
        Ok(())
    })
    .unwrap();
}

// --- Restricted mode ----------------------------------------------------------
//
// The guard's hooks are globals, so a client that could rebind them would
// escape its budget. `Poll::set_restricted` is what holds them: the core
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
        let poll = Poll::install()?;
        poll.set_restricted(true)?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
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
        let poll = Poll::install()?;
        poll.set_restricted(true)?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
        let (value, named) = with_client(&poll, move || {
            (
                ipc::ask(port, "(count (key (update {b: (+ a 1) from: t})))"),
                ipc::ask(port, "(update {b: 0 from: 't})"),
            )
        });
        assert_eq!(value, Reply::Long(2), "the new table has a and b");
        assert_eq!(named, Reply::Error("access".into()));
        assert_eq!(rt.eval("(count (key t))")?.as_i64()?, 1, "t is unchanged");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_restricted_client_cannot_replace_the_guards_hooks() {
    Runtime::scope(|_rt| {
        let poll = Poll::install()?;
        poll.set_restricted(true)?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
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
                Ended::Failed(ErrorCode::Other),
                Ended::Failed(ErrorCode::Other),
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
        let poll = Poll::install()?;
        poll.set_restricted(true)?;
        let hand = Hand::new();
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .clock(hand.clone())
            .start()?;
        let port = ipc.port();
        let reply = with_client(&poll, move || {
            let mut sock = ipc::connect(port);
            ipc::send(&mut sock, &slow());
            thread::sleep(SETTLE);
            hand.advance(BUDGET);
            ipc::reply(&mut sock)
        });
        assert_eq!(reply, Reply::Error("cancel".into()));
        assert_eq!(ended(&ipc.drain()), [Ended::Cancelled(By::Budget)]);
        Ok(())
    })
    .unwrap();
}

/// The core copies the poll's flag into a connection when it accepts it
/// (`src/core/ipc.c`, `cd->restricted = poll->restricted`), so restricting
/// the poll later leaves a connection already made as it was.
#[test]
fn a_connection_accepted_before_restricting_keeps_its_mode() {
    Runtime::scope(|rt| {
        let poll = Poll::install()?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
        // The server answers the handshake after it accepted.
        let mut early = with_client(&poll, move || ipc::connect(port));
        poll.set_restricted(true)?;
        let (early, late) = with_client(&poll, move || {
            ipc::send(&mut early, "(set x 1)");
            (ipc::reply(&mut early), ipc::ask(port, "(set y 1)"))
        });
        assert_eq!(early, Reply::Long(1), "accepted before, so unrestricted");
        assert_eq!(late, Reply::Error("access".into()), "accepted after");
        assert_eq!(rt.eval("x")?.as_i64()?, 1);
        Ok(())
    })
    .unwrap();
}

/// rayforce-q registers each `.q.*` verb that connects, sends, posts, lists
/// connections or installs a hook `RAY_FN_RESTRICTED` (its
/// embed/rayforce_q.c, `q_env_register`), so restricting the poll keeps a
/// client from replacing an embedder's `.q.on` hooks.
#[test]
fn a_restricted_client_cannot_install_a_q_hook() {
    Runtime::scope(|_rt| {
        let poll = Poll::install()?;
        poll.set_restricted(true)?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
        let reply = with_client(&poll, move || ipc::ask(port, "(.q.on 'async 0)"));
        assert_eq!(reply, Reply::Error("access".into()));
        Ok(())
    })
    .unwrap();
}

/// rayforce-q registers `.q.dispatch_sync` unrestricted, and it runs the q
/// sync hook trusted (its q_server.c, `q_hook_apply`). So a restricted client
/// hands the embedder's hook a call list of its own choosing, and the hook's
/// insert lands where the client's own insert is refused. Checking the head is
/// the hook's job (rayforce-q's README, "Restricted connections").
#[test]
fn a_restricted_client_reaches_a_q_sync_hook_through_dispatch_sync() {
    Runtime::scope(|rt| {
        rt.eval(CREATE_SEEN)?;
        install_recording_sync_hook(rt)?;
        let poll = Poll::install()?;
        poll.set_restricted(true)?;
        let ipc = poll
            .serve_ipc(free_port(IPC_SERVE_PORTS))
            .budget(BUDGET)
            .start()?;
        let port = ipc.port();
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
        assert_eq!(rt.eval("(count seen)")?.as_i64()?, 2);
        assert_eq!(rt.eval("(last (at seen 'head))")?.as_sym()?, "eod");
        Ok(())
    })
    .unwrap();
}
