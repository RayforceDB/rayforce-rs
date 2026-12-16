//! Poll-driven Q subscriptions: attach a connection to the event loop, bind a
//! native handler, and receive frames the peer pushes unsolicited.
//!
//! Driven by a raw-TCP mock that speaks the Q wire protocol, so no `q` binary
//! and no `rayforce -q` server is needed. The builders are in `support::wire`.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use crate::support;

use std::cell::RefCell;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use rayforce::q;
use rayforce::types::{Dict, Vector, I64};
use rayforce::{env, ErrorCode, Poll, Runtime, Value};
use support::ipc::{self, Reply};
use support::wire::{
    answer_first, char_vec, dict, frame, list, long_atom, long_vec, q_client_login, q_login,
    read_frame, silent_q_peer, sym_atom, sym_vec, ASYNC, RESPONSE, SYNC,
};
use support::{
    free_port, install_recording_sync_hook, linger, one_client_peer, pump_until, refusal,
    with_client, CREATE_SEEN, Q_SERVE_PORTS, RECORDING_HOOK,
};

/// A publisher: handshake, answer one sync request, then push `pushes`.
///
/// When `close_after` is `None` it lingers until the *client* hangs up, which
/// is how a real tickerplant behaves. Passing a duration makes it drop the
/// connection instead — that is the only way to exercise disconnect detection.
///
/// The distinction matters: a peer that closes in the same breath as its
/// response leaves `q_conn_send` reporting `connection closed` rather than the
/// response it had already received, which is a race no live peer creates.
fn spawn_publisher(
    ack: &[u8],
    pushes: Vec<Vec<u8>>,
    close_after: Option<std::time::Duration>,
) -> u16 {
    let ack = frame(RESPONSE, ack);
    one_client_peer(q_login, move |mut sock| {
        if !answer_first(&mut sock, &ack) {
            return;
        }
        for p in &pushes {
            if sock.write_all(&frame(ASYNC, p)).is_err() {
                return;
            }
        }
        match close_after {
            Some(d) => thread::sleep(d),
            // Until the client hangs up, so the publisher never closes first.
            None => linger(sock),
        }
    })
}

// --- Handlers -------------------------------------------------------------
//
// A handler is bound as a *type*: the core takes a bare C function pointer with
// no user-data argument, so there is nowhere to put a closure's captures, and
// state lives in statics instead.

static UPD_CALLS: AtomicUsize = AtomicUsize::new(0);
static UPD_LAST_ARITY: AtomicI64 = AtomicI64::new(-1);

struct OnUpd;
impl env::VaryFn for OnUpd {
    fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
        UPD_CALLS.fetch_add(1, Ordering::SeqCst);
        UPD_LAST_ARITY.store(i64::try_from(args.len()).unwrap(), Ordering::SeqCst);
        Ok(Value::null())
    }
}

static UNARY_CALLS: AtomicUsize = AtomicUsize::new(0);

struct OnEod;
impl env::UnaryFn for OnEod {
    fn call(_rt: &Runtime, _arg: Value) -> rayforce::Result<Value> {
        UNARY_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(Value::null())
    }
}

/// Pump the loop until `f` holds or the budget runs out.
fn pump_until_holds(poll: &Poll, mut f: impl FnMut() -> bool) -> bool {
    pump_until(poll, || f().then_some(())).is_some()
}

// --- Tests ----------------------------------------------------------------

