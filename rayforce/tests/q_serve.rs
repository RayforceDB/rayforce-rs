//! The q listener: `poll.q().serve` accepts q peers on a port, evaluates what
//! they send synchronously, and dispatches what they push asynchronously into
//! the runtime's environment. This is what turns a runtime into an RDB that a q
//! publisher can write into.
//!
//! Driven by raw TCP peers on helper threads. A `q::Connection` on the runtime
//! thread could not be the peer: its `execute` blocks for a response that only
//! the poll can produce, and the poll runs on the same thread.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod support;

use std::io::Write;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use rayforce::q::{self, MsgType};
use rayforce::{sym, Dict, ErrorCode, List, Runtime, Value, Vector, I64};
use support::wire::{
    char_vec, dict, frame, list, long_atom, long_vec, read_frame, sym_atom, sym_vec, ASYNC,
    RESPONSE, SYNC,
};
use support::{
    free_port, install_recording_sync_hook, pump_until, refusal, CREATE_SEEN, Q_SERVE_PORTS,
};

/// Connect and log in anonymously on a helper thread, handing the socket back
/// once the listener has answered the handshake. On a thread because that
/// answer only comes once the poll has run, which the test does meanwhile.
fn connect(port: u16) -> Receiver<TcpStream> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("the port is served");
        // Anonymous login: an empty name, capability byte 3, NUL.
        sock.write_all(&[3, 0]).unwrap();
        let mut cap = [0u8; 1];
        std::io::Read::read_exact(&mut sock, &mut cap).expect("the handshake is answered");
        let _ = tx.send(sock);
    });
    rx
}

/// Send one SYNC frame and collect its RESPONSE on a helper thread, for the
/// same reason as `connect`.
fn send_sync(sock: &TcpStream, body: Vec<u8>) -> Receiver<(u8, Vec<u8>)> {
    let (tx, rx) = mpsc::channel();
    let mut sock = sock.try_clone().unwrap();
    thread::spawn(move || {
        sock.write_all(&frame(SYNC, &body)).unwrap();
        if let Some(reply) = read_frame(&mut sock) {
            let _ = tx.send(reply);
        }
    });
    rx
}

#[test]
fn a_sync_string_is_evaluated_and_answered() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &rayforce::q::ServeOptions::default())?;

        let peer = connect(port);
        let sock = pump_until(&poll, || peer.try_recv().ok()).expect("logged in");
        let reply = send_sync(&sock, char_vec("(+ 1 2)"));
        let (msgtype, body) = pump_until(&poll, || reply.try_recv().ok()).expect("answered");

        assert_eq!(msgtype, RESPONSE);
        assert_eq!(body, long_atom(3));
        Ok(())
    })
    .unwrap();
}

/// The contract an RDB is built on: a q publisher pushes `(upd; dict)` and a
/// function defined in Rayfall receives the dict, keys and tables intact.
#[test]
fn an_async_push_reaches_a_rayfall_function() {
    Runtime::scope(|rt| {
        rt.eval("(set upd (fn [p] (set got p)))")?;
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &rayforce::q::ServeOptions::default())?;

        let peer = connect(port);
        let mut sock = pump_until(&poll, || peer.try_recv().ok()).expect("logged in");
        let payload = dict(sym_vec(&["trade"]), list(&[long_vec(&[10, 11, 12])]));
        sock.write_all(&frame(ASYNC, &list(&[sym_atom("upd"), payload])))
            .unwrap();

        let got = pump_until(&poll, || rt.get_global("got").ok().flatten()).expect("upd ran");
        let got: Value<Dict> = got.try_into()?;
        let keys: Value<Vector<rayforce::Sym>> = got.keys().try_into()?;
        assert_eq!(keys.get(0).flatten().unwrap(), "trade");
        let values: Value<List> = got.values().try_into()?;
        let column: Value<Vector<I64>> = values.get(0)?.try_into()?;
        assert_eq!(
            column.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(10), Some(11), Some(12)]
        );
        Ok(())
    })
    .unwrap();
}

/// A frame `q::encode` stamps async is a push: the listener dispatches it and
/// sends nothing back.
#[test]
fn an_encoded_async_frame_is_dispatched_without_a_reply() {
    Runtime::scope(|rt| {
        rt.eval("(set upd (fn [p] (set got p)))")?;
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &rayforce::q::ServeOptions::default())?;

        let peer = connect(port);
        let mut sock = pump_until(&poll, || peer.try_recv().ok()).expect("logged in");
        let push =
            Value::<List>::try_from(vec![Value::try_from(sym("upd"))?, Value::try_from(42)?])?;
        sock.write_all(&q::encode(&push, MsgType::Async)?).unwrap();

        let got = pump_until(&poll, || rt.get_global("got").ok().flatten()).expect("upd ran");
        assert_eq!(i64::try_from(&got)?, 42);

        // Served on: a reply would be waiting by now.
        sock.set_nonblocking(true).unwrap();
        poll.run_for(Duration::from_millis(50))?;
        let mut byte = [0u8; 1];
        let read = std::io::Read::read(&mut sock, &mut byte);
        assert!(
            read.as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock),
            "the listener answered a push: {read:?}"
        );
        Ok(())
    })
    .unwrap();
}

