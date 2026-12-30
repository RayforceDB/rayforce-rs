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

use crate::support;

use std::io::Write;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use rayforce::q::{self, MsgType};
use rayforce::text::sym;
use rayforce::types::{Dict, List, Vector, I64};
use rayforce::{ErrorCode, Runtime, Value};
use support::wire::{
    char_vec, dict, frame, list, long_atom, long_vec, q_client_login, read_frame, sym_atom,
    sym_vec, ASYNC, RESPONSE, SYNC,
};
use support::{
    free_port, install_recording_sync_hook, pump_until, refusal, with_client, CREATE_SEEN,
    Q_SERVE_PORTS,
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

        let got = pump_until(&poll, || rt.get_global("got").ok()).expect("upd ran");
        let got: Value<Dict> = got.try_into()?;
        let keys: Value<Vector<rayforce::types::Sym>> = got.keys().try_into()?;
        assert_eq!(keys.get(0)?.flatten().unwrap(), "trade");
        let values: Value<List> = got.values().try_into()?;
        let column: Value<Vector<I64>> = values.get(0).unwrap().try_into()?;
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

        let got = pump_until(&poll, || rt.get_global("got").ok()).expect("upd ran");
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
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll.q().serve(
            ("127.0.0.1", port),
            &rayforce::q::ServeOptions::default().read_only(true),
        )?;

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
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll.q().serve(
            ("127.0.0.1", port),
            &rayforce::q::ServeOptions::default().read_only(true),
        )?;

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
        let port = free_port(Q_SERVE_PORTS);
        let _listener = poll.q().serve(
            ("127.0.0.1", port),
            &rayforce::q::ServeOptions::default().read_only(true),
        )?;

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

/// rayforce-q refuses port 0 (RayforceDB/rayforce-q#80): `nyi`, naming the
/// issue.
#[test]
fn port_zero_is_not_served_yet() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let err = poll
            .q()
            .serve("127.0.0.1:0", &q::ServeOptions::default())
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Nyi, "{err}");
        assert!(err.to_string().contains("rayforce-q#80"), "{err}");
        Ok(())
    })
    .unwrap();
}

/// rayforce-q listens on an IPv6 address through the core, which takes
/// one since RayforceDB/rayforce#2600, and `local_addr` reports it.
#[test]
fn ipv6_is_served() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let addr = std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port));
        let listener = poll.q().serve(addr, &q::ServeOptions::default())?;
        assert_eq!(listener.local_addr(), addr);
        assert!(
            TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok(),
            "nothing listens on {addr}"
        );
        Ok(())
    })
    .unwrap();
}

/// A port another socket holds is refused with `io` on both wires, and the
/// OS error is the cause.
#[test]
fn a_port_in_use_is_io() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = held.local_addr().unwrap();
        let q = poll
            .q()
            .serve(addr, &q::ServeOptions::default())
            .unwrap_err();
        assert_eq!(q.code(), ErrorCode::Io, "{q}");
        let native = poll
            .ipc()
            .serve(addr, &rayforce::ipc::ServeOptions::default())
            .unwrap_err();
        assert_eq!(native.code(), ErrorCode::Io, "{native}");
        for e in [q, native] {
            let kind = support::io_kind(&e);
            assert_eq!(kind, Some(std::io::ErrorKind::AddrInUse), "{e}");
        }
        Ok(())
    })
    .unwrap();
}