#[test]
fn a_second_poll_adopts_the_first() {
    Runtime::scope(|rt| {
        let first = rt.poll().unwrap();
        // A second handle must adopt the runtime's poll, not replace it — otherwise
        // it would strand every selector already registered on the first.
        let second = rt.poll().unwrap();
        assert_eq!(format!("{second:?}"), "Poll { open: true, .. }");
        second.run_for(Duration::from_millis(1)).unwrap();
        first.run_for(Duration::from_millis(1)).unwrap();
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_idle_slice_returns_after_about_its_duration() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let slice = Duration::from_millis(200);
        let start = Instant::now();
        poll.run_for(slice)?;
        let took = start.elapsed();
        assert!(
            took >= slice.mul_f64(0.9) && took < Duration::from_secs(2),
            "a {slice:?} slice took {took:?}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_slice_past_i32_max_milliseconds_is_refused_with_range() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let past = Duration::from_millis(u64::try_from(i32::MAX).unwrap() + 1);
        let refused = poll.run_for(past).expect_err("refused");
        assert_eq!(refused.code(), ErrorCode::Range, "{refused}");
        Ok(())
    })
    .unwrap();
}

/// A zero slice is one pass of the loop that waits for nothing: a timer
/// already due fires in it, as 1.x's `run_for(0)` fired it.
#[test]
fn a_zero_slice_is_one_pass_that_fires_a_due_timer() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        rt.eval("(set fired 0)")?;
        rt.eval("(.time.timer.set 1 1 (fn [t] (set fired 1)))")?;
        thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        poll.run_for(Duration::ZERO)?;
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "the pass waited"
        );
        assert_eq!(i64::try_from(&rt.eval("fired")?)?, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_second_poll_survives_the_first_being_dropped() {
    // Both handles name the runtime's poll; neither owns it. The first handle
    // used to run `ray_poll_destroy` on the way out, leaving the second
    // pointing at freed memory. `Poll` has no `Drop` at all now, which is what
    // makes that unreachable rather than merely unlikely.
    Runtime::scope(|rt| {
        let second = {
            let first = rt.poll()?;
            assert!(first.run_for(Duration::from_millis(1)).is_ok());
            rt.poll()?
        };
        assert!(second.run_for(Duration::from_millis(1)).is_ok());
        Ok(())
    })
    .unwrap();
}

thread_local! {
    /// A `thread_local!` stash captures nothing, so it satisfies
    /// `Runtime::scope`'s `Send` bound. What keeps the poll in it from
    /// outliving its loop is that the stash is the scope thread's own.
    static STASHED: RefCell<Option<Poll>> = const { RefCell::new(None) };
}

#[test]
fn a_poll_stashed_in_a_thread_local_stays_on_its_scope_thread() {
    // Returning a `Poll` from the closure does not compile: that is the
    // `compile_fail` doctest on `Poll`. A `thread_local!` is the route the type
    // system cannot see, and it ends with the scope's thread.
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        STASHED.with(|s| *s.borrow_mut() = Some(poll));
        Ok(())
    })
    .unwrap();
    STASHED.with(|s| assert!(s.borrow().is_none(), "the poll left its scope"));
    Runtime::scope(|_rt| {
        STASHED.with(|s| assert!(s.borrow().is_none(), "the poll reached the next scope"));
        Ok(())
    })
    .unwrap();
}

#[test]
fn bound_functions_are_callable_by_name() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);
        UNARY_CALLS.store(0, Ordering::SeqCst);

        rt.bind_vary::<OnUpd>("t_upd").unwrap();
        rt.bind_unary::<OnEod>("t_eod").unwrap();

        rt.eval("(t_upd 1 2 3)").unwrap();
        assert_eq!(UPD_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(UPD_LAST_ARITY.load(Ordering::SeqCst), 3);

        rt.eval("(t_eod 1)").unwrap();
        assert_eq!(UNARY_CALLS.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .unwrap();
}

/// A feed as a user keeps one: the loop and the subscription that runs on it,
/// side by side.
struct Feed {
    poll: Poll,
    sub: q::Subscription,
}

impl Feed {
    fn open(rt: &Runtime, port: u16) -> rayforce::Result<Self> {
        let poll = rt.poll()?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        Ok(Self { poll, sub })
    }
}

#[test]
fn a_struct_holds_a_poll_and_its_subscription() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);
        let push = list(&[sym_atom("upd"), long_vec(&[1])]);
        let port = spawn_publisher(&long_atom(0), vec![push], None);
        rt.bind_vary::<OnUpd>("upd")?;

        let feed = Feed::open(rt, port)?;
        assert_eq!(i64::try_from(&feed.sub.execute(".net.sub[0]")?)?, 0);
        assert!(
            pump_until_holds(&feed.poll, || UPD_CALLS.load(Ordering::SeqCst) >= 1),
            "the push never reached the handler"
        );
        assert!(feed.sub.is_alive());
        Ok(())
    })
    .unwrap();
}