/// The listener's connections copy the poll's restricted flag when it
/// accepts them, and a restricted q connection refuses a bare string of
/// source text (rayforce-q's README, "Restricted connections"). The next
/// test sends text through `.q.dispatch_sync`, which refuses it too.
#[test]
fn a_restricted_listener_refuses_source_text() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        poll.set_restricted(true)?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &rayforce::q::ServeOptions::default())?;

        let peer = connect(port);
        let sock = pump_until(&poll, || peer.try_recv().ok()).expect("logged in");
        let reply = send_sync(&sock, char_vec("(+ 1 2)"));
        let refused = refusal(rt, pump_until(&poll, || reply.try_recv().ok()));
        assert!(refused.contains("access"), "refused with access: {refused}");
        Ok(())
    })
    .unwrap();
}

/// rayforce-q registers `.q.dispatch_sync` unrestricted (its
/// `embed/rayforce_q.c`, `q_env_register`), so a restricted peer can call it as
/// `(.q.dispatch_sync; "text")`. With no sync hook installed it answers a
/// string from a restricted caller with `access`, as it answers a string
/// request (its README, "Restricted connections"), so no source text runs
/// that way, a read included. The next test installs a hook.
#[test]
fn a_restricted_peer_cannot_run_source_text_through_dispatch_sync() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        poll.set_restricted(true)?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &rayforce::q::ServeOptions::default())?;

        let peer = connect(port);
        let sock = pump_until(&poll, || peer.try_recv().ok()).expect("logged in");
        let dispatch = |text: &str| {
            let request = list(&[sym_atom(".q.dispatch_sync"), char_vec(text)]);
            let reply = send_sync(&sock, request);
            refusal(rt, pump_until(&poll, || reply.try_recv().ok()))
        };

        for text in ["(+ 40 2)", "(set zz 1)"] {
            let refused = dispatch(text);
            assert!(refused.contains("access"), "{text}: {refused}");
        }
        assert!(rt.eval("zz").is_err(), "the refused set bound nothing");
        Ok(())
    })
    .unwrap();
}

/// With a `.q.on 'sync` hook installed, rayforce-q evaluates every sync
/// request as `(.q.dispatch_sync (quote <request>))` (its `q_server.c`,
/// `eval_request`). So `.q.dispatch_sync` gets the peer's whole request, a
/// list, and hands it to the hook with the string still inside. It refuses
/// only a string passed as its argument itself, which is why a hook must
/// never `eval` or `parse` what it is handed (rayforce-q's README,
/// "Restricted connections").
#[test]
fn a_restricted_peer_hands_a_sync_hook_a_string_inside_its_request() {
    Runtime::scope(|rt| {
        rt.eval(CREATE_SEEN)?;
        install_recording_sync_hook(rt)?;
        let poll = rt.poll()?;
        poll.set_restricted(true)?;
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll
            .q()
            .serve(("127.0.0.1", port), &rayforce::q::ServeOptions::default())?;

        let peer = connect(port);
        let sock = pump_until(&poll, || peer.try_recv().ok()).expect("logged in");
        let request = list(&[sym_atom(".q.dispatch_sync"), char_vec("(+ 1 2)")]);
        let reply = send_sync(&sock, request);
        let (msgtype, body) = pump_until(&poll, || reply.try_recv().ok()).expect("answered");

        assert_eq!(msgtype, RESPONSE);
        assert_eq!(body, long_atom(42), "the hook answered");
        let head = rt.eval("(last (at seen 'head))")?;
        assert_eq!(
            String::try_from(&head)?,
            ".q.dispatch_sync",
            "the whole request"
        );
        assert_eq!(i64::try_from(&rt.eval("(last (at seen 'n))")?)?, 2);
        Ok(())
    })
    .unwrap();
}

/// rayforce-q refuses port 0 (RayforceDB/rayforce-q#80), and the core's
/// listener is IPv4 alone (RayforceDB/rayforce#2600): both are `nyi`, naming
/// the issue.
#[test]
fn port_zero_and_ipv6_are_not_served_yet() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let opts = q::ServeOptions::default();
        for (addr, issue) in [
            ("127.0.0.1:0", "rayforce-q#80"),
            ("[::1]:5010", "rayforce#2600"),
        ] {
            let err = poll.q().serve(addr, &opts).expect_err(addr);
            assert_eq!(err.code(), ErrorCode::Nyi, "{addr}: {err}");
            assert!(err.to_string().contains(issue), "{addr}: {err}");
        }
        Ok(())
    })
    .unwrap();
}

/// The listener binds the address it is given, not every interface: a peer
/// that reaches this host through another address finds nothing there.
#[test]
fn the_listener_binds_the_address_it_is_given() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let listener = poll
            .q()
            .serve(("127.0.0.1", port), &q::ServeOptions::default())?;
        assert_eq!(listener.local_addr(), ([127, 0, 0, 1], port).into());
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
