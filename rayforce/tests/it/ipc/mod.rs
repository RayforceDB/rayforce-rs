//! Phase 8: IPC client against a spawned `rayforce` server.
//!
//! Mirrors the Python suite: spawn the `rayforce` binary in server-only mode on
//! a free port, connect, and exchange queries. Skips if no binary is available.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod serve;

use crate::support;

use rayforce::types::{Vector, I64};
use rayforce::{ipc, ErrorCode, Runtime, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use support::ipc::{handshake_peer, late_peer, silent_peer};
use support::{free_port, pump_until, IPC_PORTS};

fn binary_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RAYFORCE_BINARY") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let home = std::env::var("HOME").ok()?;
    let pb = PathBuf::from(home).join("rayforce/rayforce");
    pb.is_file().then_some(pb)
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Spawn the server and wait until the port accepts connections.
fn spawn_server(bin: &PathBuf, port: u16) -> Server {
    let child = Command::new(bin)
        .arg("-p")
        .arg(port.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn rayforce server");
    let mut server = Server(child);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return server;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Drop kills + waits the child before we panic.
    let _ = server.0.kill();
    let _ = server.0.wait();
    panic!("server did not become reachable on port {port}");
}

/// Whether a missing server binary is a hard error rather than a skip.
///
/// Skipping reports as a pass, which is indistinguishable from having run —
/// so on its own it lets this file's coverage lapse unnoticed, and this is the
/// only file that drives [`ipc::Connection`] against a real server. CI sets
/// `RAYFORCE_REQUIRE_SERVER=1` after building the binary, so a path that stops
/// resolving fails the job instead of quietly going green.
fn server_required() -> bool {
    matches!(std::env::var("RAYFORCE_REQUIRE_SERVER"), Ok(v) if !v.is_empty() && v != "0")
}

macro_rules! require_binary {
    () => {
        match binary_path() {
            Some(b) => b,
            None if server_required() => panic!(
                "RAYFORCE_REQUIRE_SERVER is set but no rayforce binary was found; \
                 point RAYFORCE_BINARY at one or run `make release` in the core checkout"
            ),
            None => {
                let _ = writeln!(std::io::stderr(), "skipping IPC test: no rayforce binary");
                return;
            }
        }
    };
}

#[test]
fn client_executes_arithmetic() {
    let bin = require_binary!();
    Runtime::scope(|rt| {
        let port = free_port(IPC_PORTS);
        let _server = spawn_server(&bin, port);

        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let r = client.execute("(+ 1 2)").unwrap();
        assert_eq!(i64::try_from(&r).unwrap(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn client_roundtrips_vector() {
    let bin = require_binary!();
    Runtime::scope(|rt| {
        let port = free_port(IPC_PORTS);
        let _server = spawn_server(&bin, port);

        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let r: Value<Vector<I64>> = client.execute("(til 5)").unwrap().try_into().unwrap();
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(0), Some(1), Some(2), Some(3), Some(4)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn client_reports_server_error() {
    let bin = require_binary!();
    Runtime::scope(|rt| {
        let port = free_port(IPC_PORTS);
        let _server = spawn_server(&bin, port);

        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert!(client.execute("(undefined_symbol_xyz)").is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn client_sends_a_value_and_closes() {
    let bin = require_binary!();
    Runtime::scope(|rt| {
        let port = free_port(IPC_PORTS);
        let _server = spawn_server(&bin, port);

        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )?;
        let sent = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let back: Value<Vector<I64>> = client.send(&sent)?.try_into()?;
        assert_eq!(
            back.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        client.close();
        Ok(())
    })
    .unwrap();
}

#[test]
fn close_hangs_up_on_the_server() {
    Runtime::scope(|rt| {
        let (tx, rx) = mpsc::channel();
        let port = handshake_peer(move |sock| {
            support::linger(sock);
            let _ = tx.send(());
        });
        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )?;
        client.close();
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "the server never saw the close"
        );
        Ok(())
    })
    .unwrap();
}

/// The address is `HOST:PORT`; the core resolves a host name itself, and an
/// IPv6 address is written in brackets.
#[test]
fn an_address_is_a_host_name_or_an_ip_with_its_port() {
    Runtime::scope(|rt| {
        let v4 = support::ipc::handshake_peer(support::linger);
        let opts = ipc::ConnectOptions::default();
        ipc::Connection::connect(rt, &format!("localhost:{v4}"), &opts)?;
        ipc::Connection::connect(rt, &format!("127.0.0.1:{v4}"), &opts)?;
        let v6 = support::peer_at("[::1]:0", support::ipc::accept_handshake, support::linger);
        let conn = ipc::Connection::connect(rt, &format!("[::1]:{v6}"), &opts)?;
        assert!(
            format!("{conn:?}").contains(&format!("\"[::1]:{v6}\"")),
            "{conn:?}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_address_without_a_host_and_a_port_is_domain() {
    Runtime::scope(|rt| {
        for addr in [
            "127.0.0.1",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            ":5000",
            "127.0.0.1:x",
        ] {
            let e = ipc::Connection::connect(rt, addr, &ipc::ConnectOptions::default())
                .expect_err("refused before connecting");
            assert_eq!(e.code(), ErrorCode::Domain, "{addr}: {e}");
            assert!(e.to_string().contains("HOST:PORT"), "{e}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_failure_names_its_cause() {
    Runtime::scope(|rt| {
        // free_port hands back a port it could bind and let go, so nothing is
        // listening and the kernel answers ECONNREFUSED — the one connect
        // failure reachable without a peer to misbehave for us.
        let port = free_port(IPC_PORTS);
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .expect_err("connect should have failed");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        let msg = e.to_string();
        assert!(
            msg.contains("connection refused"),
            "expected a named cause, got {msg:?}"
        );
        assert!(
            msg.contains(&port.to_string()),
            "message lost the port: {msg:?}"
        );
        assert_eq!(
            support::io_kind(&e),
            Some(std::io::ErrorKind::ConnectionRefused),
            "{e}"
        );
        Ok(())
    })
    .unwrap();
}

/// A [`support::peer`] that reads the client's two-byte handshake and answers
/// with a wire version the core cannot speak. Returns the port.
/// `RAY_SERDE_WIRE_VERSION` is 4, so 0xFF is reliably wrong.
fn spawn_wrong_version_peer() -> u16 {
    support::peer(
        |sock| {
            let mut hs = [0u8; 2];
            sock.read_exact(&mut hs).is_ok() && sock.write_all(&[0xFFu8, 0x00]).is_ok()
        },
        drop,
    )
}

#[test]
fn connect_reports_a_wire_version_mismatch() {
    // Distinct from a refusal: the peer is listening and answers, it just
    // speaks a protocol this build would misparse every atom of. Collapsing
    // the two into "failed" is what this test exists to prevent.
    Runtime::scope(|rt| {
        let port = spawn_wrong_version_peer();
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .expect_err("connect should have failed");
        assert_eq!(e.code(), ErrorCode::Version, "{e}");
        let msg = e.to_string();
        assert!(
            msg.contains("wire version mismatch"),
            "expected a wire-version cause, got {msg:?}"
        );
        Ok(())
    })
    .unwrap();
}

/// The server's side of a handshake that asks for a password and rejects
/// whatever comes, as a server given other credentials does.
fn reject_credentials(sock: &mut TcpStream) -> bool {
    let mut hs = [0u8; 2];
    let mut len = [0u8; 1];
    if sock.read_exact(&mut hs).is_err()
        || sock.write_all(&[hs[0], 0x01]).is_err()
        || sock.read_exact(&mut len).is_err()
    {
        return false;
    }
    let mut cred = vec![0u8; usize::from(len[0])];
    let _ = sock.read_exact(&mut cred).is_ok() && sock.write_all(&[0x01]).is_ok();
    false
}

#[test]
fn a_rejected_password_is_access() {
    Runtime::scope(|rt| {
        let port = support::peer(reject_credentials, drop);
        for password in ["wrong", ""] {
            let e = ipc::Connection::connect(
                rt,
                &format!("127.0.0.1:{port}"),
                &ipc::ConnectOptions::default().credentials("me", password),
            )
            .expect_err("the peer rejects every password");
            assert_eq!(e.code(), ErrorCode::Access, "password {password:?}: {e}");
        }
        Ok(())
    })
    .unwrap();
}

/// The server's side of a handshake that asks for a password: the client
/// then sends its credentials, or hangs up when it has none.
fn ask_password(sock: &mut TcpStream) -> bool {
    let mut hs = [0u8; 2];
    sock.read_exact(&mut hs).is_ok() && sock.write_all(&[hs[0], 0x01]).is_ok()
}

#[test]
fn no_credentials_for_a_server_that_requires_them_is_access() {
    Runtime::scope(|rt| {
        let port = support::peer(ask_password, drop);
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .expect_err("the peer requires a password");
        assert_eq!(e.code(), ErrorCode::Access, "{e}");
        assert!(
            e.to_string().contains("server requires authentication"),
            "{e}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn credentials_reach_the_server() {
    Runtime::scope(|rt| {
        let (tx, rx) = mpsc::channel();
        let port = support::one_client_peer(ask_password, move |mut sock| {
            let mut len = [0u8; 1];
            let mut cred = Vec::new();
            if sock.read_exact(&mut len).is_ok() {
                cred.resize(usize::from(len[0]), 0);
                let _ = sock.read_exact(&mut cred).is_ok() && sock.write_all(&[0x00]).is_ok();
            }
            let _ = tx.send(cred);
            support::linger(sock);
        });
        let opts = ipc::ConnectOptions::default().credentials("me", "secret");
        let conn = ipc::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts)?;
        assert_eq!(rx.recv().unwrap(), b"me:secret\0");
        assert_eq!(
            format!("{conn:?}"),
            format!("Connection {{ addr: \"127.0.0.1:{port}\", open: true, .. }}"),
            "the address and state, no credential"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_connect_timeout_bounds_a_handshake_never_answered() {
    Runtime::scope(|rt| {
        let port = support::peer(never_answer, drop);
        let timeout = Duration::from_millis(200);
        let started = Instant::now();
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default().connect_timeout(timeout),
        )
        .expect_err("a silent peer times the connect out");
        let waited = started.elapsed();
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(e.to_string().contains("timed out"), "{e}");
        assert_eq!(
            support::io_kind(&e),
            Some(std::io::ErrorKind::TimedOut),
            "{e}"
        );
        assert!(
            waited + Duration::from_millis(1) >= timeout,
            "gave up early, after {waited:?}"
        );
        // Well short of the core's 5 s default.
        assert!(waited < Duration::from_secs(3), "overran, {waited:?}");
        Ok(())
    })
    .unwrap();
}

/// A peer that accepts and hangs up before the handshake's answer.
#[test]
fn a_handshake_cut_short_carries_connection_aborted() {
    Runtime::scope(|rt| {
        let port = support::peer(|_| false, drop);
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .expect_err("the peer hung up");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(e.to_string().ends_with("handshake cut short"), "{e}");
        assert_eq!(
            support::io_kind(&e),
            Some(std::io::ErrorKind::ConnectionAborted),
            "{e}"
        );
        Ok(())
    })
    .unwrap();
}

/// A peer that answers the handshake with an auth byte no client knows,
/// 0x05: the server spoke, so nothing was cut short.
#[test]
fn a_handshake_reply_this_client_does_not_know_carries_invalid_data() {
    fn odd_reply(sock: &mut TcpStream) -> bool {
        let mut hs = [0u8; 2];
        sock.read_exact(&mut hs).is_ok() && sock.write_all(&[hs[0], 0x05]).is_ok()
    }
    Runtime::scope(|rt| {
        let port = support::peer(odd_reply, support::linger);
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .expect_err("the reply is not one the client knows");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(e.to_string().ends_with("unexpected handshake reply"), "{e}");
        assert_eq!(
            support::io_kind(&e),
            Some(std::io::ErrorKind::InvalidData),
            "{e}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_timeout_of_zero_or_past_i32_max_ms_is_range() {
    Runtime::scope(|rt| {
        let past = Duration::from_millis(u64::try_from(i32::MAX).unwrap() + 1);
        let set: [fn(ipc::ConnectOptions, Duration) -> ipc::ConnectOptions; 2] = [
            ipc::ConnectOptions::connect_timeout,
            ipc::ConnectOptions::request_timeout,
        ];
        for (timeout, set) in [Duration::ZERO, past]
            .into_iter()
            .flat_map(|t| set.map(|s| (t, s)))
        {
            // Port 1: refused before anything connects.
            let e = ipc::Connection::connect(
                rt,
                "127.0.0.1:1",
                &set(ipc::ConnectOptions::default(), timeout),
            )
            .expect_err("refused");
            assert_eq!(e.code(), ErrorCode::Range, "{timeout:?}: {e}");
            assert!(e.to_string().contains("timeout"), "{e}");
        }
        Ok(())
    })
    .unwrap();
}

/// A password the C side cannot take is refused, and the refusal shows none
/// of it, in either format, on either protocol.
#[test]
fn a_password_holding_nul_is_refused_without_showing_it() {
    Runtime::scope(|rt| {
        let password = "hunter2\0secret";
        let opts = ipc::ConnectOptions::default().credentials("me", password);
        let q_opts = rayforce::q::ConnectOptions::default().credentials("me", password);
        let as_bytes = format!("{:?}", password.as_bytes());
        let as_bytes = as_bytes.trim_matches(['[', ']']);
        let errors = [
            ipc::Connection::connect(rt, "127.0.0.1:1", &opts).map(drop),
            rayforce::q::Connection::connect(rt, "127.0.0.1:1", &q_opts).map(drop),
        ];
        for e in errors {
            let e = e.expect_err("refused before connecting");
            assert_eq!(e.code(), ErrorCode::Domain, "{e}");
            for shown in [e.to_string(), format!("{e:?}")] {
                assert!(shown.contains("password contains NUL"), "{shown}");
                assert!(!shown.contains("hunter2"), "{shown}");
                assert!(!shown.contains(as_bytes), "{shown}");
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_options_debug_shows_the_user_and_hides_the_password() {
    let opts = ipc::ConnectOptions::default().credentials("me", "hunter2");
    let shown = format!("{opts:?}");
    assert!(shown.contains("\"me\""), "{shown}");
    assert!(shown.contains("<redacted>"), "{shown}");
    assert!(!shown.contains("hunter2"), "{shown}");
}

/// A peer that takes the connection and never answers the handshake.
fn never_answer(sock: &mut TcpStream) -> bool {
    let _ = std::io::copy(sock, &mut std::io::sink());
    false
}

#[test]
fn a_handshake_never_answered_times_out_as_io() {
    // The core's connect budget is 5 s, and this call does not set one.
    Runtime::scope(|rt| {
        let port = support::peer(never_answer, drop);
        let e = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .expect_err("a silent peer times the connect out");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(e.to_string().contains("timed out"), "{e}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_socket_error_carries_the_os_error() {
    // A host that does not resolve, which the core stamps EHOSTUNREACH on.
    // `.invalid` never resolves (RFC 6761), and resolvers answer it locally.
    Runtime::scope(|rt| {
        let e = ipc::Connection::connect(rt, "nohost.invalid:1", &ipc::ConnectOptions::default())
            .expect_err("no host, no connection");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        let os = e.get_ref().and_then(|s| s.downcast_ref::<std::io::Error>());
        assert_eq!(
            os.and_then(std::io::Error::raw_os_error),
            Some(libc::EHOSTUNREACH),
            "{e:?}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_client_is_closed_before_its_scope_ends() {
    // The hole no generation check ever covered: `ipc::Connection::drop` calls
    // `ray_ipc_close`, which reaches into the engine, and nothing ordered it
    // against the unmap. The scope does: the closure's locals are dropped
    // before it returns, and only then is the runtime torn down. Left implicit
    // on purpose — an explicit `drop(client)` would not test the ordering.
    let bin = require_binary!();
    let port = free_port(IPC_PORTS);
    let _server = spawn_server(&bin, port);

    Runtime::scope(|rt| {
        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert_eq!(
            i64::try_from(&client.execute("(+ 1 2)").unwrap()).unwrap(),
            3
        );
        Ok(())
    })
    .unwrap();

    // The close ran against a mapped heap, so the next scope starts cleanly.
    Runtime::scope(|rt| i64::try_from(&rt.eval("1")?)).unwrap();
}

/// A handshake peer that hangs up straight after the handshake.
fn spawn_hangup_peer() -> u16 {
    handshake_peer(drop)
}

/// The handle of every connection open in the runtime's event loop. A test
/// that the next connection does not reach a stale client compares these
/// before and after, to know the next one took the stale client's slot.
fn open_handles(rt: &Runtime) -> rayforce::Result<Vec<i64>> {
    let handles: Value<Vector<I64>> = rt.eval("(at (.ipc.handles) 'handle)")?.try_into()?;
    Ok(handles.iter().filter_map(I64::get).collect())
}

/// The message for a next connection that landed in another slot than the
/// stale client's, which leaves the test with nothing to test.
const NOT_THE_SAME_SLOT: &str = "the next connection did not take the stale client's slot";

#[test]
fn a_failed_send_async_reports_the_cores_code() {
    Runtime::scope(|rt| {
        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", spawn_hangup_peer()),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        // The first write after the hangup can still land in the socket
        // buffer; the peer's reset fails a later one.
        let deadline = Instant::now() + Duration::from_secs(5);
        let err = loop {
            match client.send_async(1) {
                Err(err) => break err,
                Ok(()) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(()) => panic!("send_async to a peer that hung up kept succeeding"),
            }
        };
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert_eq!(err.code().as_str(), "io");
        Ok(())
    })
    .unwrap();
}

#[test]
fn send_timeout_answers_within_its_budget() {
    let bin = require_binary!();
    Runtime::scope(|rt| {
        let port = free_port(IPC_PORTS);
        let _server = spawn_server(&bin, port);

        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let r = client
            .execute_timeout("(+ 1 2)", Duration::from_secs(5))
            .unwrap();
        assert_eq!(i64::try_from(&r).unwrap(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn send_timeout_expires_and_closes_the_client() {
    Runtime::scope(|rt| {
        let port = silent_peer();
        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert!(client.is_alive());

        let budget = Duration::from_millis(200);
        let started = Instant::now();
        let e = client
            .execute_timeout("(+ 1 2)", budget)
            .expect_err("a peer that never answers should time out");
        let waited = started.elapsed();
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(e.to_string().contains("timed out"), "{e}");
        // The core's deadline is on a clock of whole milliseconds, so it can
        // fire up to 1 ms early.
        assert!(
            waited + Duration::from_millis(1) >= budget,
            "gave up early, after {waited:?}"
        );
        assert!(waited < Duration::from_secs(5), "overran, {waited:?}");

        // Closed for good: no second exchange, and no wait for one, and the
        // refusal carries the same code as the expiry.
        let started = Instant::now();
        let e = client
            .execute("(+ 1 2)")
            .expect_err("a timed-out client should stay closed");
        assert!(started.elapsed() < budget);
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert_eq!(e.code().as_str(), "io");
        assert!(
            format!("{client:?}").ends_with("open: false, .. }"),
            "{client:?}"
        );
        assert!(!client.is_alive());
        Ok(())
    })
    .unwrap();
}

/// The request timeout is the deadline of a request sent without one of its
/// own. The peer answers 300 ms after each request.
#[test]
fn a_request_timeout_bounds_a_send_without_a_deadline_of_its_own() {
    Runtime::scope(|rt| {
        let budget = Duration::from_millis(100);
        let opts = ipc::ConnectOptions::default().request_timeout(budget);
        let client = ipc::Connection::connect(rt, &format!("127.0.0.1:{}", late_peer()), &opts)?;
        let started = Instant::now();
        let e = client
            .execute("(+ 1 2)")
            .expect_err("the answer comes past the request timeout");
        let waited = started.elapsed();
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(e.to_string().contains("timed out"), "{e}");
        assert!(
            waited + Duration::from_millis(1) >= budget,
            "gave up early, after {waited:?}"
        );
        assert!(waited < Duration::from_millis(300), "overran, {waited:?}");
        Ok(())
    })
    .unwrap();
}

/// A deadline given with the call replaces the request timeout.
#[test]
fn a_send_timeout_replaces_the_request_timeout() {
    Runtime::scope(|rt| {
        let opts = ipc::ConnectOptions::default().request_timeout(Duration::from_millis(100));
        let client = ipc::Connection::connect(rt, &format!("127.0.0.1:{}", late_peer()), &opts)?;
        client.execute_timeout("(+ 1 2)", Duration::from_secs(5))?;
        Ok(())
    })
    .unwrap();
}

/// The connect timeout bounds the connect alone: a request may take longer.
#[test]
fn a_connect_timeout_does_not_bound_a_request() {
    Runtime::scope(|rt| {
        let opts = ipc::ConnectOptions::default().connect_timeout(Duration::from_millis(100));
        let client = ipc::Connection::connect(rt, &format!("127.0.0.1:{}", late_peer()), &opts)?;
        client.execute("(+ 1 2)")?;
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_zero_send_timeout_is_refused() {
    // The core reads a 0 ms timeout as no deadline, so passing it through would
    // turn "give up at once" into "wait forever" — against this peer, a hang.
    Runtime::scope(|rt| {
        let port = silent_peer();
        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let e = client
            .execute_timeout("(+ 1 2)", Duration::ZERO)
            .expect_err("a zero timeout should be refused");
        assert_eq!(e.code(), ErrorCode::Range, "{e}");
        assert!(e.to_string().contains("greater than zero"), "{e}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_server_error_leaves_the_connection_open() {
    // A failed send closes the client only when the core closed the connection.
    // An error the server answers with is not that, whatever it says.
    let bin = require_binary!();
    Runtime::scope(|rt| {
        let port = free_port(IPC_PORTS);
        let _server = spawn_server(&bin, port);

        let client = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert!(client
            .execute_timeout("(undefined_symbol_xyz)", Duration::from_secs(5))
            .is_err());
        assert_eq!(
            i64::try_from(&client.execute("(+ 1 2)").unwrap()).unwrap(),
            3
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_timed_out_client_does_not_reach_the_next_connection() {
    // The expiry frees the client's slot in the poll, and the next connection
    // takes it, so the stale client's handle now names that one. Sending on
    // it would deliver to the wrong server, and dropping it would close a
    // connection someone else holds.
    let bin = require_binary!();
    let port = free_port(IPC_PORTS);
    let _server = spawn_server(&bin, port);

    Runtime::scope(|rt| {
        let silent = silent_peer();
        let stale = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{silent}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let slot = open_handles(rt)?;
        assert!(stale
            .execute_timeout("(+ 1 2)", Duration::from_millis(100))
            .is_err());

        let live = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert_eq!(open_handles(rt)?, slot, "{NOT_THE_SAME_SLOT}");
        assert!(stale.execute("(+ 1 2)").is_err());
        drop(stale);
        assert_eq!(i64::try_from(&live.execute("(+ 1 2)").unwrap()).unwrap(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_client_whose_server_died_does_not_reach_the_next_connection() {
    // The same hazard without a deadline: when the peer is gone, the exchange
    // reads its EOF, or its write fails, and either way the core deregisters
    // the connection, freeing the slot.
    let bin = require_binary!();
    let second = free_port(IPC_PORTS);
    let _second = spawn_server(&bin, second);

    Runtime::scope(|rt| {
        let first = free_port(IPC_PORTS);
        let server = spawn_server(&bin, first);
        let stale = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{first}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let slot = open_handles(rt)?;
        drop(server);
        assert!(stale.execute("(+ 1 2)").is_err());

        let live = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{second}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert_eq!(open_handles(rt)?, slot, "{NOT_THE_SAME_SLOT}");
        let e = stale
            .execute("(+ 1 2)")
            .expect_err("the stale client reached the next connection");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        drop(stale);
        assert_eq!(i64::try_from(&live.execute("(+ 1 2)").unwrap()).unwrap(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_client_the_loop_closed_does_not_reach_the_next_connection() {
    // The client never sends after its peer hangs up: the loop reads the EOF
    // and closes the connection, so nothing on the client's side saw it go.
    let bin = require_binary!();
    let port = free_port(IPC_PORTS);
    let _server = spawn_server(&bin, port);

    Runtime::scope(|rt| {
        let stale = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", spawn_hangup_peer()),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        let slot = open_handles(rt)?;
        let poll = rt.poll()?;
        pump_until(&poll, || open_handles(rt).ok()?.is_empty().then_some(()))
            .expect("the loop closes the connection its peer hung up");

        let live = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &ipc::ConnectOptions::default(),
        )
        .unwrap();
        assert_eq!(open_handles(rt)?, slot, "{NOT_THE_SAME_SLOT}");
        // Refused with the core's own code for a closed connection, as a send
        // that reached the core would have been.
        let e = stale
            .execute("(+ 1 2)")
            .expect_err("the stale client reached the next connection");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert_eq!(e.code().as_str(), "io");
        drop(stale);
        assert_eq!(i64::try_from(&live.execute("(+ 1 2)").unwrap()).unwrap(), 3);
        Ok(())
    })
    .unwrap();
}

// --- A read-only connection -------------------------------------------------

/// How many `(mark …)` calls a peer's pushes made.
static MARKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A bound function a peer's push calls once the pushes before it ran.
struct Mark;
impl rayforce::env::VaryFn for Mark {
    fn call(_rt: &Runtime, _args: &[Value]) -> rayforce::Result<Value> {
        MARKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Value::null())
    }
}

/// A peer that pushes `write`, then `(mark 1)`, to each client, and keeps the
/// connection open.
fn pushing_peer(write: &'static str) -> u16 {
    handshake_peer(move |mut sock| {
        support::ipc::send_async(&mut sock, write);
        support::ipc::send_async(&mut sock, "(mark 1)");
        support::linger(sock);
    })
}

/// Run the poll until the peers' pushes made `n` marks.
fn pump_until_marked(poll: &rayforce::Poll, n: usize) {
    let marked = pump_until(poll, || {
        (MARKS.load(std::sync::atomic::Ordering::SeqCst) >= n).then_some(())
    });
    assert!(marked.is_some(), "the peer's pushes never ran");
}

/// A runtime that only connects out runs what a read-only connection's peer
/// pushes read-only: a write is refused, and a call to a bound function still
/// runs. A connection without the setting runs the peer's write.
#[test]
fn a_read_only_connection_refuses_what_its_peer_pushes_to_write() {
    Runtime::scope(|rt| {
        MARKS.store(0, std::sync::atomic::Ordering::SeqCst);
        rt.bind_vary::<Mark>("mark")?;
        let poll = rt.poll()?;
        let open = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", pushing_peer("(set written 1)")),
            &ipc::ConnectOptions::default(),
        )?;
        pump_until_marked(&poll, 1);
        assert_eq!(i64::try_from(&rt.eval("written")?)?, 1);

        let read_only = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", pushing_peer("(set leaked 1)")),
            &ipc::ConnectOptions::default().read_only(true),
        )?;
        pump_until_marked(&poll, 2);
        assert!(rt.eval("leaked").is_err(), "the read-only peer's write ran");
        drop((open, read_only));
        Ok(())
    })
    .unwrap();
}

/// A peer that waits for the client's first byte, then pushes `write` and
/// `(mark 1)`, so the client chooses when.
fn pushing_peer_on_cue(write: &'static str) -> u16 {
    handshake_peer(move |mut sock| {
        if sock.read(&mut [0u8; 1]).is_ok_and(|n| n == 1) {
            support::ipc::send_async(&mut sock, write);
            support::ipc::send_async(&mut sock, "(mark 1)");
        }
        support::linger(sock);
    })
}

/// Set the runtime's one read-only flag, which a connection copies when it
/// is made, as a server's `read_only` does.
fn set_poll_read_only(read_only: bool) {
    // SAFETY: on the runtime's thread; reads which poll it attached.
    let poll = unsafe { rayforce_sys::ray_runtime_get_poll() };
    assert!(!poll.is_null());
    // SAFETY: the poll `rt.poll()` installed, live for the scope.
    unsafe { rayforce_sys::ray_poll_set_restricted(poll.cast(), read_only) };
}

/// Each connection keeps the setting it was made with: the core copies the
/// runtime's flag into a connection when it is made, and reads it there
/// alone. Flipping the flag after a connection is made changes nothing for
/// it, so a core that read the flag later would fail this.
#[test]
fn a_connection_keeps_the_read_only_setting_it_was_made_with() {
    Runtime::scope(|rt| {
        MARKS.store(0, std::sync::atomic::Ordering::SeqCst);
        rt.bind_vary::<Mark>("mark")?;
        let poll = rt.poll()?;
        let open = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", pushing_peer_on_cue("(set written 1)")),
            &ipc::ConnectOptions::default(),
        )?;
        let read_only = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", pushing_peer_on_cue("(set leaked 1)")),
            &ipc::ConnectOptions::default().read_only(true),
        )?;
        set_poll_read_only(true);
        open.send_async(0)?;
        pump_until_marked(&poll, 1);
        set_poll_read_only(false);
        read_only.send_async(0)?;
        pump_until_marked(&poll, 2);
        assert_eq!(
            i64::try_from(&rt.eval("written")?)?,
            1,
            "the open peer's write"
        );
        assert!(rt.eval("leaked").is_err(), "the read-only peer's write ran");
        Ok(())
    })
    .unwrap();
}

/// A connection's setting is its own: a writable connection after a
/// read-only server runs its peer's write, the server's later clients are
/// still read-only, and a read-only server starts after a writable
/// connection.
#[test]
fn a_connections_read_only_setting_leaves_the_servers_alone() {
    Runtime::scope(|rt| {
        MARKS.store(0, std::sync::atomic::Ordering::SeqCst);
        rt.bind_vary::<Mark>("mark")?;
        let poll = rt.poll()?;
        let writable = ipc::ConnectOptions::default().read_only(false);
        let _early =
            ipc::Connection::connect(rt, &format!("127.0.0.1:{}", silent_peer()), &writable)?;
        let server = poll
            .ipc()
            .serve("127.0.0.1:0", &ipc::ServeOptions::default().read_only(true))?;
        let _late = ipc::Connection::connect(
            rt,
            &format!("127.0.0.1:{}", pushing_peer("(set written 1)")),
            &writable,
        )?;
        pump_until_marked(&poll, 1);
        assert_eq!(i64::try_from(&rt.eval("written")?)?, 1);

        let port = server.local_addr().port();
        let reply = support::with_client(&poll, move || support::ipc::ask(port, "(set x 1)"));
        assert!(
            matches!(&reply, support::ipc::Reply::Error(e) if e.contains("access")),
            "a client after the writable connection is still read-only: {reply:?}"
        );
        Ok(())
    })
    .unwrap();
}