#[test]
fn subscription_receives_pushed_frames() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);
        UPD_LAST_ARITY.store(-1, Ordering::SeqCst);

        // The dict-form shape: one argument, a dict keyed by table name.
        let payload = dict(sym_vec(&["trade"]), list(&[long_vec(&[10, 11, 12])]));
        let push = list(&[sym_atom("upd"), payload]);
        let ack = dict(sym_vec(&["trade"]), list(&[long_vec(&[])]));
        let port = spawn_publisher(&ack, vec![push.clone(), push.clone(), push], None);

        let poll = rt.poll().unwrap();
        rt.bind_vary::<OnUpd>("upd").unwrap();

        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap()
        .attach(&poll)
        .unwrap();

        // The ack comes back as a dict in the same shape as a push.
        let reply = sub.execute(".net.sub[0]").unwrap();
        assert!(
            reply.downcast_ref::<Dict>().is_some(),
            "ack should be a dict, got {reply}"
        );

        // Pushes may already have been dispatched from inside `execute`, which
        // pumps the connection while it waits rather than swallowing frames.
        assert!(
            pump_until_holds(&poll, || UPD_CALLS.load(Ordering::SeqCst) >= 3),
            "expected 3 pushed batches, saw {}",
            UPD_CALLS.load(Ordering::SeqCst)
        );
        // One argument, not two: the dict form.
        assert_eq!(UPD_LAST_ARITY.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_subscription_sends_a_value_and_closes() {
    Runtime::scope(|rt| {
        let (tx, rx) = mpsc::channel();
        let port = one_client_peer(q_login, move |mut sock| {
            if let Some(request) = read_frame(&mut sock) {
                let _ = sock.write_all(&frame(RESPONSE, &long_vec(&[7])));
                let _ = tx.send(Some(request));
            }
            linger(sock);
            let _ = tx.send(None);
        });
        let poll = rt.poll()?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;

        let answer: Value<Vector<I64>> = sub.send(Value::from(true))?.try_into()?;
        assert_eq!(answer.iter().map(I64::get).collect::<Vec<_>>(), [Some(7)]);
        let (msgtype, _) = rx.recv().unwrap().expect("the peer read the request");
        assert_eq!(msgtype, SYNC);

        sub.close();
        assert!(
            matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(None)),
            "the peer never saw the close"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn subscription_notices_the_peer_going_away() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);

        let push = list(&[sym_atom("upd"), long_vec(&[1])]);
        // Close 300 ms after the push, well after `execute` has its response.
        let port = spawn_publisher(
            &long_vec(&[]),
            vec![push],
            Some(std::time::Duration::from_millis(300)),
        );

        let poll = rt.poll().unwrap();
        rt.bind_vary::<OnUpd>("upd").unwrap();

        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap()
        .attach(&poll)
        .unwrap();
        sub.execute(".u.sub[`trade;`]").unwrap();
        assert!(sub.is_alive());
        assert_eq!(
            format!("{sub:?}"),
            format!("Subscription {{ addr: \"127.0.0.1:{port}\", open: true, .. }}")
        );

        // The publisher closes after its last push. A disconnect is not an error
        // and does not interrupt the loop — the selector just stops resolving.
        assert!(
            pump_until_holds(&poll, || !sub.is_alive()),
            "subscription still reports alive after the peer closed"
        );
        // Sending on a dead subscription errors rather than hanging, with the
        // code the core gives a send on a closed connection.
        let err = sub.execute("1+1").expect_err("the peer is gone");
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(format!("{sub:?}").ends_with("open: false, .. }"), "{sub:?}");
        Ok(())
    })
    .unwrap();
}

/// The send that times out closes the connection itself, so it fails with the
/// same `io` as every later call, and as an `ipc::Connection`'s timed-out send.
#[test]
fn a_timed_out_send_fails_with_io() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let opts = q::ConnectOptions::default().request_timeout(Duration::from_millis(200));
        let sub = q::Connection::connect(rt, &format!("127.0.0.1:{}", silent_q_peer()), &opts)?
            .attach(&poll)?;
        let err = sub.execute("1+1").expect_err("the peer never answers");
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(!sub.is_alive());
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_stale_subscription_does_not_close_its_successor() {
    // `ray_poll_register` hands out the first free slot, so the id of a
    // connection that just went away goes straight to the next attach. A
    // `Subscription` that compared ids alone would report the dead peer alive,
    // and its `Drop` would then close the live connection that inherited the
    // slot. Deliberately *not* calling `first.is_alive()` before the second
    // attach: that is the reconnect loop this bug is reachable from.
    Runtime::scope(|rt| {
        let poll = rt.poll().unwrap();
        let ack = dict(sym_vec(&["trade"]), list(&[long_vec(&[])]));

        let port1 = spawn_publisher(&ack, vec![], Some(Duration::from_millis(50)));
        let first = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port1}"),
            &q::ConnectOptions::default(),
        )
        .unwrap()
        .attach(&poll)
        .unwrap();
        first.execute(".u.sub[`trade;`]").unwrap();

        // Let the peer go away and the rx machine deregister its selector.
        assert!(
            pump_until_holds(&poll, || !first.is_alive()),
            "publisher 1 should have gone away"
        );

        let port2 = spawn_publisher(&ack, vec![], None);
        let second = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port2}"),
            &q::ConnectOptions::default(),
        )
        .unwrap()
        .attach(&poll)
        .unwrap();

        assert!(!first.is_alive(), "the dead peer must not report alive");
        drop(first);
        assert!(
            second.is_alive(),
            "dropping the stale handle must not close the live connection"
        );
        Ok(())
    })
    .unwrap();
}

