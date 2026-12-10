//! Verify the `rayforce-q` Q IPC client against a mock Q server (raw TCP that
//! speaks the Q wire protocol). No `q` binary required.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use rayforce::q::{ConnectOpts, Keepalive};
use rayforce::{q, q::QConnection, ErrorCode, Runtime, Table, Value};
use support::wire::{
    answer_first, char_vec, dict, drain_one, frame, list, long_vec, q_peer, sym_vec, RESPONSE,
};

// --- Q wire-format builders (server side) ---------------------------------
//
// The common ones are in `support::wire`; these are the types only this file
// sends.

/// Float (f64) vector: type 9, attrs, int32 len, data.
fn float_vec(vals: &[f64]) -> Vec<u8> {
    let mut b = vec![9u8, 0u8];
    b.extend_from_slice(&i32::try_from(vals.len()).unwrap().to_le_bytes());
    for v in vals {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

/// Timespan vector: type 16, nanoseconds as i64. Since rayforce-q 2.7.0 it
/// decodes to a `RAY_TIMESPAN` vector; before, `q_decode` refused it.
fn timespan_vec(vals: &[i64]) -> Vec<u8> {
    let mut b = vec![16u8, 0u8];
    b.extend_from_slice(&i32::try_from(vals.len()).unwrap().to_le_bytes());
    for v in vals {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

/// String column: a general list (type 0) of char vectors (type 10).
fn string_col(vals: &[&str]) -> Vec<u8> {
    list(&vals.iter().map(|v| char_vec(v)).collect::<Vec<_>>())
}

/// Table: type 98, attrs, then a dict from the column names to a general list
/// of the columns.
fn table(names: &[&str], cols: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![98u8, 0u8];
    b.extend(dict(sym_vec(names), list(cols)));
    b
}

/// Wrap a serialized object as a Q response message (8-byte header + body).
fn msg(body: &[u8]) -> Vec<u8> {
    frame(RESPONSE, body)
}

fn msg_big_endian(body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + body.len()).unwrap();
    let mut b = vec![0u8, 2u8, 0u8, 0u8]; // big-endian, response, uncompressed
    b.extend_from_slice(&size.to_be_bytes());
    b.extend_from_slice(body);
    b
}

/// Bind a mock Q server that answers each client's first request with
/// `response`; returns the port.
fn spawn_mock(response: Vec<u8>) -> u16 {
    q_peer(move |mut sock| {
        answer_first(&mut sock, &response);
    })
}

#[test]
fn q_pulls_a_table() {
    Runtime::scope(|_rt| {
        let response = msg(&table(
            &["seq", "sym"],
            &[long_vec(&[1, 2, 3]), sym_vec(&["AAPL", "MSFT", "GOOG"])],
        ));
        let port = spawn_mock(response);

        let conn = QConnection::connect("127.0.0.1", port).unwrap();
        let v = conn.execute("select from fixmsgs where i > 0").unwrap();

        let t = Table::from_value(v).unwrap();
        assert_eq!(t.shape(), (3, 2));
        assert_eq!(
            t.column("seq").unwrap().as_slice::<i64>().unwrap(),
            &[1, 2, 3]
        );
        let sym = t.column("sym").unwrap();
        assert_eq!(sym.get(0).unwrap().as_sym().unwrap(), "AAPL");
        assert_eq!(sym.get(2).unwrap().as_sym().unwrap(), "GOOG");
        Ok(())
    })
    .unwrap();
}

#[test]
fn q_surfaces_server_error() {
    Runtime::scope(|_rt| {
        // Q error frame: type -128 then a NUL-terminated message.
        let mut body = vec![(-128i8).to_le_bytes()[0]];
        body.extend_from_slice(b"type\0");
        let port = spawn_mock(msg(&body));

        let conn = QConnection::connect("127.0.0.1", port).unwrap();
        let err = conn.execute("1+`a").unwrap_err();
        // The peer's answer, not a failed exchange.
        assert_ne!(err.code(), ErrorCode::Io, "{err}");
        assert!(err.to_string().contains("type"), "{err}");
        Ok(())
    })
    .unwrap();
}

/// A reply arrives whole but cannot be decoded: trailing bytes after the
/// object. The exchange read the full frame, so the connection is still in
/// step with its server.
#[test]
fn execute_keeps_the_connection_after_a_reply_it_cannot_decode() {
    Runtime::scope(|_rt| {
        let mut garbled = long_vec(&[1]);
        garbled.push(0);
        let (garbled, good) = (msg(&garbled), msg(&long_vec(&[7])));
        let port = q_peer(move |mut sock| {
            let _ = answer_first(&mut sock, &garbled) && answer_first(&mut sock, &good);
        });
        let conn = QConnection::connect("127.0.0.1", port).unwrap();

        let err = conn.execute("1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Other, "{err}");

        let v = conn.execute("7").unwrap();
        assert_eq!(v.as_slice::<i64>().unwrap(), &[7]);
        Ok(())
    })
    .unwrap();
}

/// The q server reads the request and hangs up without answering, as one that
/// crashed or was restarted mid-exchange does.
#[test]
fn execute_fails_with_io_when_the_q_server_goes_away() {
    Runtime::scope(|_rt| {
        let port = q_peer(|mut sock| {
            drain_one(&mut sock);
        });
        let conn = QConnection::connect("127.0.0.1", port).unwrap();

        let err = conn.execute("1+1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");

        // The connection is shut, so the next call fails with `Io` too.
        let err = conn.execute("1+1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        Ok(())
    })
    .unwrap();
}

/// The reply comes after the timeout ran out. The failed exchange shut the
/// connection, so the next call fails rather than taking that late reply as
/// its own.
#[test]
fn execute_fails_with_io_when_its_timeout_runs_out() {
    Runtime::scope(|_rt| {
        let (late, next) = (msg(&long_vec(&[1])), msg(&long_vec(&[2])));
        let port = q_peer(move |mut sock| {
            if drain_one(&mut sock) {
                thread::sleep(Duration::from_millis(400));
                let _ = sock.write_all(&late).is_ok() && answer_first(&mut sock, &next);
            }
        });
        let opts = ConnectOpts {
            timeout: Some(Duration::from_millis(200)),
            ..ConnectOpts::default()
        };
        let conn = QConnection::connect_opts("127.0.0.1", port, &opts).unwrap();

        let err = conn.execute("1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");

        // Past the late reply's arrival, so an open connection would read it.
        thread::sleep(Duration::from_millis(400));
        let err = conn.execute("2").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_rejects_big_endian_messages() {
    Runtime::scope(|rt| {
        let err = q::decode_response(rt, &msg_big_endian(&long_vec(&[1, 2, 3]))).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Other, "{err}");
        assert!(
            err.to_string().contains("little-endian"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn encode_round_trips_through_decode() {
    Runtime::scope(|rt| {
        // `q::encode` produces a complete message; `q::decode_response` consumes
        // one. Together they are the two halves of a transport you own yourself.
        let v = rayforce::Value::vec(&[1i64, 2, 3]);
        let mut frame = rayforce::q::encode(&v).unwrap();

        // Header: little-endian, SYNC (the encoder always stamps SYNC), not
        // compressed, and a size covering the whole message.
        assert_eq!(frame[0], 1, "little-endian flag");
        assert_eq!(frame[1], 1, "encoder stamps SYNC");
        assert_eq!(frame[2], 0, "uncompressed");
        assert_eq!(
            u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize,
            frame.len()
        );

        // `decode_response` accepts only a RESPONSE, so retype byte 1 first.
        frame[1] = 2;
        let back = rayforce::q::decode_response(rt, &frame).unwrap();
        assert_eq!(back.as_slice::<i64>().unwrap(), &[1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_rejects_non_response_messages() {
    Runtime::scope(|rt| {
        let mut response = msg(&long_vec(&[1, 2, 3]));
        response[1] = 1; // sync request, not response

        let err = q::decode_response(rt, &response).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Other, "{err}");
        assert!(
            err.to_string().contains("expected response message type 2"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

// --- projected decode (q::decode_response_cols) ----------------------------

/// A five-column table of every column shape the projected decode treats
/// differently: fixed width, symbol, string, timespan, and a float.
fn wide_table() -> Vec<u8> {
    table(
        &["seq", "sym", "note", "span", "px"],
        &[
            long_vec(&[1, 2, 3]),
            sym_vec(&["AAPL", "MSFT", "GOOG"]),
            string_col(&["a", "bc", ""]),
            timespan_vec(&[1, 2, 3]),
            float_vec(&[1.5, 2.5, 3.5]),
        ],
    )
}

/// The wire form of a column, to compare two decodes by.
fn wire(v: &Value) -> Vec<u8> {
    v.serialize().unwrap()
}

#[test]
fn decode_response_cols_keeps_the_named_columns_in_order() {
    Runtime::scope(|rt| {
        let full = msg(&wide_table());
        let v = q::decode_response_cols(rt, &full, &["px", "note", "seq", "sym"]).unwrap();
        let t = Table::from_value(v).unwrap();
        assert_eq!(t.shape(), (3, 4));
        assert_eq!(t.column_names(), ["px", "note", "seq", "sym"]);
        assert_eq!(
            t.column("px").unwrap().as_slice::<f64>().unwrap(),
            &[1.5, 2.5, 3.5]
        );
        assert_eq!(
            t.column("seq").unwrap().as_slice::<i64>().unwrap(),
            &[1, 2, 3]
        );
        let sym = t.column("sym").unwrap();
        assert_eq!(sym.get(1).unwrap().as_sym().unwrap(), "MSFT");
        let note = t.column("note").unwrap();
        // A string vector, as `decode_response` gives it, not a list.
        assert_eq!(
            note.type_code(),
            i8::try_from(rayforce::sys::RAY_STR).unwrap()
        );
        assert_eq!(note.get(0).unwrap().as_string().unwrap(), "a");
        assert_eq!(note.get(1).unwrap().as_string().unwrap(), "bc");
        assert_eq!(note.get(2).unwrap().as_string().unwrap(), "");
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_equals_decoding_the_projection() {
    Runtime::scope(|rt| {
        // What q would have sent for `sym`note`px#t`, decoded whole.
        let projection = msg(&table(
            &["sym", "note", "px"],
            &[
                sym_vec(&["AAPL", "MSFT", "GOOG"]),
                string_col(&["a", "bc", ""]),
                float_vec(&[1.5, 2.5, 3.5]),
            ],
        ));
        let want = Table::from_value(q::decode_response(rt, &projection).unwrap()).unwrap();

        let names = vec!["sym".to_string(), "note".to_string(), "px".to_string()];
        let got = q::decode_response_cols(rt, &msg(&wide_table()), &names).unwrap();
        let got = Table::from_value(got).unwrap();

        assert_eq!(got.column_names(), want.column_names());
        for (g, w) in got.columns().unwrap().iter().zip(want.columns().unwrap()) {
            assert_eq!(wire(g), wire(&w));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_decodes_a_timespan_column() {
    Runtime::scope(|rt| {
        let t = Table::from_value(q::decode_response(
            rt,
            &msg(&table(&["span"], &[timespan_vec(&[1_500, i64::MIN, -7])])),
        )?)?;
        let span = t.column("span")?;
        assert_eq!(
            span.type_code(),
            i8::try_from(rayforce::sys::RAY_TIMESPAN).unwrap()
        );
        assert!(span.is_vec());
        assert_eq!(span.len(), 3);
        assert_eq!(span.timespan_nanos_slice()?, &[1_500, i64::MIN, -7]);
        assert_eq!(span.get(0)?.as_timespan_nanos()?, 1_500);
        // 0Nn is the null timespan, and its cell boxes as the untyped null.
        assert!(span.is_null_at(1));
        assert!(span.get(1)?.is_null());
        assert_eq!(span.get(2)?.as_timespan_nanos()?, -7);
        #[cfg(feature = "chrono")]
        assert_eq!(
            span.to_vec::<Option<chrono::Duration>>()?,
            [
                Some(chrono::Duration::nanoseconds(1_500)),
                None,
                Some(chrono::Duration::nanoseconds(-7)),
            ]
        );
        Ok(())
    })
    .unwrap();
}

/// Each column of `a` and `b` has the same name, type and wire form.
fn same_columns(a: &Table, b: &Table) {
    assert_eq!(a.column_names(), b.column_names());
    for (x, y) in a.columns().unwrap().iter().zip(b.columns().unwrap()) {
        assert_eq!(x.type_code(), y.type_code());
        assert_eq!(wire(x), wire(&y));
    }
}

#[test]
fn decode_response_cols_gives_a_keyed_tables_text_columns_as_decode_response_does() {
    Runtime::scope(|rt| {
        let kt = msg(&dict(
            table(&["k"], &[string_col(&["x", "yz"])]),
            table(
                &["note", "a"],
                &[string_col(&["p", "qr"]), long_vec(&[1, 2])],
            ),
        ));
        let whole = q::decode_response(rt, &kt)?;
        let kept = q::decode_response_cols(rt, &kt, &["note", "a"])?;
        for i in 0..2 {
            let w = Table::from_value(whole.get(i)?)?;
            let k = Table::from_value(kept.get(i)?)?;
            same_columns(&k, &w);
        }
        let val = Table::from_value(kept.get(1)?)?;
        assert_eq!(
            val.column("note")?.type_code(),
            i8::try_from(rayforce::sys::RAY_STR).unwrap()
        );
        Ok(())
    })
    .unwrap();
}

/// rayforce-q 2.7.0's `q_decode_cols` builds its table without the text-column
/// step `q_decode` takes, and the Rust side can only convert what it gets back.
/// A text column whose every cell is one character travels as one char vector,
/// which that table build refuses. When rayforce-q fixes it, this fails: update
/// the `decode_response_cols` docs and flip the assertion.
#[test]
fn decode_response_cols_cannot_project_a_one_character_text_column_on_rayforce_q_2_7_0() {
    Runtime::scope(|rt| {
        let m = msg(&table(
            &["seq", "c"],
            &[long_vec(&[1, 2, 3]), char_vec("abc")],
        ));
        let whole = Table::from_value(q::decode_response(rt, &m)?)?;
        let c = whole.column("c")?;
        assert_eq!(c.type_code(), i8::try_from(rayforce::sys::RAY_STR).unwrap());
        assert_eq!(c.get(2)?.as_string()?, "c");

        let err = q::decode_response_cols(rt, &m, &["c"]).unwrap_err();
        assert!(
            err.to_string().contains("column must be list/vector-like"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_names_a_column_the_table_lacks() {
    Runtime::scope(|rt| {
        let err = q::decode_response_cols(rt, &msg(&wide_table()), &["seq", "nope"]).unwrap_err();
        assert!(
            err.to_string().contains("`nope`"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_refuses_bad_names() {
    Runtime::scope(|rt| {
        let full = msg(&wide_table());
        let err = q::decode_response_cols(rt, &full, &["seq", "px", "seq"]).unwrap_err();
        assert!(
            err.to_string().contains("`seq` named twice"),
            "unexpected error: {err}"
        );
        let err = q::decode_response_cols(rt, &full, &["s\0q"]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let nul =
            std::error::Error::source(&err).and_then(|s| s.downcast_ref::<std::ffi::NulError>());
        assert!(nul.is_some(), "the NulError is the source: {err:?}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_without_a_table_or_names_is_decode_response() {
    Runtime::scope(|rt| {
        // Not a table: the names are ignored.
        let longs = msg(&long_vec(&[1, 2, 3]));
        let v = q::decode_response_cols(rt, &longs, &["seq"]).unwrap();
        assert_eq!(v.as_slice::<i64>().unwrap(), &[1, 2, 3]);

        // No names: every column, as `decode_response` would.
        let narrow = msg(&table(
            &["seq", "sym"],
            &[long_vec(&[1, 2]), sym_vec(&["AAPL", "MSFT"])],
        ));
        let none: &[&str] = &[];
        let t = Table::from_value(q::decode_response_cols(rt, &narrow, none).unwrap()).unwrap();
        assert_eq!(t.column_names(), ["seq", "sym"]);

        // A server error is an error either way.
        let mut body = vec![(-128i8).to_le_bytes()[0]];
        body.extend_from_slice(b"type\0");
        let err = q::decode_response_cols(rt, &msg(&body), &["seq"]).unwrap_err();
        assert!(err.to_string().contains("type"), "unexpected error: {err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_projects_a_keyed_tables_value_side() {
    Runtime::scope(|rt| {
        let kt = msg(&dict(
            table(&["k"], &[sym_vec(&["x", "y"])]),
            table(
                &["a", "span", "c"],
                &[
                    long_vec(&[1, 2]),
                    timespan_vec(&[1, 2]),
                    float_vec(&[0.5, 1.5]),
                ],
            ),
        ));
        // A keyed table decodes as (key table; value table). Naming the key
        // column is allowed and changes nothing.
        let v = q::decode_response_cols(rt, &kt, &["c", "k", "a"]).unwrap();
        assert!(v.is_list() && v.len() == 2, "type {}", v.type_code());
        let key = Table::from_value(v.get(0).unwrap()).unwrap();
        let val = Table::from_value(v.get(1).unwrap()).unwrap();
        assert_eq!(key.column_names(), ["k"]);
        assert_eq!(
            key.column("k").unwrap().get(1).unwrap().as_sym().unwrap(),
            "y"
        );
        assert_eq!(val.column_names(), ["c", "a"]);
        assert_eq!(
            val.column("c").unwrap().as_slice::<f64>().unwrap(),
            &[0.5, 1.5]
        );

        let err = q::decode_response_cols(rt, &kt, &["k", "b"]).unwrap_err();
        assert!(err.to_string().contains("`b`"), "unexpected error: {err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_checks_the_wire_header() {
    Runtime::scope(|rt| {
        let mut request = msg(&wide_table());
        request[1] = 1; // sync request, not response
        let err = q::decode_response_cols(rt, &request, &["seq"]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Other, "{err}");
        assert!(
            err.to_string().contains("expected response message type 2"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

/// Bind a mock that accepts one connection and never answers, not even the
/// handshake; returns the port. The socket stays open until the test ends.
fn spawn_silent() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((sock, _)) = listener.accept() {
            thread::sleep(Duration::from_secs(60));
            drop(sock);
        }
    });
    port
}

#[test]
fn connect_opts_connects_with_every_keepalive() {
    Runtime::scope(|_rt| {
        // A sub-millisecond budget is valid: it rounds up, as a timeout does.
        for keepalive in [
            Keepalive::Auto,
            Keepalive::Off,
            Keepalive::Budget(Duration::from_secs(25)),
            Keepalive::Budget(Duration::from_micros(1)),
        ] {
            let port = spawn_mock(msg(&long_vec(&[7])));
            let opts = ConnectOpts {
                keepalive,
                ..ConnectOpts::default()
            };
            let conn = QConnection::connect_opts("127.0.0.1", port, &opts)
                .unwrap_or_else(|e| panic!("{keepalive:?}: {e}"));
            let v = conn.execute("7").unwrap();
            assert_eq!(v.as_slice::<i64>().unwrap(), &[7], "{keepalive:?}");
        }
        Ok(())
    })
    .unwrap();
}

/// The timeout and the keepalive are both `int` milliseconds at the C call, so
/// swapped they would still compile. Swapped, this connect would wait out the
/// 30 s budget as its timeout instead of failing at 200 ms.
#[test]
fn connect_opts_times_out_on_the_timeout_not_the_keepalive() {
    Runtime::scope(|_rt| {
        let port = spawn_silent();
        let opts = ConnectOpts {
            timeout: Some(Duration::from_millis(200)),
            keepalive: Keepalive::Budget(Duration::from_secs(30)),
            ..ConnectOpts::default()
        };
        let started = Instant::now();
        let err = QConnection::connect_opts("127.0.0.1", port, &opts)
            .expect_err("a silent peer cannot complete the handshake");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "took {:?}: {err}",
            started.elapsed()
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_opts_refuses_a_zero_keepalive_budget() {
    Runtime::scope(|_rt| {
        // `Off` already says off; a zero budget that meant it too would turn
        // keepalive off without anyone asking for that.
        let opts = ConnectOpts {
            keepalive: Keepalive::Budget(Duration::ZERO),
            ..ConnectOpts::default()
        };
        let err = QConnection::connect_opts("127.0.0.1", 1, &opts)
            .expect_err("a zero budget is refused before connecting");
        assert_eq!(err.code(), ErrorCode::Other, "{err}");
        assert!(
            err.to_string().contains("keepalive"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_opts_refuses_a_keepalive_budget_past_the_c_int() {
    Runtime::scope(|_rt| {
        let ms = u64::try_from(i32::MAX).unwrap() + 1;
        let opts = ConnectOpts {
            keepalive: Keepalive::Budget(Duration::from_millis(ms)),
            ..ConnectOpts::default()
        };
        let err = QConnection::connect_opts("127.0.0.1", 1, &opts)
            .expect_err("a budget past i32::MAX ms is refused before connecting");
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert!(
            err.to_string().contains("keepalive"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_opts_refuses_a_zero_timeout() {
    Runtime::scope(|_rt| {
        // The C side reads 0 as "block forever", the opposite of what a zero
        // timeout asks for. `None` is how to say no timeout.
        let opts = ConnectOpts {
            timeout: Some(Duration::ZERO),
            ..ConnectOpts::default()
        };
        let err = QConnection::connect_opts("127.0.0.1", 1, &opts)
            .expect_err("a zero timeout is refused before connecting");
        assert_eq!(err.code(), ErrorCode::Other, "{err}");
        assert!(
            err.to_string().contains("timeout"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_refused_q_connect_is_io() {
    Runtime::scope(|_rt| {
        // A port bound and let go: nothing listens there.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let err = QConnection::connect("127.0.0.1", port).expect_err("nothing listens");
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        Ok(())
    })
    .unwrap();
}

/// A q peer that hangs up instead of answering the login, as one that
/// rejects the credentials does.
fn hang_up_on_login(sock: &mut std::net::TcpStream) -> bool {
    let mut byte = [0u8; 1];
    while sock.read_exact(&mut byte).is_ok() && byte[0] != 0 {}
    false
}

#[test]
fn a_q_peer_that_goes_away_during_the_login_is_access() {
    Runtime::scope(|_rt| {
        let port = support::peer(hang_up_on_login, drop);
        let opts = ConnectOpts {
            user: "me",
            password: "wrong",
            ..ConnectOpts::default()
        };
        let err = QConnection::connect_opts("127.0.0.1", port, &opts).expect_err("rejected");
        assert_eq!(err.code(), ErrorCode::Access, "{err}");
        Ok(())
    })
    .unwrap();
}