/// A port another socket holds on an overlapping address, the wildcard
/// against a specific one in either order, is refused with `io` on both
/// wires, macOS included (RayforceDB/rayforce#2612), where macOS let both
/// sockets listen.
#[test]
fn a_port_held_on_an_overlapping_address_is_io() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        for (held_on, served_on) in [("0.0.0.0", "127.0.0.1"), ("127.0.0.1", "0.0.0.0")] {
            let held = std::net::TcpListener::bind((held_on, 0)).unwrap();
            let addr = (served_on, held.local_addr().unwrap().port());
            let q = poll
                .q()
                .serve(addr, &q::ServeOptions::default())
                .unwrap_err();
            assert_eq!(q.code(), ErrorCode::Io, "q, held on {held_on}: {q}");
            let native = poll
                .ipc()
                .serve(addr, &rayforce::ipc::ServeOptions::default())
                .unwrap_err();
            assert_eq!(
                native.code(),
                ErrorCode::Io,
                "native, held on {held_on}: {native}"
            );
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

// --- The runtime's password and read-only setting ------------------------------
//
// A native server has its own password and read-only setting. rayforce-q
// reads the poll's, one of each (RayforceDB/rayforce-q#80 asks for them per
// listener): the first q server sets them, and a later one must ask for the
// same.

/// A q peer logs in with the server's password, and is refused without it.
#[test]
fn a_q_peer_logs_in_with_the_password_alone() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let port = free_port(Q_SERVE_PORTS);
        let opts = q::ServeOptions::default().password("s3cret");
        let _listener = poll.q().serve(("127.0.0.1", port), &opts)?;
        let logins = with_client(&poll, move || {
            [None, Some("wrong"), Some("s3cret")].map(|pw| q_client_login(port, pw).is_some())
        });
        assert_eq!(
            logins,
            [false, false, true],
            "none, a wrong one, the right one"
        );
        Ok(())
    })
    .unwrap();
}

/// A native client logs in with the server's password, and is refused
/// without it.
#[test]
fn a_native_client_logs_in_with_the_password_alone() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let opts = rayforce::ipc::ServeOptions::default().password("s3cret");
        let port = poll.ipc().serve("127.0.0.1:0", &opts)?.local_addr().port();
        let logins = with_client(&poll, move || {
            [None, Some("wrong"), Some("s3cret")].map(|pw| support::ipc::login(port, pw).is_some())
        });
        assert_eq!(
            logins,
            [false, false, true],
            "none, a wrong one, the right one"
        );
        Ok(())
    })
    .unwrap();
}

/// A second q server whose password or read-only setting is not the first's
/// is refused with `nyi`, and the first one's password still holds; one that
/// asks for the same is served.
#[test]
fn a_second_q_server_with_another_password_or_read_only_is_refused() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let first = free_port(Q_SERVE_PORTS);
        let same = q::ServeOptions::default().password("first");
        let _listener = poll.q().serve(("127.0.0.1", first), &same)?;

        let refused = [
            q::ServeOptions::default().password("second"),
            q::ServeOptions::default(),
            q::ServeOptions::default().password("first").read_only(true),
        ];
        for opts in &refused {
            let err = poll
                .q()
                .serve(("127.0.0.1", free_port(Q_SERVE_PORTS)), opts)
                .expect_err("another password or read-only setting");
            assert_eq!(err.code(), ErrorCode::Nyi, "{opts:?}: {err}");
            assert!(err.to_string().contains("rayforce-q#80"), "{err}");
            assert!(!err.to_string().contains("first"), "{err}");
        }

        let logins = with_client(&poll, move || {
            [Some("second"), Some("first")].map(|pw| q_client_login(first, pw).is_some())
        });
        assert_eq!(logins, [false, true], "the first server is not re-keyed");

        let _second = poll
            .q()
            .serve(("127.0.0.1", free_port(Q_SERVE_PORTS)), &same)?;
        Ok(())
    })
    .unwrap();
}

/// A native server and a q server each keep the password and the read-only
/// setting they asked for, whichever is served first: the clients of one do
/// not get in with the other's password, and only the read-only one's are
/// refused a write.
#[test]
fn a_native_and_a_q_server_each_keep_their_own_access() {
    for native_first in [true, false] {
        for native_read_only in [true, false] {
            each_wire_keeps_its_own_access(native_first, native_read_only);
        }
    }
}