/// A client the runtime's own q listener accepts takes the slot a dead
/// subscription's connection freed, and in about half the rounds the address
/// of its rx state too, which `malloc` hands back. The stale subscription is
/// not alive, and dropping it leaves the accepted client open.
#[test]
fn a_stale_subscription_does_not_close_a_client_the_listener_accepted() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &q::ServeOptions::default())?;
        // Kept open, as clients of a serving runtime are.
        let mut clients = Vec::new();
        for round in 0..20 {
            // Logs the subscription in, then hangs up.
            let publisher = one_client_peer(q_login, |_| thread::sleep(Duration::from_millis(50)));
            let stale = q::Connection::connect(
                rt,
                &format!("127.0.0.1:{publisher}"),
                &q::ConnectOptions::default(),
            )?
            .attach(&poll)?;
            assert!(
                pump_until_holds(&poll, || !stale.is_alive()),
                "round {round}: the publisher never went"
            );

            let accepted = with_client(&poll, move || q_client_login(port, None))
                .expect("the listener logs the client in");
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

#[test]
fn an_empty_binding_name_is_rejected() {
    Runtime::scope(|rt| {
        assert!(rt.bind_vary::<OnUpd>("").is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_refused_binding_reports_the_cores_code() {
    Runtime::scope(|rt| {
        // `ns` holds a number, so the dotted bind cannot nest `f` under it.
        rt.set_global("ns", 1)?;
        let err = rt.bind_unary::<OnEod>("ns.f").unwrap_err();
        assert_eq!(err.code(), rayforce::ErrorCode::Type, "{err}");
        assert_eq!(err.code().as_str(), "type");
        assert!(err.to_string().contains("ns.f"), "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn dropping_a_subscription_leaves_the_poll_usable() {
    Runtime::scope(|rt| {
        let port = spawn_publisher(&long_vec(&[]), vec![], None);
        let poll = rt.poll().unwrap();
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap()
        .attach(&poll)
        .unwrap();
        sub.execute("1+1").unwrap();
        drop(sub);
        // Dropping deregisters the selector; the poll must survive it.
        poll.run_for(Duration::from_millis(10)).unwrap();
        Ok(())
    })
    .unwrap();
}

#[test]
fn attaching_leaves_the_next_scope_startable() {
    // `attach` forgets the `q::Connection` to suppress its `q_close`, handing the
    // fd to the poll. Get the ownership transfer wrong and the selector or the
    // fd outlives the scope, and the teardown on the way out — the poll first,
    // then the heap — leaves the engine unusable. Nothing reports it at the
    // time; it surfaces as the *next* scope failing to start.
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let ack = dict(sym_vec(&["trade"]), list(&[long_vec(&[])]));
        let port = spawn_publisher(&ack, vec![], Some(Duration::from_millis(50)));
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        drop(sub);
        Ok(())
    })
    .unwrap();

    Runtime::scope(|rt| i64::try_from(&rt.eval("1")?)).unwrap();
}

/// Make the runtime read-only, as a server does, for the connections made
/// after it: serve native IPC read-only on a port the kernel picks.
fn serve_read_only(poll: &Poll) -> rayforce::Result<rayforce::ipc::Server> {
    let opts = rayforce::ipc::ServeOptions::default().read_only(true);
    poll.ipc().serve("127.0.0.1:0", &opts)
}

/// A q connection copies the poll's restricted flag when it is attached
/// (rayforce-q's README, "Restricted connections": "call
/// `ray_poll_set_restricted(poll, true)` before `q_serve` or `q_conn_attach`").
/// A bare string of pushed source text is then refused, and a pushed call
/// still reaches a handler the embedder bound.
#[test]
fn a_restricted_subscription_refuses_pushed_source_and_takes_calls() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);

        let source = char_vec("(set leaked 1)");
        let call = list(&[sym_atom("upd"), long_vec(&[1])]);
        let port = spawn_publisher(&long_vec(&[]), vec![source, call], None);

        let poll = rt.poll()?;
        let _server = serve_read_only(&poll)?;
        rt.bind_vary::<OnUpd>("upd")?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;

        // Frames on one connection are dispatched in order, so once the call
        // has landed, the source pushed before it has been dealt with.
        assert!(
            pump_until_holds(&poll, || UPD_CALLS.load(Ordering::SeqCst) >= 1),
            "the pushed call should reach its handler"
        );
        assert!(rt.eval("leaked").is_err(), "the pushed source ran");
        Ok(())
    })
    .unwrap();
}

/// A runtime that only connects out makes a subscription read-only through
/// its options, with no server: pushed source is refused and a pushed call
/// still reaches its handler, as on a read-only server's runtime.
#[test]
fn a_read_only_subscription_refuses_pushed_source_without_a_server() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);
        let source = char_vec("(set leaked 1)");
        let call = list(&[sym_atom("upd"), long_vec(&[1])]);
        let port = spawn_publisher(&long_vec(&[]), vec![source, call], None);

        let poll = rt.poll()?;
        rt.bind_vary::<OnUpd>("upd")?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default().read_only(true),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;
        assert!(
            pump_until_holds(&poll, || UPD_CALLS.load(Ordering::SeqCst) >= 1),
            "the pushed call should reach its handler"
        );
        assert!(rt.eval("leaked").is_err(), "the pushed source ran");
        Ok(())
    })
    .unwrap();
}

/// A subscription keeps the read-only setting it was attached with:
/// rayforce-q copies the runtime's flag at `attach` and reads it there
/// alone, so flipping the flag after the attach changes nothing for it, and
/// a rayforce-q that read it later would fail this.
#[test]
fn a_subscription_keeps_the_read_only_setting_it_was_attached_with() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);
        let source = char_vec("(set leaked 1)");
        let call = list(&[sym_atom("upd"), long_vec(&[1])]);
        let port = spawn_publisher(&long_vec(&[]), vec![source, call], None);

        let poll = rt.poll()?;
        rt.bind_vary::<OnUpd>("upd")?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default().read_only(true),
        )?
        .attach(&poll)?;
        // The flag the attach found is back, and the pushes come after.
        // SAFETY: on the runtime's thread; reads which poll it attached.
        let live = unsafe { rayforce_sys::ray_runtime_get_poll() };
        // SAFETY: the poll `rt.poll()` installed, live for the scope.
        let flag = unsafe { rayforce_sys::ray_poll_auth_restricted(live.cast()) };
        assert!(!flag, "the attach put the runtime's flag back");
        sub.execute(".u.sub[`trade;`]")?;
        assert!(
            pump_until_holds(&poll, || UPD_CALLS.load(Ordering::SeqCst) >= 1),
            "the pushed call should reach its handler"
        );
        assert!(rt.eval("leaked").is_err(), "the pushed source ran");
        Ok(())
    })
    .unwrap();
}

/// A writable subscription after a read-only server runs what its peer
/// pushes: the setting is the connection's own, not the runtime's.
#[test]
fn a_writable_subscription_after_a_read_only_server_runs_pushed_source() {
    Runtime::scope(|rt| {
        UPD_CALLS.store(0, Ordering::SeqCst);
        let source = char_vec("(set written 1)");
        let call = list(&[sym_atom("upd"), long_vec(&[1])]);
        let port = spawn_publisher(&long_vec(&[]), vec![source, call], None);

        let poll = rt.poll()?;
        rt.bind_vary::<OnUpd>("upd")?;
        let _server = serve_read_only(&poll)?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default().read_only(false),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;
        assert!(
            pump_until_holds(&poll, || UPD_CALLS.load(Ordering::SeqCst) >= 1),
            "the pushed call should reach its handler"
        );
        assert_eq!(i64::try_from(&rt.eval("written")?)?, 1);
        Ok(())
    })
    .unwrap();
}