/// A port Rayfall opens has no access of its own. It takes the native
/// server's, then the q server's once one is served, for the clients it
/// accepts from then on: here a password and read-only, then neither.
#[test]
fn a_q_server_served_later_opens_a_port_rayfall_opened() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let strict = rayforce::ipc::ServeOptions::default()
            .password("native")
            .read_only(true);
        let _server = poll.ipc().serve("127.0.0.1:0", &strict)?;
        let port = free_port(Q_SERVE_PORTS);
        rt.eval(&format!("(.sys.listen \"127.0.0.1:{port}\")"))?;

        let write = |password: Option<&'static str>| {
            with_client(&poll, move || {
                let mut client = support::ipc::login(port, password)?;
                support::ipc::send(&mut client, "(do (set n 1) 1)");
                Some(support::ipc::reply(&mut client))
            })
        };
        assert_eq!(write(None), None, "no password");
        let refused = Some(support::ipc::Reply::Error("access".into()));
        assert_eq!(write(Some("native")), refused);

        let open = q::ServeOptions::default();
        let _listener = poll
            .q()
            .serve(("127.0.0.1", free_port(Q_SERVE_PORTS)), &open)?;
        assert_eq!(write(None), Some(support::ipc::Reply::Long(1)));
        Ok(())
    })
    .unwrap();
}

fn each_wire_keeps_its_own_access(native_first: bool, native_read_only: bool) {
    let case = format!("native first {native_first}, native read-only {native_read_only}");
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let q_port = free_port(Q_SERVE_PORTS);
        let native = || {
            let opts = rayforce::ipc::ServeOptions::default()
                .password("native")
                .read_only(native_read_only);
            poll.ipc().serve("127.0.0.1:0", &opts)
        };
        let q = || {
            let opts = q::ServeOptions::default()
                .password("queue")
                .read_only(!native_read_only);
            poll.q().serve(("127.0.0.1", q_port), &opts)
        };
        let (server, _listener) = support::in_either_order(native_first, native, q)?;
        let port = server.local_addr().port();

        let (native_logins, q_logins, native_write, q_write) = with_client(&poll, move || {
            let passwords = [None, Some("queue"), Some("native")];
            let native = passwords.map(|pw| support::ipc::login(port, pw));
            let q = passwords.map(|pw| q_client_login(q_port, pw));
            let logins = (
                native.each_ref().map(Option::is_some),
                q.each_ref().map(Option::is_some),
            );
            let [_, _, native] = native;
            let [_, q, _] = q;
            let mut native = native.expect("the native password is the native server's");
            support::ipc::send(&mut native, "(set n 1)");
            let mut q = q.expect("the q password is the q server's");
            q.write_all(&frame(SYNC, &char_vec("(set m 1)"))).unwrap();
            (
                logins.0,
                logins.1,
                support::ipc::reply(&mut native),
                read_frame(&mut q),
            )
        });
        assert_eq!(native_logins, [false, false, true], "{case}: native");
        assert_eq!(q_logins, [false, true, false], "{case}: q");
        let refused = matches!(&native_write, support::ipc::Reply::Error(e) if e == "access");
        assert_eq!(refused, native_read_only, "{case}: {native_write:?}");
        assert_eq!(rt.eval("n").is_err(), native_read_only, "{case}: native");
        assert_eq!(
            rt.eval("m").is_ok(),
            native_read_only,
            "{case}: q {q_write:?}"
        );
        Ok(())
    })
    .unwrap();
}

/// A password is checked as the core would before anything listens: a NUL
/// would end it early and an empty one is no password, both `domain`; one
/// past the 253 bytes a client can send is `range`. None of it is quoted.
#[test]
fn a_password_the_core_cannot_hold_is_refused_unquoted() {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let long = "x".repeat(254);
        for (password, code) in [
            ("hunter2\0tail", ErrorCode::Domain),
            ("", ErrorCode::Domain),
            (long.as_str(), ErrorCode::Range),
        ] {
            let opts = q::ServeOptions::default().password(password);
            let err = poll
                .q()
                .serve(("127.0.0.1", free_port(Q_SERVE_PORTS)), &opts)
                .unwrap_err();
            assert_eq!(err.code(), code, "{err}");
            let shown = format!("{err} {err:?}");
            assert!(
                !shown.contains("hunter2") && !shown.contains("xxxx"),
                "{shown}"
            );
        }
        let at_most = q::ServeOptions::default().password("x".repeat(253));
        let _listener = poll
            .q()
            .serve(("127.0.0.1", free_port(Q_SERVE_PORTS)), &at_most)?;
        Ok(())
    })
    .unwrap();
}