// --- rayforce-q's verbs ---------------------------------------------------
//
// Every runtime registers rayforce-q's `.q.*` verbs, as rayforce-q's own
// binary does (its embed/rayforce_q.c, `q_env_register`). A hook installed
// with `.q.on` is the embedder's code, so it runs unrestricted on a
// restricted connection and gets the request as data (rayforce-q's README,
// "Restricted connections").

/// A publisher that answers the subscribe, then sends `request` as a SYNC
/// frame and hands back the subscriber's reply to it. With a `cue` it sends
/// the request only once the cue arrives. With `push_after` it pushes that
/// once the reply is in, so the push lands only after the request was
/// answered.
fn spawn_sync_publisher(
    request: Vec<u8>,
    cue: Option<Receiver<()>>,
    push_after: Option<Vec<u8>>,
) -> (u16, Receiver<(u8, Vec<u8>)>) {
    let (tx, rx) = mpsc::channel();
    let ack = frame(RESPONSE, &long_vec(&[]));
    let port = one_client_peer(q_login, move |mut sock| {
        if !answer_first(&mut sock, &ack)
            || cue.is_some_and(|cue| cue.recv().is_err())
            || sock.write_all(&frame(SYNC, &request)).is_err()
        {
            return;
        }
        if let Some(reply) = read_frame(&mut sock) {
            let _ = tx.send(reply);
        }
        if push_after.is_some_and(|push| sock.write_all(&frame(ASYNC, &push)).is_err()) {
            return;
        }
        linger(sock);
    });
    (port, rx)
}

#[test]
fn an_async_hook_takes_a_pushed_call_as_data_on_a_restricted_poll() {
    Runtime::scope(|rt| {
        rt.eval(CREATE_SEEN)?;
        rt.eval(&format!("(.q.on 'async {RECORDING_HOOK})"))?;

        // Nothing binds `upd`, so evaluating the push would fail with `name`.
        let call = list(&[sym_atom("upd"), long_vec(&[1, 2, 3])]);
        let port = spawn_publisher(&long_vec(&[]), vec![call], None);
        let poll = rt.poll()?;
        let _server = serve_read_only(&poll)?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;

        assert!(
            pump_until_holds(&poll, || rt
                .eval("(count seen)")
                .is_ok_and(|n| i64::try_from(&n).is_ok_and(|n| n == 2))),
            "the hook should have inserted the push"
        );
        assert_eq!(
            String::try_from(&rt.eval("(at (at seen 'head) 1)")?)?,
            "upd"
        );
        assert_eq!(i64::try_from(&rt.eval("(at (at seen 'n) 1)")?)?, 2);
        Ok(())
    })
    .unwrap();
}

/// rayforce-q answers a sync frame, once a sync hook is set, by evaluating
/// `(.q.dispatch_sync (quote <request>))` (its `q_server.c`, `eval_request`),
/// so the verb has to exist in the runtime for the hook to be reached.
#[test]
fn a_sync_frame_reaches_the_sync_hook_on_a_restricted_poll() {
    Runtime::scope(|rt| {
        rt.eval(CREATE_SEEN)?;
        install_recording_sync_hook(rt)?;

        let request = list(&[sym_atom("eod"), long_vec(&[7])]);
        let (port, reply) = spawn_sync_publisher(request, None, None);
        let poll = rt.poll()?;
        let _server = serve_read_only(&poll)?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;

        let answered = pump_until(&poll, || reply.try_recv().ok());
        assert_eq!(
            answered.expect("the sync frame should be answered"),
            (RESPONSE, long_atom(42)),
            "the hook's value"
        );
        assert_eq!(
            String::try_from(&rt.eval("(at (at seen 'head) 1)")?)?,
            "eod"
        );
        Ok(())
    })
    .unwrap();
}

// --- Where a restricted q request binds -------------------------------------
//
// An embedder that pumps the poll from a bound function does it from inside
// whatever Rayfall frame called that function, so a q frame can be evaluated
// while the embedder's own frame is open.

static LANDED: AtomicBool = AtomicBool::new(false);

/// Hands the publisher its cue, once [`Pump`] is running inside the frame.
static CUE: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

/// The cue [`Pump`] sends, for [`spawn_sync_publisher`] to wait on, so the
/// request is not dispatched before `Pump` runs.
fn cue_from_pump() -> Receiver<()> {
    let (cue, wait) = mpsc::channel();
    *CUE.lock().unwrap() = Some(cue);
    wait
}

/// The push that marks the request ahead of it answered, `(landed 1)`.
fn landed() -> Vec<u8> {
    list(&[sym_atom("landed"), long_vec(&[1])])
}

/// Marks the publisher's push as dispatched. Frames on one connection are
/// dispatched in order, so the request before it has been answered too.
struct OnLanded;
impl env::VaryFn for OnLanded {
    fn call(_rt: &Runtime, _args: &[Value]) -> rayforce::Result<Value> {
        LANDED.store(true, Ordering::SeqCst);
        Ok(Value::null())
    }
}

/// The port of an IPC server [`Pump`] asks once the push has landed,
/// or 0 for none.
static IPC_PORT: AtomicU16 = AtomicU16::new(0);

/// What that server answered, once it has.
static IPC_REPLY: Mutex<Option<Reply>> = Mutex::new(None);

/// Cues the publisher, then runs the poll until its push has landed. With
/// [`IPC_PORT`] set it then asks that server `(+ 1 2)` and runs the poll until
/// the answer is in [`IPC_REPLY`], so that request is dispatched inside the
/// same frame as the q one.
struct Pump;
impl env::UnaryFn for Pump {
    fn call(rt: &Runtime, _arg: Value) -> rayforce::Result<Value> {
        if let Some(cue) = CUE.lock().unwrap().take() {
            let _ = cue.send(());
        }
        let poll = rt.poll().unwrap();
        pump_until_holds(&poll, || LANDED.load(Ordering::SeqCst));
        let port = IPC_PORT.load(Ordering::SeqCst);
        if port != 0 {
            let reply = with_client(&poll, move || ipc::ask(port, "(+ 1 2)"));
            *IPC_REPLY.lock().unwrap() = Some(reply);
        }
        Ok(Value::null())
    }
}

/// `(eval <call>)` as a q request. rayforce-q quotes a request's arguments
/// (its `q_server.c`, `q_journal_form`), so a `let` sent as a call gets a
/// quoted name and fails with `type`. Handed to `eval`, the quoted call is
/// evaluated as written, with the request's restriction.
fn evaluated(call: &[Vec<u8>]) -> Vec<u8> {
    list(&[sym_atom("eval"), list(call)])
}

/// rayforce-q evaluates a restricted q frame with the core's
/// `ray_eval_restrict_enter` (its `q_server.c`, `q_read_body`), which records
/// the frames already open as not the request's. So a peer's `let` is refused
/// in the frame the embedder has open while it runs the poll, as it is in the
/// global frame.
#[test]
fn a_restricted_q_request_cannot_bind_into_a_frame_the_embedder_has_open() {
    Runtime::scope(|rt| {
        LANDED.store(false, Ordering::SeqCst);
        let bind = evaluated(&[sym_atom("let"), sym_atom("k"), long_atom(99)]);
        let (port, reply) = spawn_sync_publisher(bind, Some(cue_from_pump()), Some(landed()));

        let poll = rt.poll()?;
        let _server = serve_read_only(&poll)?;
        rt.bind_vary::<OnLanded>("landed")?;
        rt.bind_unary::<Pump>("pump")?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;

        let k = rt.eval("(do (let k 1) (pump 0) k)")?;
        assert!(LANDED.load(Ordering::SeqCst), "the request was answered");
        assert_eq!(i64::try_from(&k)?, 1, "the embedder's k is its own");
        let refused = refusal(rt, reply.try_recv().ok());
        assert!(refused.contains("access"), "the let was refused: {refused}");
        assert!(rt.eval("k").is_err(), "nothing bound globally");
        Ok(())
    })
    .unwrap();
}

/// The same refusal keeps a q peer from shadowing the `.ipc.on.sync` hook
/// `poll.ipc().serve` installed, for a Rayforce IPC request dispatched while
/// the embedder's frame is open. Bound there, the peer's lambda would answer
/// the request in place of the guard, which would then never see it.
#[test]
fn a_restricted_q_request_cannot_shadow_the_ipc_guard_in_an_open_frame() {
    Runtime::scope(|rt| {
        LANDED.store(false, Ordering::SeqCst);
        rt.eval("(set fortytwo (fn [x] 42))")?;
        let shadow = evaluated(&[
            sym_atom("let"),
            sym_atom(".ipc.on.sync"),
            sym_atom("fortytwo"),
        ]);
        let (port, reply) = spawn_sync_publisher(shadow, Some(cue_from_pump()), Some(landed()));

        let poll = rt.poll()?;
        let server = poll.ipc().serve(
            "127.0.0.1:0",
            &rayforce::ipc::ServeOptions::default()
                .read_only(true)
                .budget(Duration::from_secs(10))
                .request_log(16),
        )?;
        IPC_PORT.store(server.local_addr().port(), Ordering::SeqCst);
        rt.bind_vary::<OnLanded>("landed")?;
        rt.bind_unary::<Pump>("pump")?;
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;

        let z = rt.eval("(do (let z 1) (pump 0) z)");
        IPC_PORT.store(0, Ordering::SeqCst);
        assert_eq!(i64::try_from(&z?)?, 1);
        assert_eq!(IPC_REPLY.lock().unwrap().take(), Some(Reply::Long(3)));
        let ends = server.drain();
        assert_eq!(ends.len(), 1, "the guard saw the request: {ends:?}");
        assert_eq!(ends[0].text, "(+ 1 2)");
        let refused = refusal(rt, reply.try_recv().ok());
        assert!(refused.contains("access"), "the let was refused: {refused}");
        Ok(())
    })
    .unwrap();
}

// --- A sync send from a handler ------------------------------------------------

thread_local! {
    /// The subscription a handler sends on, kept where the handler finds it.
    static NESTING: RefCell<Option<q::Subscription>> = const { RefCell::new(None) };
}

/// What the handler's own send answered: `Ok` with the value, or the code.
static NESTED: Mutex<Option<Result<i64, ErrorCode>>> = Mutex::new(None);

/// A handler that sends sync on the subscription it was pushed on.
struct SendsBack;
impl env::VaryFn for SendsBack {
    fn call(_rt: &Runtime, _args: &[Value]) -> rayforce::Result<Value> {
        let sent = NESTING.with(|s| {
            s.borrow().as_ref().map(|sub| {
                sub.send(1)
                    .and_then(|v| i64::try_from(&v))
                    .map_err(|e| e.code())
            })
        });
        *NESTED.lock().unwrap() = sent;
        Ok(Value::null())
    }
}

/// A peer that answers each sync request with 100 times its count, and
/// pushes `(upd 1)` before it answers the first, so the push is dispatched
/// while that send waits.
fn spawn_pushing_while_answering() -> u16 {
    one_client_peer(q_login, |mut sock| {
        let mut n = 0i64;
        while let Some((ty, _)) = read_frame(&mut sock) {
            if ty != SYNC {
                continue;
            }
            n += 1;
            if n == 1 {
                let push = frame(ASYNC, &list(&[sym_atom("upd"), long_atom(1)]));
                if sock.write_all(&push).is_err() {
                    return;
                }
            }
            if sock
                .write_all(&frame(RESPONSE, &long_atom(100 * n)))
                .is_err()
            {
                return;
            }
        }
    })
}

/// A handler's sync send on the connection a send is waiting on cannot be
/// answered, as both would claim the next response: it is refused with
/// `domain`, the connection stays open, and the waiting send gets its answer.
#[test]
fn a_sync_send_while_a_send_on_the_connection_waits_is_domain() {
    Runtime::scope(|rt| {
        *NESTED.lock().unwrap() = None;
        let poll = rt.poll()?;
        rt.bind_vary::<SendsBack>("upd")?;
        let port = spawn_pushing_while_answering();
        let sub = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?
        .attach(&poll)?;
        NESTING.with(|s| *s.borrow_mut() = Some(sub));
        let outer = NESTING.with(|s| s.borrow().as_ref().map(|sub| sub.send(0)));
        let outer = i64::try_from(&outer.expect("kept")?)?;
        assert_eq!(outer, 100, "the waiting send gets its answer");
        let nested = NESTED.lock().unwrap().take();
        assert_eq!(nested, Some(Err(ErrorCode::Domain)));
        NESTING.with(|s| {
            let sub = s.borrow_mut().take().expect("kept");
            assert!(sub.is_alive(), "the connection stays open");
        });
        Ok(())
    })
    .unwrap();
}
